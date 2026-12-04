# OpenOutlookRust — Tauri v2 + `openpst` Spike Status & Engineering Notes

**Date:** 2026-12-03  
**Decision:** **GO — Proceed to Phase 1 Full Port** (all 4 gates passed on both Windows 11 `WebView2` and bare-metal Ubuntu 26.10 GNOME/Wayland `WebKitGTK`)  
**Workspace:** `OpenOutlookRust`  
**Reference:** [HANDOFF.md](HANDOFF.md) | [DESIGN_SPEC.md](DESIGN_SPEC.md)

---

## 1. Pass / Fail Validation Scorecard

| Gate | Windows 11 (`WebView2`) | Bare-Metal Ubuntu 26.10 GNOME/Wayland (`WebKitGTK 2.52.6`) | Notes |
|---|---|---|---|
| **1. Statically linked `openpst` (21 C11 files via `cc::Build`)** | **PASS** | **PASS** | Zero loose `openpst.dll` / `libopenpst.so`, zero `libssl` dependency. `opst_create_ex`, `opst_open`, `opst_folder_children`, `opst_messages`, `opst_msg_open`, `opst_msg_html`, `opst_msg_attachments`, `opst_attachment_data`, `opst_msg_import`, `opst_msgs_move`, `opst_msgs_set_state`, and `opst_check` (0 problems) verified on MSVC and GCC (`rustc 1.100.1`). |
| **2. Reading pane HTML fidelity, CSP & Trust Center** | **PASS** | **PASS** | Sandboxed `<iframe sandbox="" referrerpolicy="no-referrer">` + strict CSP + custom `oo-img` URI scheme. Inline `cid:` PNGs render cleanly, tracking pixels (`<= 2×8`) & CSS beacons (`@media print`, empty-element `#_two50`) stripped, opt-in **Show External Images** loads remote images via SSRF-safe Rust proxy. Smooth scrolling & crisp HiDPI on bare-metal Wayland with default DMA-BUF enabled (NVIDIA driver `615.71.09`, zero flicker). |
| **3. Second-window WYSIWYG HTML Compose** | **PASS** | **PASS** | Popout native Tauri window (`async fn`), formatting toolbar, `Ctrl+V` inline image paste (including WebKitGTK `blob:` normalization to `data:` / `cid:`), drag/preset image resizing (`25% / 50% / 75% / 100%`), save draft with `cid:` attachments to `Drafts`, and reopen saved draft in popout Compose window (double-click or **Edit Draft in Popout Window**). |
| **4. Desktop OS basics (DnD, Secret Store, Single Instance)** | **PASS** | **PASS** | Pointer-event row-to-folder drag (`opst_msgs_move`, clean with no stray WebKitGTK text selection) works alongside native OS file drop (`tauri://drag-drop`). Windows Credential Manager (`advapi32`) and Linux Secret Service (`oo7 0.4.3` over D-Bus against GNOME Keyring) both verified. `tauri-plugin-single-instance` blocks second launch and focuses main window. |

### Bare-Metal Linux Environment Verified
- **OS / Kernel:** Ubuntu 26.10 (`7.3.0-10-generic` x86_64), GNOME Wayland (`XDG_SESSION_TYPE=wayland`, `WAYLAND_DISPLAY=wayland-0`)
- **WebKitGTK / GTK:** `libwebkit2gtk-4.1-0` (`2.52.6-1ubuntu1`), `libgtk-3-0t64` (`3.24.52-0ubuntu1`)
- **GPU / Driver:** NVIDIA `615.71.09` (RTX PRO 6000 Blackwell Workstation Edition + GeForce RTX 5060 Ti) — ran cleanly with **default environment variables** (DMA-BUF enabled; `WEBKIT_DISABLE_DMABUF_RENDERER=1` not needed; zero stderr/EGL warnings)
- **Secret Service:** `gnome-keyring-daemon` active on `org.freedesktop.secrets`

---

## 2. Key Engineering Findings (Carry Into Full Port)

These real-world Tauri v2 / WebView2 / WebKitGTK quirks were caught and resolved during the Windows + bare-metal Linux validation spike and **must** be preserved as architectural rules for the full port:

