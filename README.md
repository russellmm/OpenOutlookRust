# OpenOutlook

**A fast, lightweight, offline-first desktop email, calendar, reminders, and contacts client written in Rust.**

OpenOutlook pairs a pure-Rust `.pst` mailbox engine (`openpst-rs`) with a native [Tauri v2](https://v2.tauri.app/) desktop shell (`WebKitGTK` on Linux, `WebView2` on Windows) and a compiled Rust-WASM interface. Its familiar 3-pane workspace, tabbed ribbon, keyboard shortcuts, and integrated Calendar and People views are designed to feel immediately natural to anyone coming from popular desktop email clients—without Electron bloat, cloud lock-in, or telemetry.

![OpenOutlook 3-pane Mail workspace in Light theme](docs/screenshots/mail-light.png)

---

## Why OpenOutlook?

- **Fast & tiny native footprint:** ~8.2 MB Linux `.deb` package and ~19 MB self-contained Windows executable. Uses the OS webview instead of bundling Chromium, links zero C code in the app, and has **zero OpenSSL runtime dependencies** (pure-Rust `rustls` + OS secret storage).
- **True offline-first ownership:** Cloud accounts (Microsoft 365 / Outlook.com / Hotmail and Google Gmail) are mirrored locally into standard Unicode `.pst` files with SQLite WAL sync metadata, mounted right alongside any local `.pst` or `.ost` archives.
- **Familiar desktop ergonomics:** Multi-account folder tree, date-grouped message list, customizable columns, sandboxed reading pane, popout windows, system tray notifications, and comprehensive keyboard shortcuts.
- **Security & privacy by design:** Script-free sandboxed email rendering, automatic external image blocking, tracking-pixel & CSS-beacon stripping, phishing link warnings, a 20-rule Junk & Inbox Cleaner, OS keyring token storage, and zero telemetry.

---

## Visual Tour & Capabilities

### Mail Workspace & Multi-Account Sync

Manage multiple cloud mailboxes and local archive files side-by-side in one unified folder pane—complete with Light and Dark themes, Normal / Condensed (`120px`) / Hidden folder pane modes, Single-Line Grid or Compact 2-Line lists, drag-to-reorder folders and stores, and a customizable **Field Chooser** (From, Subject, Folder, Received, Size, To, Cc, Sent, Importance, Conversation, Message Class).

![OpenOutlook 3-pane Mail workspace in Dark theme](docs/screenshots/mail-dark.png)

- **Microsoft 365 / Hotmail / Outlook.com (Graph API) & Google Gmail (REST API):** Replicates each mailbox within your chosen offline window (**1, 3, 6, 12, or 24 months, or All**; default 12 months). Gmail labels map to folders like a traditional desktop client.
- **Fast two-phase startup sync:** Right after local stores mount on launch, Phase 1 runs incremental Graph Inbox delta and Gmail change history so brand-new mail, read/flag changes, **and** server-side deletions/moves reflect in seconds—followed immediately by Phase 2 full reconciliation across all remaining folders, Calendar, and Contacts.
- **Instant local actions & background outbox:** Deleting, moving, flagging, or marking messages read/unread applies locally with zero UI lag and pushes silently every 4 seconds in the background (`$batch` of 20 on Graph with move ID rebinding).
- **Cross-store Move, Copy & Drag-and-Drop:** Move or copy messages between any combination of Microsoft, Gmail, and local writable `.pst` stores (`Ctrl+Shift+V` / `Ctrl+Shift+Y` or right-drag **Move Here / Copy Here**), preserving headers and attachments via lossless MAPI or RFC 2822 MIME transfer.
- **Archive safety:** Existing `.pst` and `.ost` archives open **Read-Only by default**. Editing Unicode `.pst` files requires explicit per-file opt-in in **Account Settings → Data Files**.
- **Tray & Dock Notifications:** System tray icon with unread badge, optional **Close to system tray**, and native taskbar / Unity D-Bus dock unread counters.

---

### Rich Compose, Attachments & Offline Spell Checking

Draft formatted HTML or plain-text emails in a dedicated multi-window composer with inline images, drag-and-drop attachments, reply/forward quoting, address autocomplete, and 100% offline spell checking.

![OpenOutlook Compose window](docs/screenshots/compose.png)

- **Formatting & attachments:** Rich text toolbar (font, size, bold/italic/underline, highlight, color, lists, alignment, indent), inline pasted screenshots, resizable inline pictures, signature support, and `.eml` export (`F12`).
- **Offline spell checking (`F7`):** Live spell-check-as-you-type, pre-send spell check, personal custom dictionary, and proofing filters (ignore uppercase, numbers, URLs/emails, quoted reply text, repeated words). Powered by the native Windows `ISpellChecker` API on Windows and a pure-Rust Hunspell/system dictionary engine on Linux—zero text is ever sent to a third-party server.
- **Attachment safety:** Inline preview chips for saving or opening attachments while blocking 41 risky executable, script, and container extensions.

---

### Integrated Calendar & Reminders

Stay on top of your schedule without leaving your inbox.

![OpenOutlook Calendar Work Week view](docs/screenshots/calendar.png)

- **Multiple views:** Switch between **Day**, **Work Week**, **Week**, **Next 7 Days**, and **Month** views with dual side-by-side mini-month navigators, work-hour shading, all-day banners, and automatic overlapping-event columns.
- **Event management:** Create, edit, and delete appointments and meetings synced directly with your Microsoft account calendars.
- **Standalone Reminders window:** Polls upcoming reminders independently of mailbox sync and pops up a dedicated window with **Dismiss**, **Dismiss All**, and configurable **Snooze** intervals.

---

### Integrated People & Contacts

Browse, search, and manage contacts across accounts in a clean 4-column workspace.

![OpenOutlook People and Contacts view](docs/screenshots/people.png)

- **Fast lookup:** Instant accent-insensitive search, vertical **A–Z** jump bar, and People Card or tabular List views.
- **Full contact editing:** Edit names, company, job title, multiple email addresses, phone numbers, notes, and upload/display contact photos, or jump straight into a new email or meeting invite from any contact card.

---

### Security, Privacy & Junk Mail Protection

OpenOutlook treats every incoming email as untrusted input by default:

- **Sandboxed HTML reading pane:** Emails render inside a script-free `<iframe sandbox="allow-same-origin" referrerpolicy="no-referrer">` with strict Content Security Policy (CSP) and HTML5 tree sanitization.
- **External image & tracker blocking:** Remote images are blocked until you choose **Download Pictures**, **Trust Sender**, or **Trust Domain**. Approved images stream through an SSRF-hardened proxy that blocks private/loopback IP ranges and strips `1×1` tracking pixels and CSS beacons.
- **Phishing protection & dark-mode readability:** Warns before opening links whose visible text disguises a different destination, and neutralizes broken dark-mode email CSS so marketing messages never render white-on-white.
- **20-Rule Junk & Inbox Cleaner:** Inspects headers, SPF/DKIM/DMARC authentication, brand impersonation, hidden Unicode characters, bulk/spam confidence scores, and sender/subject patterns—paired with 5-tab **Junk E-mail Options** (Safe Senders, Safe Recipients, Blocked Senders/Domains, Blocked TLDs, From-line keywords), preview-before-delete **Junk Scan**, and optional scheduled auto-clean.
- **Local credential isolation:** OAuth 2.0 PKCE tokens are stored strictly in the OS credential store (Windows Credential Manager / Linux Secret Service via `oo7`)—never in plaintext config files.

---

### Pure-Rust PST Engine (`openpst-rs`)

OpenOutlook's storage layer is [`openpst-rs`](crates/openpst-rs/README.md), a `#![forbid(unsafe_code)]` pure-Rust PST engine:

- Atomic, crash-journaled in-place writes to standard Unicode `.pst` files.
- Built-in integrity checking, verification, and repair (**Check & Verify**, rules R1–R14).
- Supports archive files over **8 GB** with no arbitrary message or attachment size ceiling below the 4 GiB format limit.

---

### Diagnostics, Sync Log & Multi-GPU Control

- **Live Sync & Activity Log:** Every startup sync, background outbox push, Inbox poll, and manual Send/Receive is recorded (with automatic secret redaction) to a 2 MiB rotating `openoutlook-rust.log` and streamed live into **Send/Receive → Sync Log** (or by clicking the bottom-right sync status pill).
- **One-click re-authentication:** Distinguishes offline network errors from expired OAuth sessions, surfacing a clear **`⚠ Sign-in expired`** badge with a one-click **`Sign In Again`** action that reconnects in place without deleting your local mirror.
- **Linux Multi-GPU Selection:** On multi-GPU or hybrid NVIDIA/Intel/AMD Linux desktops, choose which GPU handles WebKitGTK rendering under **File → Options → Advanced → Display & GPU Rendering** so dedicated compute GPUs remain untouched.

---

## Keyboard Shortcuts

| Category | Shortcuts |
|---|---|
| **Compose & Respond** | `Ctrl+N` / `Ctrl+Shift+M` New email · `Ctrl+R` Reply · `Ctrl+Shift+R` Reply All · `Ctrl+F` Forward |
| **Open & Export** | `Enter` / `Ctrl+O` Open in popout window · `Ctrl+P` Print · `F12` Export `.eml` |
| **Triage** | `Delete` / `Ctrl+D` Delete · `Shift+Delete` Permanent delete (confirms) · `Backspace` Archive · `Insert` Toggle flag · `Ctrl+Q` / `Ctrl+U` Mark read/unread · `Ctrl+Alt+J` Junk · `Ctrl+Alt+Shift+J` Not junk |
| **Organize** | `Ctrl+Shift+V` Move to folder · `Ctrl+Shift+Y` Copy to folder · `Ctrl+Shift+E` New folder · `F2` Rename folder |
| **Navigate & Search** | `Ctrl+E` / `F3` Search · `Ctrl+Y` Go to folder · `Ctrl+Shift+I` Inbox · `Home` / `End` · `↑` / `↓` (+`Shift` multi-select) · `Ctrl+A` Select all · `Space` Page through |
| **View & Sync** | `Ctrl+=` / `Ctrl+-` / `Ctrl+0` Reading-pane zoom · `F9` / `Ctrl+M` Sync all accounts · `Shift+F9` Sync active account |
| **Modules** | `Ctrl+1` Mail · `Ctrl+2` Calendar · `Ctrl+3` People · `Ctrl+Shift+B` Address Book · `Ctrl+Shift+A` Appointment · `Ctrl+Shift+Q` Meeting · `Ctrl+Shift+C` Contact |
| **Compose Window** | `Alt+S` / `Ctrl+Enter` Send · `Ctrl+S` Save draft · `F7` Check spelling · `Ctrl+K` Check names · `Ctrl+Shift+>` / `<` Font size |
| **Popout Reader** | `Ctrl+R` · `Ctrl+Shift+R` · `Ctrl+F` · `Delete` · `F12` · `Ctrl+P` · `Esc` Close |

---

## Installation

### Windows (Windows 10 / 11 x64)

#### Option 1: Standalone Folder (Recommended)
1. **Prerequisites:** Windows 11 includes the **Microsoft Edge WebView2 Runtime** out of the box. On Windows 10, install the [Evergreen WebView2 Runtime](https://developer.microsoft.com/en-us/microsoft-edge/webview2/) if it is not already present.
2. Copy the standalone build folder (`dist/windows-x64/`, or download from Releases) to a permanent location such as `C:\Programs\OpenOutlook\`. It contains:
   - `OpenOutlook.exe` (self-contained binary, zero MinGW/OpenSSL DLL dependencies)
   - `WebView2Loader.dll`
   - `openoutlook-oauth.json` *(optional — see [OAuth Credentials Setup](#oauth-credentials-setup) below)*
3. Double-click **`OpenOutlook.exe`** to launch. Optionally right-click `OpenOutlook.exe` → **Pin to Start** or **Create shortcut**.

#### Option 2: Build Natively on Windows
Requires [Rust](https://rustup.rs/) (stable MSVC toolchain), `wasm-bindgen-cli`, and the Visual Studio C++ Build Tools:

```powershell
# 1. Install the wasm32 target & wasm-bindgen CLI (one-time)
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli

# 2. Build the Rust-WASM UI bundle
.\scripts\build-wasm-ui.ps1

# 3. Build the release executable
cargo build --release -p openoutlook-desktop
# Output: target\release\openoutlook-desktop.exe
```

---

### Linux (Ubuntu / Debian & x86_64 Distributions)

#### Option 1: Per-User Install from `.deb` (No `sudo` Required)
If you have a built `.deb` package in `dist/openoutlook-rust_<version>_amd64.deb`:

```bash
bash scripts/install-linux-user.sh dist/openoutlook-rust_0.1.46_amd64.deb
```

This atomically installs:
- Binary: `~/.local/bin/openoutlook-desktop`
- Icons: `~/.local/share/icons/hicolor/*/apps/openoutlook-rust.png`
- Desktop entry: `~/.local/share/applications/openoutlook-rust.desktop` (appears in your Apps menu as **OpenOutlook Rust**)

#### Option 2: System-Wide `.deb` Install (Ubuntu / Debian)
```bash
sudo apt install ./dist/openoutlook-rust_0.1.46_amd64.deb
```

#### Runtime Libraries (Linux)
OpenOutlook requires standard desktop GTK / WebKitGTK libraries (installed automatically by `apt` when using the `.deb`):
- `libwebkit2gtk-4.1-0`, `libgtk-3-0`, `libsoup-3.0-0`, `libjavascriptcoregtk-4.1-0`, `libdbus-1-3`
- Optional (for system tray icon on GNOME/KDE): `libayatana-appindicator3-1`
- Optional (for Linux offline spell checking): system Hunspell dictionaries such as `hunspell-en-us` (`/usr/share/hunspell/*.dic`)
- An active Secret Service keyring (`gnome-keyring` / `kwallet`) for encrypted OAuth token storage

#### Option 3: Build from Source on Linux
```bash
# 1. Install build prerequisites (Ubuntu/Debian)
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev \
  libayatana-appindicator3-dev librsvg2-dev

# 2. Build the Rust-WASM UI bundle
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli
bash scripts/build-wasm-ui.sh

# 3. Build, package as .deb, and install for the current user
cargo build --release -p openoutlook-desktop
OO_BUILD_DIR="$PWD" bash scripts/build-linux-deb.sh
bash scripts/install-linux-user.sh
```

#### Option 4: Reproducible Docker Builds (Linux `.deb` & Windows `.exe`)
If Docker is available with the builder images:
```bash
bash scripts/build-linux-docker.sh all    # test + clippy + release .deb + user install
bash scripts/build-windows-docker.sh      # cross-compile dist/windows-x64/OpenOutlook.exe
```

---

## OAuth Credentials Setup

To connect **Microsoft 365 / Outlook.com / Hotmail** or **Google Gmail** accounts in a self-built copy, supply your own OAuth 2.0 Desktop (PKCE loopback) client credentials in one of two ways:

1. **In the app UI:** Open **File → Account Information → Accounts** and enter your Microsoft Client ID and/or Google Client ID + Client Secret directly.
2. **Via JSON file:** Place an `openoutlook-oauth.json` file next to the executable, in your config directory (`openoutlook-rust-oauth.json`), or in the repository root before compiling (gitignored; embedded at compile time if present):

```json
{
  "microsoftClientId": "your-microsoft-entra-client-id",
  "microsoftTenant": "consumers",
  "googleClientId": "your-google-desktop-client-id.apps.googleusercontent.com",
  "googleClientSecret": "your-google-desktop-client-secret"
}
```

- **Microsoft Entra ID:** Register a Public Client / Desktop app with redirect URI `http://localhost/callback` and delegated Graph permissions (`Mail.ReadWrite`, `Mail.Send`, `Calendars.ReadWrite`, `Contacts.ReadWrite`, `User.Read`, `offline_access`).
- **Google Cloud Console:** Create a **Desktop app** OAuth client ID with Gmail API enabled (`https://mail.google.com/`). See [PRIVACY.md](PRIVACY.md) and [TERMS.md](TERMS.md) for the OAuth consent branding pages.

> **Local PST/OST only:** No OAuth credentials are needed if you only want to browse, search, verify, or edit local `.pst` and `.ost` archive files.

---

## Where Your Data Lives

OpenOutlook keeps all configuration, mirrors, and logs in standard OS user directories with restrictive permissions (`0700` dirs / `0600` files on Unix):

| Data | Linux | Windows |
|---|---|---|
| **Config & UI state** | `~/.config/OpenOutlook/openoutlook-rust-*.json` | `%APPDATA%\OpenOutlook\openoutlook-rust-*.json` |
| **Offline `.pst` mirrors & `.sync` DBs** | `~/.local/share/OpenOutlook/rust-mirrors/` | `%LOCALAPPDATA%\OpenOutlook\rust-mirrors\` |
| **Sync & crash logs** | `~/.local/state/OpenOutlook/openoutlook-rust.log` | `%LOCALAPPDATA%\OpenOutlook\openoutlook-rust.log` |
| **OAuth tokens** | OS Secret Service (`gnome-keyring` / `kwallet`) | Windows Credential Manager |

---

## Workspace Architecture & Developer Guide

The repository is organized as a 13-crate Cargo workspace plus the standalone `wasm32` UI crate:

- `crates/openpst-rs` — Pure-Rust PST reader, crash-journaled writer, cross-PST copy, search, RTF→HTML, and integrity check/repair ([README](crates/openpst-rs/README.md))
- `crates/openpst-text` — Unicode search folding & HTML5 named entities
- `crates/pstlab` — PST inspection CLI (`pstop`) and interactive PST Lab test bench ([README](crates/pstlab/README.md))
- `crates/oo-ipc` — Shared `wasm32`-compatible IPC DTOs between backend and UI
- `crates/oo-domain` — Domain models, settings, calendar/contact/message view models, atomic config storage
- `crates/oo-auth` — OAuth 2.0 PKCE + loopback callback server + OS keyring token manager
- `crates/oo-graph` / `crates/oo-gmail` — Microsoft Graph & Gmail REST API clients + RFC 2822 MIME builder
- `crates/oo-mirror` — Local `.pst` + SQLite WAL mirror, sync windows, tombstones, optimistic outbox
- `crates/oo-html` — HTML email sanitizer, CSP lock-down, `oo-img` URL rewriter, tracker stripper
- `crates/oo-junk` — 20-rule Junk & Inbox Cleaner engine, Safe/Blocked lists, `.txt` import/export
- `crates/oo-spell` — Offline spell-checking engine (Windows `ISpellChecker` + pure-Rust Linux Hunspell)
- `apps/desktop/src-tauri` — Tauri v2 desktop backend, background sync scheduler, system tray, custom `oo-img` URI scheme
- `apps/desktop/ui-wasm` — Leptos 0.7 Rust-WASM frontend powering Mail, Calendar, People, Compose, Reader, and Reminders

### Running Tests & Lints

```bash
# Workspace unit & integration tests
cargo test --workspace

# Strict clippy checks (native workspace + WASM UI)
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --manifest-path apps/desktop/ui-wasm/Cargo.toml --target wasm32-unknown-unknown -- -D warnings
```

### Additional Documentation

- [DESIGN_SPEC.md](DESIGN_SPEC.md) — Full architecture, sync engine, security pipeline, and UI specification
- [HANDOFF.md](HANDOFF.md) — Complete version history, verification logs, and prioritized roadmap
- [crates/openpst-rs/README.md](crates/openpst-rs/README.md) — Pure-Rust PST engine architecture & testing guide
- [SPELLCHECK_PLAN.md](SPELLCHECK_PLAN.md) — Offline spell-checking & proofing architecture
- [CODE_REVIEW_2026-12-10.md](CODE_REVIEW_2026-12-10.md) — Security review & hardening log
- [PRIVACY.md](PRIVACY.md) · [TERMS.md](TERMS.md) — Privacy policy and terms of use

---

## Contributing & License

Bug reports, pull requests, and real-world `.pst`/sync testing feedback are welcome! Please run `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings` before opening a PR, and never commit personal `.pst` files, logs, or `openoutlook-oauth.json`.

Licensed under the **MIT License**.
