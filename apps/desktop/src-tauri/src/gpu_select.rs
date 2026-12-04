//! Linux multi-GPU discovery and WebKitGTK rendering configuration for OpenOutlookRust.
//!
//! Reads the user's saved GPU preference from `openoutlook-rust-settings.json` before GTK/WebKit
//! initializes:
//! - `"auto"` (default): selects the active desktop display GPU (most connected monitors,
//!   preferring desktop GPUs like RTX 5060 Ti over headless compute/LLM GPUs).
//! - `"pci:vvvv:dddd"` or `"uuid:GPU-..."`: binds `WEBKIT_WEB_RENDER_DEVICE_FILE` to that specific
//!   GPU regardless of which PCIe slot or `/dev/dri/renderD*` index it occupies, falling back
//!   cleanly to the default display GPU if the saved GPU is absent.
//! - `"system"`: lets the OS / WebKitGTK choose without pinning a render device.
//!
//! Note: On Ubuntu 24.04+/26.04 with `apparmor_restrict_unprivileged_userns=1`, wrapping Tauri in
//! an outer `bwrap` user namespace breaks WebKitGTK's own rendering/sandbox and causes a blank
//! white window. Instead, on multi-GPU NVIDIA / Wayland hosts we set
//! `WEBKIT_WEB_RENDER_DEVICE_FILE` to the selected desktop GPU and
//! `WEBKIT_DISABLE_DMABUF_RENDERER=1` (configurable in Options → Advanced → Display & GPU),
//! which keeps `openoutlook-desktop` on the desktop display GPU and keeps headless compute/LLM
//! GPUs (e.g. RTX PRO 6000s) completely at 0 MiB with zero `bwrap` nesting.

#[cfg(any(target_os = "linux", test))]
use std::fs;
#[cfg(any(target_os = "linux", test))]
use std::path::{Path, PathBuf};

use serde::Serialize;

#[cfg(any(target_os = "linux", test))]
const NVIDIA_VENDOR_ID: u16 = 0x10de;
/// NVIDIA GB206 [GeForce RTX 5060 Ti] desktop PCI device ID.
#[cfg(any(target_os = "linux", test))]
const RTX_5060_TI_DEVICE_ID: u16 = 0x2d04;

/// Serializable GPU descriptor sent to the File → Options → Advanced UI.
#[derive(Debug, Clone, Serialize)]
pub struct GpuOptionItem {
    /// Stable slot-independent preference key (`"pci:10de:2d04"` or `"uuid:GPU-..."`).
    pub id: String,
    /// Human-readable dropdown label.
    pub label: String,
    pub model: String,
    pub pci_id: String,
    pub pci_slot: String,
    pub render_node: String,
    pub connected_displays: usize,
    pub is_default_display: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct GpuInventory {
    /// True on Linux where DRM GPU selection is supported.
    pub supported: bool,
    pub gpus: Vec<GpuOptionItem>,
    pub active_gpu: String,
    pub dmabuf_disabled: bool,
    pub is_wayland: bool,
    pub config_path: String,
}

#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrmRenderNode {
    pub render_name: String,
    pub dev_path: PathBuf,
    pub vendor_id: u16,
    pub device_id: u16,
    pub pci_slot: Option<String>,
    pub connected_displays: usize,
    pub model_name: String,
    pub nvidia_uuid: Option<String>,
}

#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NvidiaProcGpu {
    pub pci_slot: String,
    pub device_minor: u32,
    pub model: Option<String>,
    pub uuid: Option<String>,
}

#[cfg(any(target_os = "linux", test))]
fn parse_hex_u16(raw: &str) -> Option<u16> {
    let trimmed = raw.trim();
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    u16::from_str_radix(hex, 16).ok()
}

#[cfg(any(target_os = "linux", test))]
pub fn parse_pci_id_pair(raw: &str) -> Option<(u16, u16)> {
    let trimmed = raw.trim().strip_prefix("pci:").unwrap_or(raw.trim());
    let (v, d) = trimmed.split_once(':')?;
    Some((parse_hex_u16(v)?, parse_hex_u16(d)?))
}

