# OpenOutlookRust

**Classic Microsoft Outlook desktop email, calendar, reminders, and contacts client** built in **Rust + the pure-Rust PST engine `openpst-rs` + Tauri v2** (`WebKitGTK` on Linux / `WebView2` on Windows).

- **Tiny native footprint:** ~7.4 MB Linux `.deb`, zero bundled Chromium, no C code in the app, and **zero OpenSSL runtime dependency** (pure-Rust `rustls` + `oo7` `native_crypto`).
- **Offline-first PST engine in pure Rust:** [`openpst-rs`](crates/openpst-rs/README.md) (`forbid(unsafe_code)`) reads and edits Unicode PSTs in place with atomic crash-journaled writes, SCANPST-style checking & repair (`check` / `verify` / `fix`, rules R1–R14), files over 8 GB, and no message size cap. It is a port of the original OpenOutlook C11 engine (which stays in that project), verified byte for byte against it.
- **Comprehensive documentation:** See [DESIGN_SPEC.md](DESIGN_SPEC.md) for the complete architecture & technical specification, [crates/openpst-rs/README.md](crates/openpst-rs/README.md) for the PST engine, [HANDOFF.md](HANDOFF.md) for build history and prioritized next steps, [rustmigration.md](rustmigration.md) for the JS-to-Rust migration record, [CODE_REVIEW_2026-12-10.md](CODE_REVIEW_2026-12-10.md) for the code review & hardening log, [SPELLCHECK_PLAN.md](SPELLCHECK_PLAN.md) for spell-checking architecture, and [PRIVACY.md](PRIVACY.md) / [TERMS.md](TERMS.md) for OAuth branding policies.

---

## Highlights (`v0.1.46 / Rev 71`)

### Mail, Tray/Dock Notifications & Multi-Store Management
- **Microsoft 365 / Outlook.com / Hotmail (Graph API)** and **Google Gmail (REST API)** offline mirrors (`<email>.pst` + SQLite WAL `.sync`) that replicate the online mailbox within a chosen window (**Mail to keep offline**: 1–24 months or All, default 12; Graph delta per folder, Gmail history with one copy per label like Outlook), mounted simultaneously alongside read-only-by-default `.pst`/`.ost` archives (with opt-in editing for Unicode-512 `.pst` files).
- **100% Pure Rust-WASM Classic Microsoft Outlook 3-Pane UI (`oo-ui-wasm`):** Office Light & Dark themes, Ribbon (`File`, `Home`, `Send / Receive`, `Folder`, `View`, `Help`), Backstage `File` menu, 4-tab Account Settings, full `File → Options` dialog, **Folder Pane Normal / Condensed (`120px`) / Off** layout (`View → Folder Pane ▾` and header `«`/`»` toggle, persisted across restarts), Single-Line Grid & Compact 2-Line views, date grouping, column sorting, resizable and drag-to-reorder columns plus a **Field Chooser** (View → Field Chooser or right-click the header) that adds To, Cc, Sent, Importance, Conversation and Message Class or removes From, Received and Size, search **In Folder** column, reading-pane zoom controls (`50%–200%`), and popout message reader — all compiled to one shared Leptos 0.7 Rust-WASM bundle (`oo_ui_wasm_bg.wasm`), with **99.9% of handwritten JS eliminated** (only 13 lines / 491 bytes of ES module `boot-*.js` loaders remain across all 4 windows).
- **System Tray New-Mail Indicator, Close-to-Tray & Taskbar/Dock Unread Badge:** Tauri v2 tray icon with anti-aliased red new-mail badge, dynamic tooltip, tray menu (`Open Inbox`, `Send / Receive All`, `Clear New Mail Indicator`, `Quit OpenOutlook`), and opt-in **Close to system tray** (**File → Options → General**) so clicking `×` hides to the tray while **File → Exit** and **Tray → Quit** exit cleanly, plus persistent Linux Unity D-Bus dock unread count badge (`com.canonical.Unity.LauncherEntry.Update` via pure-Rust `zbus`), macOS dock badge, and Windows taskbar overlay icon — dispatched lock-free onto the main thread (`app.run_on_main_thread`) and tied live to **File → Options → Mail → Message arrival → Show an envelope icon in the taskbar**.
- **Offline Resilience & Non-Blocking Backend:** 10s connect timeouts on Graph/Gmail/OAuth, 4s DNS timeout in `remote_img`, explicit offline status reporting without clearing active reminders or outbox queues, panic crash log (`openoutlook-rust-crash.log`), deferred-drop WASM closure management (`ClosureBag`), and `async` + `spawn_blocking` PST/file commands.
- **Linux Multi-GPU WebKitGTK Binding:** Slot-independent GPU selector under **File → Options → Advanced → Display & GPU Rendering** (`Automatic — Default display GPU`, per-GPU `pci:vvvv:dddd` / `uuid:GPU-...`, or `System default`) with automatic fallback to the active display GPU and multi-GPU NVIDIA / XWayland safe rendering (`WEBKIT_DISABLE_DMABUF_RENDERER=1` + `GDK_BACKEND=x11`) so headless compute/LLM GPUs remain at `0 MiB`.
- **Cross-Store Move / Copy & Drag-and-Drop:** Outlook-style Move/Copy Items modal (`Ctrl+Shift+V` with live `New…` folder creation), right-drag **Move Here / Copy Here**, lossless PST↔PST & cross-cloud RFC 2822 MIME transfers, and child folder drag-to-reorder.
- **Fast Background Sync, Persistent Sync Logging & One-Click Re-Sign-In:** Two-phase startup sync right after stores mount (when automatic Send/Receive is enabled): Phase 1 runs incremental Inbox Graph delta / Gmail history so brand-new mail **and** server-side deletions/moves/read changes appear in ~1–3 seconds, followed immediately by Phase 2 full reconciliation across all remaining folders, Calendar, and Contacts without waiting for the first periodic timer tick. Also includes 4-second detached outbox push (`$batch` of 20 with Graph move ID rebinding), 32-second incremental Inbox poll, post-send Sent/Inbox refresh, and configurable full sync interval — all recorded with secret redaction into a 2 MiB rotating `openoutlook-rust.log`, streamed live into **Sync & Activity Log** (accessible from the clickable bottom-right sync status pill, **Send/Receive → Sync Log**, or **Help → Diagnostics Log** with Refresh / Copy / Open Log Folder / Clear). Live per-account OAuth expiry tracking distinguishes `invalid_grant`/401 failures from offline errors, surfaces a red **`⚠ Sign-in expired`** badge in **File → Account Information**, **File → Office Account**, and **Account Settings → Email**, and provides a one-click **`Sign In Again`** button that reconnects in place without removing your local mailbox mirror.
- **Window Geometry Persistence:** Saves and restores the main window's position, size, and maximized state in `openoutlook-rust-ui-state.json` (on move/resize/close/exit, filtering minimized sentinels and validating against attached monitors so disconnected displays never leave the window off-screen).