1. **Secondary window creation must be `async fn` (Windows WebView2 STA deadlock)**
   - Calling `WebviewWindowBuilder::build()` inside a synchronous `#[tauri::command]` deadlocks WebView2's main UI thread STA message loop on Windows, leaving a blank window that cannot be closed.
   - **Rule:** Always declare window-creating commands (`open_compose_window`, dialogs, etc.) as `async fn` so Tauri dispatches them on the Tokio worker pool.

2. **Tauri `dragDropEnabled: true` blocks HTML5 `draggable="true"`**
   - When `dragDropEnabled: true` is active for OS file drops (`tauri://drag-drop`), `wry` intercepts OLE/GTK drag-and-drop at the WebView boundary, causing HTML5 `draggable="true"` drags to show a `🚫` cursor and never fire `drop`.
   - **Rule:** Keep `dragDropEnabled: true` for native Explorer/Nautilus file drops, and implement **all internal drag-and-drop** (message rows → folders, folder reordering) using **Pointer Events** (`pointerdown` / `pointermove` / `pointerup` / `pointercancel` + floating ghost + `document.elementFromPoint`).

3. **WebKitGTK requires `-webkit-user-select: none` + `selectstart` guard for pointer-event DnD** *(caught on bare-metal Ubuntu 26.10)*
   - Unprefixed `user-select: none` alone does not stop WebKitGTK 2.52 from starting native mouse text selection across the message list and sidebar when dragging a row.
   - **Rule:** Always pair `-webkit-user-select: none` with `user-select: none` on non-text UI chrome (`.toolbar`, `.pane-title`, `.folder-item`, `.msg-row`, and `body.row-dragging, body.row-dragging *`), block `selectstart` while drag state is active, call `window.getSelection()?.removeAllRanges()` when drag activates, and clean up on `pointercancel`.

4. **WebKitGTK native `contenteditable` clipboard paste inserts `blob:` URLs** *(caught on bare-metal Ubuntu 26.10)*
   - On Wayland/WebKitGTK, pasting a screenshot (`Ctrl+V`) into `contenteditable` can bypass `clipboardData.items` and insert `<img src="blob:tauri://localhost/...">`. If not normalized before saving, that raw `blob:` URI gets persisted to PST and rightly blocked by `oo-html` in the reading pane.
   - **Rule:** In the Compose `paste` handler, inspect both `clipboardData.items` and `clipboardData.files` for `image/*`; after native paste, normalize any `img[src^="blob:"]` into a `data:image/...;base64,...` URI (trying `fetch(blobUrl)` first to preserve original bytes, with an offscreen `<canvas>` PNG fallback), and also run normalization inside the save/send pipeline before rewriting inline images to `cid:` attachments.

5. **Platform-specific custom URI scheme origin (`oo-img`)**
   - On Windows (WebView2, default `use_https_scheme: false`), Tauri v2 serves custom scheme `oo-img` at `http://oo-img.localhost/...`.
   - On Linux (WebKitGTK) and macOS (WKWebView), it serves `oo-img://localhost/...`.
   - **Rule:** Derive both the rewritten `<img src>` prefix and the `<meta http-equiv="Content-Security-Policy">` `img-src` origin from `cfg!(target_os = "windows")`, and always return `Access-Control-Allow-Origin: *`, `X-Content-Type-Options: nosniff`, and `Cache-Control: no-store` from the protocol handler so `<iframe sandbox="">` (opaque origin) can load approved images without needing `allow-same-origin`.

6. **Inline image resizing & draft round-trip in `contenteditable`**
   - Neither Chromium/WebView2 nor WebKitGTK provides native resize handles on `<img>` inside `contenteditable`.
   - **Rule:** Use an explicit click-to-select overlay with a pointer-driven corner handle and width presets (`25% / 50% / 75% / 100%`) that write explicit `width` attributes + `style="width:...px;height:auto;"`. On draft reopen (`load_draft_for_compose`), convert inline `cid:` attachments back into validated `data:` URIs.