#[cfg(any(target_os = "linux", test))]
fn parse_pci_slot_from_uevent(uevent: &str) -> Option<String> {
    uevent.lines().find_map(|line| {
        line.strip_prefix("PCI_SLOT_NAME=")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase())
    })
}

/// Normalizes NVIDIA's `00000000:f1:00.0` or standard `0000:f1:00.0` PCI slot strings for comparison.
#[cfg(any(target_os = "linux", test))]
fn normalize_pci_slot(slot: &str) -> String {
    let lower = slot.trim().to_ascii_lowercase();
    if let Some((domain, rest)) = lower.split_once(':') {
        let trimmed_domain = domain.trim_start_matches('0');
        let norm_domain = if trimmed_domain.is_empty() {
            "0000".to_string()
        } else {
            format!("{trimmed_domain:0>4}")
        };
        format!("{norm_domain}:{rest}")
    } else {
        lower
    }
}

#[cfg(any(target_os = "linux", test))]
fn fallback_model_name(vendor_id: u16, device_id: u16) -> String {
    match (vendor_id, device_id) {
        (NVIDIA_VENDOR_ID, RTX_5060_TI_DEVICE_ID) => "NVIDIA GeForce RTX 5060 Ti".into(),
        (NVIDIA_VENDOR_ID, 0x2bb1) => {
            "NVIDIA RTX PRO 6000 Blackwell Workstation Edition".into()
        }
        (NVIDIA_VENDOR_ID, _) => format!("NVIDIA GPU ({vendor_id:04x}:{device_id:04x})"),
        (0x1002, _) => format!("AMD GPU ({vendor_id:04x}:{device_id:04x})"),
        (0x8086, _) => format!("Intel GPU ({vendor_id:04x}:{device_id:04x})"),
        _ => format!("GPU ({vendor_id:04x}:{device_id:04x})"),
    }
}

#[cfg(any(target_os = "linux", test))]
fn count_connected_displays_for_card(drm_sys_root: &Path, card_name: &str) -> usize {
    let card_dir = drm_sys_root.join(card_name);
    let Ok(entries) = fs::read_dir(&card_dir) else {
        return 0;
    };
    let prefix = format!("{card_name}-");
    let mut connected = 0usize;
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(name) = fname.to_str() else {
            continue;
        };
        if !name.starts_with(&prefix) {
            continue;
        }
        let status_path = entry.path().join("status");
        if let Ok(status) = fs::read_to_string(status_path) {
            if status.trim().eq_ignore_ascii_case("connected") {
                connected += 1;
            }
        }
    }
    connected
}

/// Parses `/proc/driver/nvidia/gpus/*/information` to map each NVIDIA PCI bus slot to its
/// `/dev/nvidia<Device Minor>` character device index, marketing model name, and GPU UUID.
#[cfg(any(target_os = "linux", test))]
fn discover_nvidia_proc_gpus(proc_nvidia_gpus_root: &Path) -> Vec<NvidiaProcGpu> {
    let Ok(entries) = fs::read_dir(proc_nvidia_gpus_root) else {
        return Vec::new();
    };
    let mut gpus = Vec::new();
    for entry in entries.flatten() {
        let info_path = entry.path().join("information");
        let Ok(text) = fs::read_to_string(info_path) else {
            continue;
        };
        let mut bus_loc: Option<String> = None;
        let mut minor: Option<u32> = None;
        let mut model: Option<String> = None;
        let mut uuid: Option<String> = None;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("Bus Location:") {
                let s = rest.trim().to_ascii_lowercase();
                if !s.is_empty() {
                    bus_loc = Some(s);
                }
            } else if let Some(rest) = line.strip_prefix("Device Minor:") {
                if let Ok(m) = rest.trim().parse::<u32>() {
                    minor = Some(m);
                }
            } else if let Some(rest) = line.strip_prefix("Model:") {
                let s = rest.trim();
                if !s.is_empty() {
                    model = Some(s.to_string());
                }
            } else if let Some(rest) = line.strip_prefix("GPU UUID:") {
                let s = rest.trim();
                if !s.is_empty() {
                    uuid = Some(s.to_string());
                }
            }
        }
        if let (Some(pci_slot), Some(device_minor)) = (bus_loc, minor) {
            gpus.push(NvidiaProcGpu {
                pci_slot,
                device_minor,
                model,
                uuid,
            });
        }
    }
    gpus.sort_by_key(|g| g.device_minor);
    gpus
}