### Keyboard Shortcuts (classic Outlook)
Moving through the message list with the keys scrolls only when the selected message would leave view, so the newest mail stays on top.

| Area | Keys |
|---|---|
| Respond | `Ctrl+R` Reply · `Ctrl+Shift+R` Reply All · `Ctrl+F` Forward · `Ctrl+N` / `Ctrl+Shift+M` New message |
| Open / save | `Enter` or `Ctrl+O` open in window · `Ctrl+P` print · `F12` Save As .eml |
| Triage | `Delete` / `Ctrl+D` delete · `Shift+Delete` permanent delete (asks first) · `Backspace` archive · `Insert` flag on/off · `Ctrl+Q` / `Ctrl+U` read/unread · `Ctrl+Alt+J` junk · `Ctrl+Alt+Shift+J` not junk |
| File | `Ctrl+Shift+V` move to folder · `Ctrl+Shift+Y` copy to folder |
| Navigate | `Ctrl+E` / `F3` search · `Ctrl+Y` go to folder · `Ctrl+Shift+I` Inbox · `Home` / `End` · `↑` / `↓` (+`Shift` to extend) · `Ctrl+A` · `Space` page through |
| Folders & view | `Ctrl+Shift+E` new folder · `F2` rename folder · `Ctrl+=` / `Ctrl+-` / `Ctrl+0` reading-pane zoom |
| Send / Receive | `F9` / `Ctrl+M` all accounts · `Shift+F9` active account |
| Modules | `Ctrl+1` Mail · `Ctrl+2` Calendar · `Ctrl+3` People · `Ctrl+Shift+B` address book · `Ctrl+Shift+A` appointment · `Ctrl+Shift+Q` meeting · `Ctrl+Shift+C` contact |
| Popout reader | `Ctrl+R` · `Ctrl+Shift+R` · `Ctrl+F` · `Delete` · `F12` · `Ctrl+P` · `Esc` closes |
| Compose | `Alt+S` / `Ctrl+Enter` send · `Ctrl+S` save draft · `F7` check spelling · `Ctrl+K` check names · `Ctrl+Shift+B` Select Names · `Ctrl+Shift+>` / `<` font size |

