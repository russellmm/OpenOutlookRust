use std::collections::HashSet;

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{App, AppHandle, Emitter, Manager};

pub const TRAY_ID: &str = "openoutlook-tray";

#[cfg(target_os = "linux")]
const DESKTOP_LAUNCHER_URI: &str = "application://openoutlook-rust.desktop";

const MENU_OPEN_ID: &str = "tray-open";
const MENU_SYNC_ID: &str = "tray-sync";
const MENU_CLEAR_ID: &str = "tray-clear-indicator";
const MENU_QUIT_ID: &str = "tray-quit";

/// Tracks newly arrived unread Inbox messages and dock unread badge state for the system tray
/// and taskbar/dock launcher badge.
#[derive(Debug, Default)]
pub struct TrayMailIndicator {
    /// `(store_id, pst_nid)` pairs for brand-new unread Inbox messages not yet read/dismissed.
    unseen_new_mail: HashSet<(String, u32)>,
    /// Most recent store that received new mail, used when clicking "Open Inbox" from the tray.
    latest_store_id: Option<String>,
    /// Persistent Linux Unity LauncherEntry D-Bus publisher channel (kept alive for app lifetime).
    #[cfg(target_os = "linux")]
    dock_badge_tx: Option<tokio::sync::watch::Sender<u64>>,
    /// Cached rendered states so we only push icon/menu/dock updates when something actually changed.
    last_rendered_badge: Option<bool>,
    last_rendered_count: Option<usize>,
    last_rendered_unread: Option<usize>,
    last_rendered_enabled: Option<bool>,
    last_rendered_dock_count: Option<u64>,
}

impl TrayMailIndicator {
    pub fn start_dock_badge_publisher(&mut self) {
        #[cfg(target_os = "linux")]
        if self.dock_badge_tx.is_none() {
            self.dock_badge_tx = Some(spawn_linux_dock_badge_publisher());
        }
    }

    pub fn record_new_mail(&mut self, store_id: &str, unread_nids: &[u32]) -> bool {
        let mut added = false;
        for &nid in unread_nids {
            if self.unseen_new_mail.insert((store_id.to_string(), nid)) {
                added = true;
            }
        }
        if added {
            self.latest_store_id = Some(store_id.to_string());
        }
        added
    }

    pub fn mark_seen(&mut self, store_id: &str, msg_nids: &[u32]) -> bool {
        let mut removed = false;
        for &nid in msg_nids {
            if self.unseen_new_mail.remove(&(store_id.to_string(), nid)) {
                removed = true;
            }
        }
        if self.unseen_new_mail.is_empty() {
            self.latest_store_id = None;
        }
        removed
    }

    pub fn remove_store(&mut self, store_id: &str) -> bool {
        let before = self.unseen_new_mail.len();
        self.unseen_new_mail.retain(|(sid, _)| sid != store_id);
        if self.latest_store_id.as_deref() == Some(store_id) {
            self.latest_store_id = self.unseen_new_mail.iter().next().map(|(s, _)| s.clone());
        }
        self.unseen_new_mail.len() != before
    }

    pub fn clear_all(&mut self) -> bool {
        let had_any = !self.unseen_new_mail.is_empty();
        self.unseen_new_mail.clear();
        self.latest_store_id = None;
        had_any
    }

    pub fn retain<F>(&mut self, mut keep: F) -> bool
    where
        F: FnMut(&str, u32) -> bool,
    {
        let before = self.unseen_new_mail.len();
        self.unseen_new_mail.retain(|(sid, nid)| keep(sid, *nid));
        if self.unseen_new_mail.is_empty() {
            self.latest_store_id = None;
        } else if let Some(ref latest) = self.latest_store_id {
            if !self.unseen_new_mail.iter().any(|(sid, _)| sid == latest) {
                self.latest_store_id = self.unseen_new_mail.iter().next().map(|(s, _)| s.clone());
            }
        }
        self.unseen_new_mail.len() != before
    }

    pub fn new_mail_count(&self) -> usize {
        self.unseen_new_mail.len()
    }

    pub fn latest_store(&self) -> Option<String> {
        self.latest_store_id.clone()
    }

    pub fn clear_dock_badge(&mut self, app: &AppHandle) {
        self.publish_dock_badge(app, 0);
    }