#[cfg(any(target_os = "linux", test))]
fn discover_drm_render_nodes(
    drm_sys_root: &Path,
    dev_dri_root: &Path,
    nvidia_gpus: &[NvidiaProcGpu],
) -> Vec<DrmRenderNode> {
    let Ok(entries) = fs::read_dir(drm_sys_root) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with("renderD"))
        .collect();
    names.sort();

    let mut nodes = Vec::new();
    for render_name in names {
        let device_dir = drm_sys_root.join(&render_name).join("device");
        let Ok(vendor_raw) = fs::read_to_string(device_dir.join("vendor")) else {
            continue;
        };
        let Ok(device_raw) = fs::read_to_string(device_dir.join("device")) else {
            continue;
        };
        let (Some(vendor_id), Some(device_id)) =
            (parse_hex_u16(&vendor_raw), parse_hex_u16(&device_raw))
        else {
            continue;
        };
        let pci_slot = fs::read_to_string(device_dir.join("uevent"))
            .ok()
            .and_then(|u| parse_pci_slot_from_uevent(&u));

        let mut connected_displays = 0usize;
        if let Ok(drm_children) = fs::read_dir(device_dir.join("drm")) {
            let mut card_names: Vec<String> = drm_children
                .flatten()
                .filter_map(|c| c.file_name().into_string().ok())
                .filter(|n| n.starts_with("card") && !n.contains('-'))
                .collect();
            card_names.sort();
            for cname in card_names {
                connected_displays += count_connected_displays_for_card(drm_sys_root, &cname);
            }
        }

        let nv_match = pci_slot.as_deref().and_then(|slot| {
            let norm = normalize_pci_slot(slot);
            nvidia_gpus
                .iter()
                .find(|g| normalize_pci_slot(&g.pci_slot) == norm)
        });
        let model_name = nv_match
            .and_then(|g| g.model.clone())
            .unwrap_or_else(|| fallback_model_name(vendor_id, device_id));
        let nvidia_uuid = nv_match.and_then(|g| g.uuid.clone());

        nodes.push(DrmRenderNode {
            dev_path: dev_dri_root.join(&render_name),
            render_name,
            vendor_id,
            device_id,
            pci_slot,
            connected_displays,
            model_name,
            nvidia_uuid,
        });
    }
    nodes
}

/// Picks the default desktop display GPU:
/// 1. GPU with the most connected monitors (`connected_displays > 0`), breaking ties in favor of
///    desktop RTX 5060 Ti (`10de:2d04`).
/// 2. If all monitors appear disconnected (e.g., asleep at boot), prefer RTX 5060 Ti (`10de:2d04`).
/// 3. Otherwise fall back to the first render node.
#[cfg(any(target_os = "linux", test))]
pub fn pick_default_display_gpu(nodes: &[DrmRenderNode]) -> Option<&DrmRenderNode> {
    if let Some(display_gpu) = nodes
        .iter()
        .filter(|n| n.connected_displays > 0)
        .max_by_key(|n| {
            (
                n.connected_displays,
                usize::from(n.vendor_id == NVIDIA_VENDOR_ID && n.device_id == RTX_5060_TI_DEVICE_ID),
            )
        })
    {
        return Some(display_gpu);
    }

    if let Some(rtx_5060_ti) = nodes
        .iter()
        .find(|n| n.vendor_id == NVIDIA_VENDOR_ID && n.device_id == RTX_5060_TI_DEVICE_ID)
    {
        return Some(rtx_5060_ti);
    }

    nodes.first()
}