7. **Pure-Rust TLS & Linux Secret Service (`oo7`) — zero OpenSSL runtime dependency**
   - Using `reqwest` with `rustls-tls` and `oo7 = "0.4"` with `features = ["native_crypto", "tokio"]` eliminates `libssl` from the Linux binary's `DT_NEEDED` list.
   - Note for `oo7 0.4.3`: `Collection::create_item(..., None)` and `Item::delete(None)` require the trailing `Option<WindowIdentifier>` argument.

8. **Single-instance plugin ordering**
   - Register `tauri_plugin_single_instance::init(...)` as the **first** plugin on `tauri::Builder::default()`.

9. **Binary & package footprint**
   - Linux release binary (stripped): **~20 MB** (`openoutlook-desktop`), packaged as a **5.1 MB** `.deb` (`dist/openoutlook-rust-spike_0.1.0_amd64.deb`) — compared to ~270 MB of bundled `chrome-headless-shell` in the Avalonia desktop app.

---

## 3. Artifacts & Build Inventory

### Workspace Crates
- `native/openpst/` — 45 vendored C11 source/header/test/tool files (plain C11 PST/OST engine, zero third-party deps).
- `crates/openpst-sys/` — `cc::Build` static compilation + full `openpst.h` FFI declarations.
- `crates/openpst/` — Safe Rust wrapper (`Pst`, `Message<'_>`, `Drop`, `Send + !Sync`) + round-trip unit test.
- `crates/oo-html/` — HTML5 sanitizer (`kuchikiki` / `html5ever`), `SafeInlineImage` magic-byte & pixel-budget validator, `SafeRemoteImageLoader` URL & public-IP filter, `@media print` & empty-selector CSS tracking-beacon filter + 3 unit tests.
- `apps/desktop/` — Tauri v2 spike app (`src-tauri/` + vanilla `frontend/`, zero npm build pipeline) + sample PST unit test.

### Build Artifacts
- **Windows 11 debug binary:** `target/debug/openoutlook-desktop.exe` (0 loose DLLs; `cargo test --workspace` 5/5 passed).
- **Ubuntu 26.04 / 26.10 (`amd64`) `.deb`:** `dist/openoutlook-rust-spike_0.1.0_amd64.deb` (5.1 MB, built in clean `ubuntu:26.04` container with `rustc 1.100.1`, `cargo test --workspace` 5/5 passed, `readelf -d` / `ldd` confirmed static `openpst` and zero `libssl`, verified on bare-metal Ubuntu 26.10).
- **Linux `.deb` packaging script:** `scripts/build-linux-deb.sh`.

---

## 4. Rebuilding the Linux `.deb`

### Option A: From Bare-Metal Linux via Docker (`ubuntu:26.04` builder — recommended)
Building in an `ubuntu:26.04` Docker container avoids host `apt` version-skew on upgraded Ubuntu 26.10 systems and guarantees Ubuntu 26.04 LTS + 26.10 ABI compatibility, with persistent Cargo & target caches (`openoutlook-cargo-cache`, `openoutlook-target-cache`) for fast incremental rebuilds.

The `openoutlook-rust-builder:ubuntu26.04` image is already built locally on this Linux host (with `rustc 1.100.1` + `libwebkit2gtk-4.1-dev` + `libgtk-3-dev`).

### Option B: From Windows (via WSL2 Ubuntu 26.04)

```powershell
# 1. Sync workspace sources to native WSL2 ext4 (fast builds, avoids NTFS/9P target collision)
wsl -d Ubuntu -- bash -lc "set -e; rm -rf /tmp/oo-linux-build && mkdir -p /tmp/oo-linux-build; cp -a /path/to/OpenOutlookRust/{Cargo.toml,Cargo.lock,native,crates,apps} /tmp/oo-linux-build/"

# 2. Run Linux tests and build release binary
wsl -d Ubuntu -- bash -lc "cd /tmp/oo-linux-build && ~/.cargo/bin/cargo test --workspace && ~/.cargo/bin/cargo build --release -p openoutlook-desktop"

# 3. Package .deb into dist/openoutlook-rust_0.1.7_amd64.deb
wsl -d Ubuntu -- bash /path/to/OpenOutlookRust/scripts/build-linux-deb.sh
```