    fn publish_dock_badge(&mut self, app: &AppHandle, count: u64) {
        if self.last_rendered_dock_count == Some(count) {
            return;
        }
        self.last_rendered_dock_count = Some(count);

        #[cfg(target_os = "linux")]
        {
            if self.dock_badge_tx.is_none() {
                self.dock_badge_tx = Some(spawn_linux_dock_badge_publisher());
            }
            if let Some(ref tx) = self.dock_badge_tx {
                let _ = tx.send(count);
            }
            let _ = app;
        }

        #[cfg(target_os = "macos")]
        {
            if let Some(win) = app.get_webview_window("main") {
                let badge = if count > 0 { Some(count as i64) } else { None };
                let _ = win.set_badge_count(badge);
            }
        }

        #[cfg(target_os = "windows")]
        {
            if let Some(win) = app.get_webview_window("main") {
                if count > 0 {
                    let _ = win.set_overlay_icon(Some(windows_overlay_badge_icon()));
                } else {
                    let _ = win.set_overlay_icon(None);
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn spawn_linux_dock_badge_publisher() -> tokio::sync::watch::Sender<u64> {
    let (tx, mut rx) = tokio::sync::watch::channel(0u64);
    tauri::async_runtime::spawn(async move {
        let conn = match zbus::Connection::session().await {
            Ok(c) => c,
            Err(err) => {
                eprintln!("[openoutlook] D-Bus session unavailable for dock badge: {err}");
                return;
            }
        };

        // Keep `conn` alive for the entire process lifetime: ubuntu-dock / dash-to-dock
        // watches NameOwnerChanged and resets the launcher badge if the sender disconnects.
        let mut last_sent: Option<u64> = None;
        loop {
            let count = *rx.borrow_and_update();
            if last_sent != Some(count) {
                let mut props: std::collections::HashMap<&str, zbus::zvariant::Value<'_>> =
                    std::collections::HashMap::new();
                props.insert("count", zbus::zvariant::Value::I64(count as i64));
                props.insert("count-visible", zbus::zvariant::Value::Bool(count > 0));
                if let Err(err) = conn
                    .emit_signal(
                        None::<&str>,
                        "/com/openoutlook/rust/LauncherEntry",
                        "com.canonical.Unity.LauncherEntry",
                        "Update",
                        &(DESKTOP_LAUNCHER_URI, props),
                    )
                    .await
                {
                    eprintln!("[openoutlook] Unity LauncherEntry.Update failed: {err}");
                } else {
                    last_sent = Some(count);
                }
            }
            if rx.changed().await.is_err() {
                break;
            }
        }
    });
    tx
}

#[cfg(target_os = "windows")]
fn windows_overlay_badge_icon() -> Image<'static> {
    let size = 32u32;
    let empty = vec![0u8; (size * size * 4) as usize];
    let mut out = empty;
    let cx = 16.0f32;
    let cy = 16.0f32;
    let r_outer = 14.5f32;
    let r_inner = 11.5f32;
    let aa = 1.0f32;
    for y in 0..size {
        for x in 0..size {
            let dx = (x as f32 + 0.5) - cx;
            let dy = (y as f32 + 0.5) - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > r_outer + aa {
                continue;
            }
            let idx = ((y * size + x) * 4) as usize;
            let mut dst = [0.0f32; 4];
            let outer_cov = ((r_outer - dist) / aa + 0.5).clamp(0.0, 1.0);
            if outer_cov > 0.0 {
                dst = blend_over(dst, [1.0, 1.0, 1.0, outer_cov]);
            }
            let inner_cov = ((r_inner - dist) / aa + 0.5).clamp(0.0, 1.0);
            if inner_cov > 0.0 {
                dst = blend_over(dst, [0.92, 0.13, 0.15, inner_cov]);
            }
            out[idx] = (dst[0] * 255.0).round().clamp(0.0, 255.0) as u8;
            out[idx + 1] = (dst[1] * 255.0).round().clamp(0.0, 255.0) as u8;
            out[idx + 2] = (dst[2] * 255.0).round().clamp(0.0, 255.0) as u8;
            out[idx + 3] = (dst[3] * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    Image::new_owned(out, size, size)
}

fn base_tray_icon() -> Image<'static> {
    tauri::include_image!("icons/128x128.png")
}

/// Composites a crisp, anti-aliased red notification badge with a white outline in the
/// top-right corner of an RGBA icon buffer so new mail is unmistakable even at 22px tray size.
pub fn compose_new_mail_badge_rgba(base_rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    let expected_len = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    let mut out = base_rgba.to_vec();
    if width == 0 || height == 0 || out.len() < expected_len {
        return out;
    }

    let w = width as f32;
    let h = height as f32;
    let min_dim = w.min(h);
    let cx = w * 0.76;
    let cy = h * 0.24;
    let r_shadow = min_dim * 0.235;
    let r_outer = min_dim * 0.220;
    let r_inner = min_dim * 0.168;
    let aa = (min_dim * 0.012).max(1.0);

    for y in 0..height {
        let dy = (y as f32 + 0.5) - cy;
        if dy.abs() > r_shadow + aa + 1.0 {
            continue;
        }
        for x in 0..width {
            let dx = (x as f32 + 0.5) - cx;
            if dx.abs() > r_shadow + aa + 1.0 {
                continue;
            }
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > r_shadow + aa {
                continue;
            }

            let idx = ((y as usize) * (width as usize) + (x as usize)) * 4;
            let mut dst = [
                out[idx] as f32 / 255.0,
                out[idx + 1] as f32 / 255.0,
                out[idx + 2] as f32 / 255.0,
                out[idx + 3] as f32 / 255.0,
            ];

            // 1. Subtle dark outer drop-shadow so the white border pops on light taskbars too
            let shadow_cov = ((r_shadow - dist) / aa + 0.5).clamp(0.0, 1.0);
            if shadow_cov > 0.0 {
                dst = blend_over(dst, [0.0, 0.0, 0.0, 0.30 * shadow_cov]);
            }

            // 2. Crisp pure-white outer ring
            let outer_cov = ((r_outer - dist) / aa + 0.5).clamp(0.0, 1.0);
            if outer_cov > 0.0 {
                dst = blend_over(dst, [1.0, 1.0, 1.0, outer_cov]);
            }

            // 3. Vivid crimson-red inner badge with subtle upper-left highlight
            let inner_cov = ((r_inner - dist) / aa + 0.5).clamp(0.0, 1.0);
            if inner_cov > 0.0 {
                let hi = ((-dx - dy) / (r_inner * 2.4)).clamp(0.0, 1.0);
                let r = (0.91 + 0.08 * hi).min(1.0);
                let g = (0.12 + 0.14 * hi).min(1.0);
                let b = (0.14 + 0.08 * hi).min(1.0);
                dst = blend_over(dst, [r, g, b, inner_cov]);
            }

            out[idx] = (dst[0] * 255.0).round().clamp(0.0, 255.0) as u8;
            out[idx + 1] = (dst[1] * 255.0).round().clamp(0.0, 255.0) as u8;
            out[idx + 2] = (dst[2] * 255.0).round().clamp(0.0, 255.0) as u8;
            out[idx + 3] = (dst[3] * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }

    out
}

fn blend_over(dst: [f32; 4], src: [f32; 4]) -> [f32; 4] {
    let sa = src[3].clamp(0.0, 1.0);
    let da = dst[3].clamp(0.0, 1.0);
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 1e-6 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    let out_r = (src[0] * sa + dst[0] * da * (1.0 - sa)) / out_a;
    let out_g = (src[1] * sa + dst[1] * da * (1.0 - sa)) / out_a;
    let out_b = (src[2] * sa + dst[2] * da * (1.0 - sa)) / out_a;
    [out_r, out_g, out_b, out_a]
}

fn new_mail_tray_icon() -> Image<'static> {
    let base = base_tray_icon();
    let badged = compose_new_mail_badge_rgba(base.rgba(), base.width(), base.height());
    Image::new_owned(badged, base.width(), base.height())
}

pub fn format_tray_tooltip(
    enabled: bool,
    new_count: usize,
    total_inbox_unread: usize,
) -> String {
    if !enabled {
        return "OpenOutlook".to_string();
    }
    if new_count > 0 {
        format!(
            "OpenOutlook — {new_count} new message{}",
            if new_count == 1 { "" } else { "s" }
        )
    } else if total_inbox_unread > 0 {
        format!("OpenOutlook — {total_inbox_unread} unread in Inbox")
    } else {
        "OpenOutlook".to_string()
    }
}

fn build_tray_menu(
    app: &AppHandle,
    enabled: bool,
    new_count: usize,
    total_inbox_unread: usize,
) -> tauri::Result<Menu<tauri::Wry>> {
    let show_new = enabled && new_count > 0;
    let open_label = if show_new {
        format!(
            "✉ {new_count} new message{} — Open Inbox",
            if new_count == 1 { "" } else { "s" }
        )
    } else if enabled && total_inbox_unread > 0 {
        format!("✉ {total_inbox_unread} unread in Inbox — Open Inbox")
    } else {
        "Open OpenOutlook".to_string()
    };

    let open_item = MenuItem::with_id(app, MENU_OPEN_ID, open_label, true, None::<&str>)?;
    let sync_item = MenuItem::with_id(app, MENU_SYNC_ID, "Send / Receive All", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, MENU_QUIT_ID, "Quit OpenOutlook", true, None::<&str>)?;

    if show_new {
        let clear_item = MenuItem::with_id(
            app,
            MENU_CLEAR_ID,
            "Clear New Mail Indicator",
            true,
            None::<&str>,
        )?;
        Menu::with_items(app, &[&open_item, &sync_item, &clear_item, &sep, &quit_item])
    } else {
        Menu::with_items(app, &[&open_item, &sync_item, &sep, &quit_item])
    }
}

fn focus_main_window(app: &AppHandle, jump_to_inbox_store: Option<String>) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
    if let Some(store_id) = jump_to_inbox_store {
        let _ = app.emit("tray-open-inbox", store_id);
    }
}

/// Initializes the system tray icon & menu during Tauri setup.
/// Fails gracefully (logs a warning) if the desktop environment does not expose a tray.
pub fn setup_tray<F, G>(
    app: &App,
    get_jump_store: F,
    on_clear_indicator: G,
) -> Result<(), String>
where
    F: Fn(&AppHandle) -> Option<String> + Send + Sync + 'static,
    G: Fn(&AppHandle) + Send + Sync + 'static,
{
    let handle = app.handle();
    let menu = build_tray_menu(handle, false, 0, 0).map_err(|e| e.to_string())?;
    let get_jump_store = std::sync::Arc::new(get_jump_store);
    let get_jump_store_click = std::sync::Arc::clone(&get_jump_store);

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(base_tray_icon())
        .tooltip("OpenOutlook")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id.as_ref() {
            MENU_OPEN_ID => {
                let store = get_jump_store(app);
                focus_main_window(app, store);
            }
            MENU_SYNC_ID => {
                let _ = app.emit("tray-sync-now", ());
            }
            MENU_CLEAR_ID => {
                on_clear_indicator(app);
            }
            MENU_QUIT_ID => {
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(move |tray, event| match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
            | TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } => {
                let app = tray.app_handle();
                let store = get_jump_store_click(app);
                focus_main_window(app, store);
            }
            _ => {}
        })
        .build(app)
        .map_err(|e| e.to_string())?;

    Ok(())
}

/// Synchronizes the OS tray icon, tooltip, menu, AND taskbar/dock unread badge
/// (Unity LauncherEntry on Linux, dock badge on macOS, overlay icon on Windows).
/// Only pushes OS updates when the visual state or counts actually changed.
pub fn apply_tray_visuals(
    app: &AppHandle,
    indicator: &mut TrayMailIndicator,
    enabled: bool,
    total_inbox_unread: usize,
) {
    let new_count = indicator.new_mail_count();
    let show_badge = enabled && new_count > 0;
    let dock_count = if enabled {
        total_inbox_unread.max(new_count) as u64
    } else {
        0
    };

    // Always keep the taskbar/dock badge synchronized even if tray icon isn't present.
    indicator.publish_dock_badge(app, dock_count);

    if indicator.last_rendered_badge == Some(show_badge)
        && indicator.last_rendered_count == Some(new_count)
        && indicator.last_rendered_unread == Some(total_inbox_unread)
        && indicator.last_rendered_enabled == Some(enabled)
    {
        return;
    }

    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };

    if indicator.last_rendered_badge != Some(show_badge) {
        let icon = if show_badge {
            new_mail_tray_icon()
        } else {
            base_tray_icon()
        };
        let _ = tray.set_icon(Some(icon));
    }

    let tooltip = format_tray_tooltip(enabled, new_count, total_inbox_unread);
    let _ = tray.set_tooltip(Some(tooltip));

    if let Ok(menu) = build_tray_menu(app, enabled, new_count, total_inbox_unread) {
        let _ = tray.set_menu(Some(menu));
    }

    indicator.last_rendered_badge = Some(show_badge);
    indicator.last_rendered_count = Some(new_count);
    indicator.last_rendered_unread = Some(total_inbox_unread);
    indicator.last_rendered_enabled = Some(enabled);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indicator_tracks_new_mail_and_clears_when_read() {
        let mut ind = TrayMailIndicator::default();
        assert_eq!(ind.new_mail_count(), 0);
        assert_eq!(ind.latest_store(), None);

        assert!(ind.record_new_mail("acct:1", &[101, 102]));
        assert_eq!(ind.new_mail_count(), 2);
        assert_eq!(ind.latest_store().as_deref(), Some("acct:1"));

        // Duplicate NID is ignored
        assert!(!ind.record_new_mail("acct:1", &[101]));
        assert_eq!(ind.new_mail_count(), 2);

        // Reading one leaves the other active
        assert!(ind.mark_seen("acct:1", &[101]));
        assert_eq!(ind.new_mail_count(), 1);
        assert_eq!(ind.latest_store().as_deref(), Some("acct:1"));

        // Reading the last clears the indicator
        assert!(ind.mark_seen("acct:1", &[102]));
        assert_eq!(ind.new_mail_count(), 0);
        assert_eq!(ind.latest_store(), None);
    }

    #[test]
    fn indicator_remove_store_and_retain() {
        let mut ind = TrayMailIndicator::default();
        ind.record_new_mail("acct:1", &[10]);
        ind.record_new_mail("acct:2", &[20, 21]);
        assert_eq!(ind.latest_store().as_deref(), Some("acct:2"));

        assert!(ind.remove_store("acct:2"));
        assert_eq!(ind.new_mail_count(), 1);
        assert_eq!(ind.latest_store().as_deref(), Some("acct:1"));

        assert!(ind.retain(|_sid, nid| nid != 10));
        assert_eq!(ind.new_mail_count(), 0);
        assert_eq!(ind.latest_store(), None);
    }

    #[test]
    fn compose_badge_draws_vivid_red_center_with_white_border() {
        let w = 64u32;
        let h = 64u32;
        // Solid blue base icon
        let mut base = vec![0u8; (w * h * 4) as usize];
        for px in base.as_chunks_mut::<4>().0 {
            px[0] = 20;
            px[1] = 110;
            px[2] = 210;
            px[3] = 255;
        }
        let badged = compose_new_mail_badge_rgba(&base, w, h);
        assert_eq!(badged.len(), base.len());

        // Center of badge ~(48, 15) should be strongly red
        let cx = (w as f32 * 0.76) as usize;
        let cy = (h as f32 * 0.24) as usize;
        let c_idx = (cy * w as usize + cx) * 4;
        assert!(badged[c_idx] > 220, "expected red R, got {}", badged[c_idx]);
        assert!(badged[c_idx + 1] < 90, "expected low G, got {}", badged[c_idx + 1]);
        assert!(badged[c_idx + 2] < 90, "expected low B, got {}", badged[c_idx + 2]);
        assert_eq!(badged[c_idx + 3], 255);

        // White border ring at ~(cx - 12, cy) should be bright white
        let bx = cx - (w as f32 * 0.194) as usize;
        let b_idx = (cy * w as usize + bx) * 4;
        assert!(badged[b_idx] > 235 && badged[b_idx + 1] > 235 && badged[b_idx + 2] > 235);

        // Bottom-left pixel (5, 58) should remain untouched original blue
        let u_idx = (58 * w as usize + 5) * 4;
        assert_eq!(&badged[u_idx..u_idx + 4], &[20, 110, 210, 255]);
    }

    #[test]
    fn tooltip_formats_new_and_unread_counts() {
        assert_eq!(format_tray_tooltip(false, 0, 0), "OpenOutlook");
        assert_eq!(format_tray_tooltip(false, 3, 5), "OpenOutlook");
        assert_eq!(format_tray_tooltip(true, 1, 1), "OpenOutlook — 1 new message");
        assert_eq!(format_tray_tooltip(true, 4, 4), "OpenOutlook — 4 new messages");
        assert_eq!(
            format_tray_tooltip(true, 0, 2),
            "OpenOutlook — 2 unread in Inbox"
        );
    }
}