/// Resolves the target DRM render node from the saved config preference (`"auto"`, `"system"`,
/// `"pci:vvvv:dddd"`, or `"uuid:GPU-..."`) and optional `OPENOUTLOOK_GPU_PCI_ID` env override.
///
/// If a saved GPU is no longer present, automatically falls back to [`pick_default_display_gpu`].
/// Returns `None` when `preference == "system"` (no GPU isolation requested) or no render nodes exist.
#[cfg(any(target_os = "linux", test))]
pub fn pick_preferred_render_node<'a>(
    nodes: &'a [DrmRenderNode],
    preference: &str,
    env_override_pci_id: Option<(u16, u16)>,
) -> Option<&'a DrmRenderNode> {
    if let Some((ov_vendor, ov_device)) = env_override_pci_id {
        if let Some(found) = nodes
            .iter()
            .filter(|n| n.vendor_id == ov_vendor && n.device_id == ov_device)
            .max_by_key(|n| n.connected_displays)
        {
            return Some(found);
        }
    }

    let pref = preference.trim();
    if pref.eq_ignore_ascii_case("system") {
        return None;
    }

    if let Some(uuid) = pref.strip_prefix("uuid:") {
        let want = uuid.trim();
        if !want.is_empty() {
            if let Some(found) = nodes.iter().find(|n| {
                n.nvidia_uuid
                    .as_deref()
                    .is_some_and(|u| u.eq_ignore_ascii_case(want))
            }) {
                return Some(found);
            }
        }
    } else if let Some((want_v, want_d)) = pref
        .strip_prefix("pci:")
        .and_then(parse_pci_id_pair)
    {
        if let Some(found) = nodes
            .iter()
            .filter(|n| n.vendor_id == want_v && n.device_id == want_d)
            .max_by_key(|n| n.connected_displays)
        {
            return Some(found);
        }
    }

    // `"auto"` or fallback when a saved GPU is missing -> default display GPU.
    pick_default_display_gpu(nodes)
}

/// Computes stable slot-independent option IDs for the UI dropdown:
/// uses `"pci:vvvv:dddd"` when that PCI ID is unique on the system, or `"uuid:GPU-..."` when
/// multiple identical GPUs share the same PCI ID.
#[cfg(any(target_os = "linux", test))]
fn compute_gpu_option_items(nodes: &[DrmRenderNode]) -> Vec<GpuOptionItem> {
    let default_render = pick_default_display_gpu(nodes).map(|n| n.render_name.as_str());

    let mut items: Vec<GpuOptionItem> = nodes
        .iter()
        .map(|n| {
            let same_pci_count = nodes
                .iter()
                .filter(|other| other.vendor_id == n.vendor_id && other.device_id == n.device_id)
                .count();
            let pci_id = format!("{:04x}:{:04x}", n.vendor_id, n.device_id);
            let id = if same_pci_count > 1 {
                if let Some(ref uuid) = n.nvidia_uuid {
                    format!("uuid:{uuid}")
                } else {
                    format!("pci:{pci_id}")
                }
            } else {
                format!("pci:{pci_id}")
            };
            let slot = n.pci_slot.clone().unwrap_or_else(|| "unknown".into());
            let disp_tag = if n.connected_displays == 0 {
                "Headless".to_string()
            } else if n.connected_displays == 1 {
                "1 display connected".to_string()
            } else {
                format!("{} displays connected", n.connected_displays)
            };
            let label = format!("{} [{pci_id}] — {disp_tag} (slot {slot})", n.model_name);
            GpuOptionItem {
                id,
                label,
                model: n.model_name.clone(),
                pci_id,
                pci_slot: slot,
                render_node: n.dev_path.to_string_lossy().into_owned(),
                connected_displays: n.connected_displays,
                is_default_display: default_render == Some(n.render_name.as_str()),
            }
        })
        .collect();

    // Put display-connected GPUs first in the dropdown for convenience
    items.sort_by(|a, b| {
        b.connected_displays
            .cmp(&a.connected_displays)
            .then_with(|| a.model.cmp(&b.model))
            .then_with(|| a.pci_slot.cmp(&b.pci_slot))
    });
    items
}