### Security, Privacy & Junk Cleaner
- **Instant Sandboxed HTML Reading Pane:** script-free `<iframe sandbox="allow-same-origin" referrerpolicy="no-referrer">` with strict CSP, single-pass progressive sanitization (`sanitize_email_html_progressive`), asynchronous `oo-img` URI scheme streaming approved remote images per-image without blocking email text, shared HTTP/2 + TLS keep-alive `PublicOnlyDnsResolver` SSRF proxy with 64 MB LRU cache, epoch-invalidated rendered-message cache, links opened by the app (`http`/`https` in the default browser, `mailto:` in a new message; links that mailers wrap across lines are kept, as browsers do), phishing warning for hidden or mismatched link destinations, tracking-pixel & CSS-beacon stripping, and dark-mode email CSS neutralization (`color-scheme: light only`).
- **20-Rule Junk Cleaner & Inbox Cleaner (`oo-junk`):** Safe Senders/Recipients, Blocked Senders/Domains/TLDs, brand impersonation detection, **Microsoft rated as spam** (spam confidence level 5+, on by default), a **bulk cutoff** picker (BCL 1–9, default 5), From-line keywords (add one from a message: right-click → **Junk: Add Junk Keyword…**, prefilled with the sender's name, address and @domain), Outlook `.txt` import/export, read-only `.ost` junk-list import, and tick-box Inbox Spam Check. Flagged messages are ticked and highlighted after a scan; clicking any message selects only that message (ribbon and keyboard actions never pick up the flagged ones), while the spam bar's buttons still act on every flagged message.
- **OS Credential Vault:** OAuth 2.0 PKCE tokens stored strictly in Linux Secret Service (`oo7`) or Windows Credential Manager (`advapi32` with chunking).

### WYSIWYG Compose, Calendar, Reminders & People
- **4-Tab Classic Compose Window (Leptos Rust-WASM):** Single-spaced HTML/Plain Text editor, inline clipboard image paste & resize (`25%–100%`), remote `https://` image preservation on Reply/Forward via SSRF-safe `oo-img://` editor preview (tracking pixels stripped), file attachments (Graph `createUploadSession` > 3 MiB, Gmail 25 MB MIME, Forward attachment preservation), **Offline Spell Checking (`oo-spell`, `F7` / Proofing → Spelling & pre-send check)** honoring Editor Options (native Windows `ISpellChecker` / pure-Rust Linux system dictionary, `openoutlook-rust-custom-dict.txt`, repeated-word deletion, and quoted-reply skipping without breaking HTML formatting), recipient autocomplete, **Select Names: Contacts**, and **Check Names (`Ctrl+K`)**.
- **Classic Outlook Calendar & Popout Reminders (Leptos Rust-WASM):** Contextual Calendar ribbon, dual mini-month calendars, My Calendars sidebar, Month / Week / Work Week / Day / Next 7 Days views with work-hours shading & live current-time line, Graph Appointment/Meeting CRUD, dedicated `sync_lock`-free background `reminderView` poller with auto-popup & auto-close on empty, persistent `openoutlook-rust-reminders-state.json`, and always-on-top **Reminders** popout window (Dismiss / Snooze / Dismiss All / Open Item).
- **Classic Outlook People / Contacts (Leptos Rust-WASM):** Contextual People ribbon, My Contacts folder tree, vertical A–Z jump bar, People Card vs sortable List table view, lazy-loaded Graph contact photos with initials fallback + **Photo Upload** (`PUT /me/contacts/{id}/photo/$value`), quick **Send Email** & **Meeting** actions (works for both email and phone-only contacts), and live Graph Contact CRUD.

---

## Workspace Layout

- `crates/openpst-rs/` — **The app's PST engine** in pure Rust: reader, journaled writer, folder/message ops, cross-PST copy, search, RTF→HTML, check/verify/fix ([README](crates/openpst-rs/README.md)).
- `crates/openpst-text/` — Unicode search folding & HTML5 entity lookup, used by the engine and message-list sorting.
- `crates/pstlab/` — Engine test bench: `pstop` operation scripts, PST Lab GUI with headless tests, >8 GB and SCANPST scripts ([README](crates/pstlab/README.md)).
- `crates/oo-ipc/` — `wasm32`-compatible shared IPC DTO crate (`EnvInfo`, `StoreSummary`, `DataFileRow`, `ActionResult`, `SyncSummary`, `DraftComposeData`, list-column schema constants) shared across `oo-domain`, `openoutlook-desktop`, and `oo-ui-wasm`.
- `crates/oo-domain/` — Domain models, `AppSettings`, `OutlookOptions`, `TrustCenterSettings`, `UiState` (atomic UI preferences replacing `localStorage`, including message-list column order, widths and chosen fields), shared display formatters (`display.rs`), message-list arrangement (`message_view.rs`), calendar grid & overlap layout engine (`calendar_view.rs`), contacts filtering/sorting/A–Z jump (`contacts_view.rs`), and recipient/folder-order/reminders stores.
- `crates/oo-auth/` — OAuth 2.0 PKCE + loopback redirect + OS Credential Store (`oo7` / Win32 CredMan).
- `crates/oo-graph/` — Microsoft Graph Mail, Calendar, Reminders & Contacts client.
- `crates/oo-gmail/` — Gmail REST API client & RFC 2822 MIME builder.
- `crates/oo-mirror/` — Offline PST + SQLite WAL mirror engine.
- `crates/oo-html/` — HTML5 sanitizer, Trust Center validator, dark-mode CSS filter, CSP generator, and compose HTML/plain-text/CID extraction (`compose.rs`).
- `crates/oo-junk/` — 20-rule Hotmail Junk Cleaner & Inbox Cleaner engine (incl. Microsoft spam score and an adjustable bulk cutoff), Safe/Blocked list mutators, From-line junk keywords (also added from the message right-click menu).
- `crates/oo-spell/` — Offline spell-checking engine (`tokenizer.rs`, atomic `0600` `openoutlook-rust-custom-dict.txt`, native Windows `ISpellChecker` COM backend, pure-Rust Linux system dictionary backend, and deterministic memory test backend).
- `apps/desktop/` — Modular Tauri v2 desktop host (`src-tauri/src/commands/*`), shared Leptos 0.7 Rust-WASM UI crate (`ui-wasm/` powering 100% of the UI across all 4 windows: Core 3-Pane Mail Shell, Dialogs & Backstage, Calendar, People, Compose, Popout Reader, and Reminders), and thin zero-bundler HTML/CSS shell (`frontend/` with only 13 lines of `boot-*.js` loaders).

---

## Building & Running

### Linux (Docker Builder — Recommended)
Runs the workspace tests (22 suites), `clippy -D warnings`, release build, no-`libopenpst` + zero-OpenSSL checks, `.deb` packaging (`dist/openoutlook-rust_<ver>_amd64.deb`), and installs `~/.local/bin/openoutlook-desktop` + Apps menu shortcut:

```bash
bash scripts/build-linux-docker.sh all
```

### Windows 11 Standalone Cross-Build from Linux (Docker + MinGW-w64)
Produces a self-contained Windows 11 x64 folder (`OpenOutlook.exe`, `WebView2Loader.dll`, and optional `openoutlook-oauth.json`) with zero MinGW runtime DLL dependencies:

```bash
bash scripts/build-windows-docker.sh [output_dir]
```

### Linux (Native)
Install Tauri v2 prerequisites (`libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `librsvg2-dev`, `build-essential`, `pkg-config`), then:

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p openoutlook-desktop
```

### Windows 11 (MSVC + WebView2)
```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/test-daily-driver.ps1
cargo run -p openoutlook-desktop
```

`test-daily-driver.ps1` runs Layer 1 (`daily_driver_e2e.rs`, 6 Rust scenarios on real PSTs with mock Graph/Gmail servers) and Layer 2 (`scripts/test-frontend-headless.ps1`, 46 headless Edge tests across 6 suites: `main`, `shortcuts`, `compose`, `compose-forward`, `reader`, `reminders`, with per-test page-reload isolation in `suite-main.js`, Compose Spelling `F7`/pre-send tests, backend→UI event tests, popout reader link-click tests, and a 30-render closure-leak guard). `cargo test --workspace` runs 117 tests total (including Layer 1.5 `sync_engine.rs` Graph/Gmail loopback sync & outbox integration tests). Run one headless suite with `-Only <name>` (and optionally `-TestFilter <substring>` to run a single isolated test); the `shortcuts` suite presses every key in the table above and checks the result.

---

## OAuth Configuration

No OAuth client IDs or secrets are committed to this repository. To sign in to Microsoft 365 / Outlook.com or Google Gmail accounts, configure your own OAuth app credentials either:
- Inside the app under **File → Account Information → Configure OAuth Credentials** (saved with `0600` permissions to `~/.config/OpenOutlook/openoutlook-rust-oauth.json` on Linux or `%APPDATA%\OpenOutlook\openoutlook-rust-oauth.json` on Windows), or
- By placing a local gitignored `openoutlook-oauth.json` in the repo root before building, or side-by-side next to the executable (`<exe_dir>/openoutlook-oauth.json`) for portable Windows/Linux installs.

## License

MIT