---

## 5. Bare-Metal Ubuntu GNOME/Wayland Verification Checklist (Completed)

Verified on bare-metal Ubuntu 26.10 GNOME/Wayland (`wayland-0`, `libwebkit2gtk-4.1-0 2.52.6-1ubuntu1`, NVIDIA `615.71.09`):

- [x] Top toolbar reports `linux/x86_64 · wayland (wayland-0) · openpst 0.3.0`.
- [x] **Create Sample PST**: inline `cid:` banner & badge render via `oo-img://localhost`, table selection & `Ctrl+C` copy preserves tabs, sRGB swatches accurate, **Show External Images** loads remote image while tracking pixels & CSS beacons stay stripped.
- [x] **Newsletters → 50-card scroll test**: very smooth scrolling, crisp HiDPI text, zero Wayland/GPU/DMA-BUF flicker with default env vars (no `WEBKIT_DISABLE_DMABUF_RENDERER=1` required).
- [x] **New Message (2nd Window)**: popout window focus/typing, `Ctrl+V` screenshot paste (verified after WebKitGTK `blob:` → `data:`/`cid:` fix), drag/preset image resize, **Save Draft to Sample PST**, and reopen saved draft via double-click / **Edit Draft in Popout Window** with inline image intact.
- [x] **OS basics**: drag message #4 onto **Archive** (pointer drag verified clean after `-webkit-user-select: none` + `selectstart` fix), drag a file from Nautilus onto the window (`tauri://drag-drop`), **Probe OS Secret Store** (`PASS` against unlocked GNOME Keyring), and second-instance launch exits cleanly and wakes main window (`Single-instance: 1`).

---

## 6. Decision & Next Steps (Phase 1 Full Port Kickoff)

With **all 4 spike gates passing** on both Windows 11 and bare-metal Linux GNOME/Wayland, the **Rust Core + Statically Linked `native/openpst` + Tauri v2** architecture is validated.

### Planned Phase 1 Execution Order (per [HANDOFF.md](HANDOFF.md))
1. **Core Domain & Safe PST Layer (`oo-domain` + expand `openpst`)**
   - Port `OpenOutlook.Domain` models, account/settings persistence (`~/.config/OpenOutlook/`, `~/.local/share/OpenOutlook/`), and full `openpst` read/write/search/repair/folder/lock (`.lck`) operations.
   - Establish reusable Linux Docker build script in `scripts/` + CI-style workspace tests.
2. **Authentication & Secret Store (`oo-auth`)**
   - Port OAuth 2.0 PKCE + loopback listener for Microsoft & Google.
   - Port Windows Credential Manager (`advapi32`, 2,000-byte chunking for >2560 B tokens) and Linux Secret Service (`oo7`, persistent unlocked default keyring verification).
3. **Offline Mirror & Sync Engine (`oo-mirror`)**
   - Port `<address>.pst` + `<address>.sync` (SQLite via bundled `rusqlite`), 12-month window, 25 MB attachment cap, tombstones, optimistic local mutations + background sync queue.
4. **Providers (`oo-graph` + `oo-gmail`)**
   - Port Microsoft Graph (`$batch` of 20, `Retry-After`, `PR_MESSAGE_SIZE` extended property, MIME import/export, permanent-delete guard, Calendar, People/Contacts).
   - Port Gmail REST API + local MIME builder (25 MB limit).
5. **Hotmail Junk Cleaner (`oo-junk`)**
   - Port 19 header/subject rules, shared `junk-keywords.json`, Safe/Blocked Senders (`junk-lists.json`), Inbox spam check ticks, Junk Email marks, and read-only `.ost` junk-list importer.
6. **Production Tauri v2 Desktop Shell (`apps/desktop`)**
   - Carry forward all 9 engineering findings from Section 2 into the full Outlook-style UI (Ribbon, Backstage, grouped virtualized message list, Reading Pane with Trust Center, multi-window Compose, Calendar, People, and Linux Unity D-Bus dock badge + Windows taskbar badge).
   - Port critical regression tests from `OpenOutlook.Tests` (`docs/EDGE_CASES.md`).