/// Returns true if multi-GPU NVIDIA safe rendering (`WEBKIT_DISABLE_DMABUF_RENDERER=1` +
/// `GDK_BACKEND=x11` via XWayland when `DISPLAY` is present) should be enabled to keep
/// `WebKitWebProcess` off headless GPU 0 compute cards and avoid Wayland's blank non-DMABUF
/// viewport in WebKitGTK 2.48+.
#[cfg(any(target_os = "linux", test))]
pub fn should_disable_dmabuf(
    disable_setting_enabled: bool,
    is_wayland: bool,
    chosen: Option<&DrmRenderNode>,
    nvidia_gpu_count: usize,
) -> bool {
    if !disable_setting_enabled {
        return false;
    }
    let is_nvidia_target = chosen
        .map(|n| n.vendor_id == NVIDIA_VENDOR_ID)
        .unwrap_or(nvidia_gpu_count > 0);
    if !is_nvidia_target {
        return false;
    }
    // Apply on multi-GPU NVIDIA hosts (where NVIDIA's GBM/EGL DMABUF path ignores
    // WEBKIT_WEB_RENDER_DEVICE_FILE and allocates on lowest-PCI GPU 0).
    let _ = is_wayland;
    nvidia_gpu_count > 1
}

#[cfg(target_os = "linux")]
fn is_wayland_session() -> bool {
    std::env::var("WAYLAND_DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
        || std::env::var("XDG_SESSION_TYPE")
            .map(|v| v.eq_ignore_ascii_case("wayland"))
            .unwrap_or(false)
}

/// Returns detected GPUs and current session binding info for File → Options → Advanced.
pub fn get_gpu_inventory(config_path: &std::path::Path) -> GpuInventory {
    #[cfg(target_os = "linux")]
    {
        let nvidia_gpus = discover_nvidia_proc_gpus(Path::new("/proc/driver/nvidia/gpus"));
        let nodes = discover_drm_render_nodes(
            Path::new("/sys/class/drm"),
            Path::new("/dev/dri"),
            &nvidia_gpus,
        );
        let gpus = compute_gpu_option_items(&nodes);
        let active_gpu = std::env::var("OPENOUTLOOK_ACTIVE_GPU_DESC")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "System default (unrestricted)".to_string());
        let dmabuf_disabled =
            std::env::var("WEBKIT_DISABLE_DMABUF_RENDERER").as_deref() == Ok("1");
        GpuInventory {
            supported: true,
            gpus,
            active_gpu,
            dmabuf_disabled,
            is_wayland: is_wayland_session(),
            config_path: config_path.display().to_string(),
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
        GpuInventory {
            supported: false,
            gpus: Vec::new(),
            active_gpu: "OS managed (WebView2 / WKWebView)".to_string(),
            dmabuf_disabled: false,
            is_wayland: false,
            config_path: config_path.display().to_string(),
        }
    }
}

/// Configures WebKitGTK GPU binding and multi-GPU NVIDIA DMABUF protection on Linux before
/// GTK/WebKit initializes.
///
/// Must be called on the main thread before spawning threads or initializing Tauri/GTK.
pub fn configure_webkit_render_device(
    gpu_preference: &str,
    disable_dmabuf_on_nvidia_wayland: bool,
) {
    #[cfg(target_os = "linux")]
    {
        if std::env::var("OPENOUTLOOK_NO_GPU_ISOLATE").as_deref() == Ok("1") {
            return;
        }

        let override_pci = std::env::var("OPENOUTLOOK_GPU_PCI_ID")
            .ok()
            .and_then(|s| parse_pci_id_pair(&s));

        let nvidia_gpus = discover_nvidia_proc_gpus(Path::new("/proc/driver/nvidia/gpus"));
        let nodes = discover_drm_render_nodes(
            Path::new("/sys/class/drm"),
            Path::new("/dev/dri"),
            &nvidia_gpus,
        );

        let wayland = is_wayland_session();
        let chosen_opt = pick_preferred_render_node(&nodes, gpu_preference, override_pci);

        let user_set_dmabuf = std::env::var("WEBKIT_DISABLE_DMABUF_RENDERER")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);
        let apply_dmabuf_off = !user_set_dmabuf
            && should_disable_dmabuf(
                disable_dmabuf_on_nvidia_wayland,
                wayland,
                chosen_opt,
                nvidia_gpus.len(),
            );
        if apply_dmabuf_off {
            std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
            // On Wayland, WebKitGTK 2.48+ with WEBKIT_DISABLE_DMABUF_RENDERER=1 paints a blank
            // white viewport unless GTK uses X11/XWayland (which composites natively via Xwayland
            // on the desktop display GPU and keeps headless compute GPUs at 0 MiB).
            let has_x11_display = std::env::var("DISPLAY")
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false);
            let user_set_gdk = std::env::var("GDK_BACKEND")
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false);
            if wayland && has_x11_display && !user_set_gdk {
                std::env::set_var("GDK_BACKEND", "x11");
                if std::env::var("EGL_PLATFORM")
                    .map(|v| v.eq_ignore_ascii_case("wayland"))
                    .unwrap_or(false)
                {
                    std::env::remove_var("EGL_PLATFORM");
                }
            }
        }

        let Some(chosen) = chosen_opt else {
            let desc = if gpu_preference.eq_ignore_ascii_case("system") {
                "System default (no GPU pinning)".to_string()
            } else {
                "System default".to_string()
            };
            std::env::set_var("OPENOUTLOOK_ACTIVE_GPU_DESC", &desc);
            return;
        };
        if !chosen.dev_path.exists() {
            return;
        }

        let dev_str = chosen.dev_path.to_string_lossy().into_owned();
        if std::env::var("WEBKIT_WEB_RENDER_DEVICE_FILE")
            .map(|v| v.trim().is_empty())
            .unwrap_or(true)
        {
            std::env::set_var("WEBKIT_WEB_RENDER_DEVICE_FILE", &dev_str);
        }

        let active_desc = format!(
            "{} ({dev_str}, PCI {:04x}:{:04x}, slot {})",
            chosen.model_name,
            chosen.vendor_id,
            chosen.device_id,
            chosen.pci_slot.as_deref().unwrap_or("unknown"),
        );
        std::env::set_var("OPENOUTLOOK_ACTIVE_GPU_DESC", &active_desc);
        eprintln!(
            "[openoutlook] GPU configured: {active_desc} (pref='{gpu_preference}', dmabuf_disabled={})",
            std::env::var("WEBKIT_DISABLE_DMABUF_RENDERER").as_deref() == Ok("1")
        );
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = (gpu_preference, disable_dmabuf_on_nvidia_wayland);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_file(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    #[test]
    fn resolves_auto_pci_uuid_and_fallback_regardless_of_slot() {
        let tmp = std::env::temp_dir().join(format!(
            "oo-gpu-select-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let sys_drm = tmp.join("sys_drm");
        let dev_dri = tmp.join("dev_dri");
        let proc_nv = tmp.join("proc_nv");
        let dev_root = tmp.join("dev_root");
        fs::create_dir_all(&dev_dri).unwrap();
        fs::create_dir_all(&dev_root).unwrap();

        // Slot 01:00.0 -> RTX PRO 6000 #1 on renderD128, /dev/nvidia2 (headless)
        write_file(&sys_drm.join("renderD128/device/vendor"), "0x10de\n");
        write_file(&sys_drm.join("renderD128/device/device"), "0x2bb1\n");
        write_file(
            &sys_drm.join("renderD128/device/uevent"),
            "PCI_SLOT_NAME=0000:01:00.0\n",
        );
        fs::create_dir_all(sys_drm.join("renderD128/device/drm/card0")).unwrap();
        write_file(&sys_drm.join("card0/card0-DP-1/status"), "disconnected\n");
        write_file(
            &proc_nv.join("0000:01:00.0/information"),
            "Model:\tNVIDIA RTX PRO 6000 Blackwell Workstation Edition\nGPU UUID:\tGPU-aaaa\nBus Location:\t0000:01:00.0\nDevice Minor:\t2\n",
        );
        write_file(&dev_root.join("nvidia2"), "");

        // Slot c1:00.0 -> RTX PRO 6000 #2 on renderD129, /dev/nvidia1 (headless)
        write_file(&sys_drm.join("renderD129/device/vendor"), "0x10de\n");
        write_file(&sys_drm.join("renderD129/device/device"), "0x2bb1\n");
        write_file(
            &sys_drm.join("renderD129/device/uevent"),
            "PCI_SLOT_NAME=0000:c1:00.0\n",
        );
        fs::create_dir_all(sys_drm.join("renderD129/device/drm/card1")).unwrap();
        write_file(&sys_drm.join("card1/card1-DP-2/status"), "disconnected\n");
        write_file(
            &proc_nv.join("0000:c1:00.0/information"),
            "Model:\tNVIDIA RTX PRO 6000 Blackwell Workstation Edition\nGPU UUID:\tGPU-bbbb\nBus Location:\t0000:c1:00.0\nDevice Minor:\t1\n",
        );
        write_file(&dev_root.join("nvidia1"), "");

        // Slot 85:00.0 (moved slot!) -> RTX 5060 Ti on renderD130, card2, /dev/nvidia0 (2 monitors)
        write_file(&sys_drm.join("renderD130/device/vendor"), "0x10de\n");
        write_file(&sys_drm.join("renderD130/device/device"), "0x2d04\n");
        write_file(
            &sys_drm.join("renderD130/device/uevent"),
            "PCI_SLOT_NAME=0000:85:00.0\n",
        );
        fs::create_dir_all(sys_drm.join("renderD130/device/drm/card2")).unwrap();
        write_file(&sys_drm.join("card2/card2-DP-1/status"), "connected\n");
        write_file(&sys_drm.join("card2/card2-DP-2/status"), "connected\n");
        write_file(&sys_drm.join("card2/card2-HDMI-A-1/status"), "disconnected\n");
        write_file(&dev_dri.join("card2"), "");
        write_file(&dev_dri.join("renderD130"), "");
        write_file(
            &proc_nv.join("0000:85:00.0/information"),
            "Model:\tNVIDIA GeForce RTX 5060 Ti\nGPU UUID:\tGPU-5060\nBus Location:\t0000:85:00.0\nDevice Minor:\t0\n",
        );
        write_file(&dev_root.join("nvidia0"), "");

        let nv_gpus = discover_nvidia_proc_gpus(&proc_nv);
        assert_eq!(nv_gpus.len(), 3);

        let nodes = discover_drm_render_nodes(&sys_drm, &dev_dri, &nv_gpus);
        assert_eq!(nodes.len(), 3);

        // "auto" picks default display GPU (RTX 5060 Ti with 2 connected monitors)
        let auto_chosen = pick_preferred_render_node(&nodes, "auto", None).unwrap();
        assert_eq!(auto_chosen.render_name, "renderD130");
        assert_eq!(auto_chosen.model_name, "NVIDIA GeForce RTX 5060 Ti");

        // Explicit PCI ID preference matches regardless of slot
        let pci_chosen = pick_preferred_render_node(&nodes, "pci:10de:2d04", None).unwrap();
        assert_eq!(pci_chosen.render_name, "renderD130");

        // Explicit UUID disambiguates between identical RTX PRO 6000s
        let uuid_chosen = pick_preferred_render_node(&nodes, "uuid:GPU-bbbb", None).unwrap();
        assert_eq!(uuid_chosen.render_name, "renderD129");

        // Missing saved GPU cleanly falls back to default display GPU (RTX 5060 Ti)
        let fallback_chosen = pick_preferred_render_node(&nodes, "pci:1002:9999", None).unwrap();
        assert_eq!(fallback_chosen.render_name, "renderD130");

        // "system" disables GPU isolation
        assert!(pick_preferred_render_node(&nodes, "system", None).is_none());

        // Dropdown items: unique PCI ID gets pci:10de:2d04; duplicate PCI IDs get uuid:...
        let items = compute_gpu_option_items(&nodes);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].id, "pci:10de:2d04");
        assert!(items[0].is_default_display);
        assert!(items[1].id.starts_with("uuid:GPU-"));
        assert!(items[2].id.starts_with("uuid:GPU-"));

        // DMABUF disable triggers on multi-GPU NVIDIA hosts (both Wayland and X11)
        assert!(should_disable_dmabuf(true, true, Some(auto_chosen), 3));
        assert!(should_disable_dmabuf(true, false, Some(auto_chosen), 3));
        assert!(!should_disable_dmabuf(false, true, Some(auto_chosen), 3));

        let _ = fs::remove_dir_all(&tmp);
    }
}
