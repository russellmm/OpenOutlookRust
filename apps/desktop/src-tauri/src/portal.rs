//! File boxes from the desktop itself (its portal) instead of GTK 3's own.
//!
//! The program runs through XWayland on some PCs (see `gpu_select`), and there GTK 3's file box
//! loses its icons, and whole parts with them, on a scaled screen. With `GTK_USE_PORTAL=1` the
//! same `GtkFileChooserNative` lets the desktop show its file window.

#[cfg(target_os = "linux")]
use std::path::Path;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(target_os = "linux")]
const VARIABLE: &str = "GTK_USE_PORTAL";

/// True when this program set the variable itself, so other programs must not get it.
#[cfg(target_os = "linux")]
static SET_HERE: AtomicBool = AtomicBool::new(false);

/// Asks GTK to use the desktop's file window, when there is one and the user has not decided.
///
/// Must be called on the main thread before GTK starts or any thread is spawned.
pub fn use_desktop_file_boxes() {
    #[cfg(target_os = "linux")]
    if std::env::var_os(VARIABLE).is_none() && has_file_portal(Path::new("/usr/share")) {
        std::env::set_var(VARIABLE, "1");
        SET_HERE.store(true, Ordering::Relaxed);
    }
}

/// True when the desktop has a portal and something behind it that shows file boxes.
/// Without one GTK would wait for an answer forever.
#[cfg(target_os = "linux")]
fn has_file_portal(share: &Path) -> bool {
    share
        .join("dbus-1/services/org.freedesktop.portal.Desktop.service")
        .exists()
        && std::fs::read_dir(share.join("xdg-desktop-portal/portals")).is_ok_and(|files| {
            files.flatten().any(|file| {
                std::fs::read_to_string(file.path())
                    .is_ok_and(|text| text.contains("org.freedesktop.impl.portal.FileChooser"))
            })
        })
}

/// Opens a link, file or folder with the program the desktop has for it.
#[cfg(target_os = "linux")]
pub fn open_outside(_app: &tauri::AppHandle, target: &str) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;

    let mut last_error = "no program found to open it".to_string();
    for mut command in open::commands(target) {
        if SET_HERE.load(Ordering::Relaxed) {
            command.env_remove(VARIABLE);
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        match command.spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
                return Ok(());
            }
            Err(e) => last_error = e.to_string(),
        }
    }
    Err(last_error)
}

/// Opens a link, file or folder with the program the desktop has for it.
#[cfg(not(target_os = "linux"))]
pub fn open_outside(app: &tauri::AppHandle, target: &str) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    // `open_url` and `open_path` both hand the text to the system as it is.
    app.opener()
        .open_url(target, None::<&str>)
        .map_err(|e| e.to_string())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn file_portal_needs_the_service_and_a_backend_with_file_boxes() {
        let share = std::env::temp_dir().join(format!("oo-portal-test-{}", std::process::id()));
        let portals = share.join("xdg-desktop-portal/portals");
        let services = share.join("dbus-1/services");
        assert!(!has_file_portal(&share));

        std::fs::create_dir_all(&portals).unwrap();
        std::fs::create_dir_all(&services).unwrap();
        let service = services.join("org.freedesktop.portal.Desktop.service");
        std::fs::write(&service, "").unwrap();
        assert!(!has_file_portal(&share));

        let secret = "[portal]\nInterfaces=org.freedesktop.impl.portal.Secret;\n";
        std::fs::write(portals.join("keyring.portal"), secret).unwrap();
        assert!(!has_file_portal(&share)); // a portal, but nothing that shows file boxes

        let files = "[portal]\nInterfaces=org.freedesktop.impl.portal.FileChooser;\n";
        std::fs::write(portals.join("gnome.portal"), files).unwrap();
        assert!(has_file_portal(&share));

        std::fs::remove_file(&service).unwrap();
        assert!(!has_file_portal(&share));
        std::fs::remove_dir_all(&share).unwrap();
    }
}
