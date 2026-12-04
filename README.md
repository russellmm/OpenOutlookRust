# OpenOutlookRust

**Classic Microsoft Outlook desktop email, calendar, reminders, and contacts client** built in **Rust + statically linked C11 `openpst` + Tauri v2** (`WebKitGTK` on Linux / `WebView2` on Windows).

- **Tiny native footprint:** ~6.8 MB Linux `.deb`, zero bundled Chromium, zero loose runtime `.so`/`.dll` engine libraries, and **zero OpenSSL runtime dependency** (pure-Rust `rustls` + `oo7` `native_crypto`).
- **Offline-first PST/OST engine:** Statically compiled C11 `openpst` (21 `.c` files) with atomic crash-journaled writes, SCANPST-equivalent integrity checking & repair (`opst_check` / `opst_verify` / `opst_fix`), and simultaneous multi-store mounting of cloud mirrors + local `.pst`/`.ost` archives.
- **Comprehensive documentation:** See [DESIGN_SPEC.md](DESIGN_SPEC.md) for the complete architecture & technical specification and [HANDOFF.md](HANDOFF.md) for build history and roadmap.

---

## Highlights (`v0.1.7 / Rev 16`)

### Mail & Multi-Store Management
- **Microsoft 365 / Outlook.com / Hotmail (Graph API)** and **Google Gmail (REST API)** offline mirrors (`<email>.pst` + SQLite WAL `.sync`), mounted simultaneously alongside read-only-by-default `.pst`/`.ost` archives (with opt-in editing for Unicode-512 `.pst` files).
- **Classic Microsoft Outlook 3-Pane UI:** Office Light & Dark themes, Ribbon (`File`, `Home`, `Send / Receive`, `Folder`, `View`, `Help`), Backstage `File` menu, 4-tab Account Settings, full `File → Options` dialog, Single-Line Grid & Compact 2-Line views, date grouping, column sorting, and popout message reader.
- **Cross-Store Move / Copy & Drag-and-Drop:** Outlook-style Move/Copy Items modal (`Ctrl+Shift+V` with live `New…` folder creation), right-drag **Move Here / Copy Here**, lossless PST↔PST & cross-cloud RFC 2822 MIME transfers, and child folder drag-to-reorder.
- **Fast Background Sync:** 4-second detached outbox push (`$batch` of 20 with Graph move ID rebinding), 32-second lightweight Inbox poll, post-send Sent/Inbox refresh, and configurable full sync interval.

### Security, Privacy & Junk Cleaner
- **Sandboxed HTML Reading Pane:** `<iframe sandbox="" referrerpolicy="no-referrer">` with strict CSP, per-message 128-bit random `oo-img` tokens, SSRF-hardened Rust image proxy, tracking-pixel & CSS-beacon stripping, and dark-mode email CSS neutralization (`color-scheme: light only`).
- **19-Rule Junk Cleaner & Inbox Cleaner (`oo-junk`):** Safe Senders/Recipients, Blocked Senders/Domains/TLDs, brand impersonation detection, From-line keywords, Outlook `.txt` import/export, read-only `.ost` junk-list import, and tick-box Inbox Spam Check.
- **OS Credential Vault:** OAuth 2.0 PKCE tokens stored strictly in Linux Secret Service (`oo7`) or Windows Credential Manager (`advapi32` with chunking).

### WYSIWYG Compose, Calendar, Reminders & People
- **4-Tab Classic Compose Window:** Single-spaced HTML/Plain Text editor, inline clipboard image paste & resize (`25%–100%`), file attachments (Graph `createUploadSession` > 3 MiB, Gmail 25 MB MIME, Forward attachment preservation), recipient autocomplete, **Select Names: Contacts**, and **Check Names (`Ctrl+K`)**.
- **Classic Outlook Calendar & Popout Reminders:** Contextual Calendar ribbon, dual mini-month calendars, My Calendars sidebar, Month / Week / Work Week / Day / Next 7 Days views with work-hours shading & live current-time line, Graph Appointment/Meeting CRUD, background `reminderView` poller, persistent `openoutlook-rust-reminders-state.json`, and always-on-top **Reminders** popout window (Dismiss / Snooze / Dismiss All / Open Item).
- **Classic Outlook People (Contacts):** Contextual People ribbon, My Contacts folder tree, vertical A–Z jump bar, People Card vs sortable List table view, lazy-loaded Graph contact photos with initials fallback, quick **Send Email** & **Meeting** actions, and live Graph Contact CRUD.

---

## Workspace Layout

- `native/openpst/` — Vendored plain-C11 PST/OST reader/writer/fixer (21 `.c` files, zero third-party deps).
- `crates/openpst-sys/` — Static C11 `cc::Build` compilation & raw FFI bindings.
- `crates/openpst/` — Safe Rust wrapper (`Pst`, `Message`, `.lck` lock, `check`/`verify`/`fix`).
- `crates/oo-domain/` — Domain models, `AppSettings`, `OutlookOptions`, `TrustCenterSettings`, recipient/folder-order/reminders stores.
- `crates/oo-auth/` — OAuth 2.0 PKCE + loopback redirect + OS Credential Store (`oo7` / Win32 CredMan).
- `crates/oo-graph/` — Microsoft Graph Mail, Calendar, Reminders & Contacts client.
- `crates/oo-gmail/` — Gmail REST API client & RFC 2822 MIME builder.
- `crates/oo-mirror/` — Offline PST + SQLite WAL mirror engine.
- `crates/oo-html/` — HTML5 sanitizer, Trust Center validator, dark-mode CSS filter & CSP generator.
- `crates/oo-junk/` — 19-rule Hotmail Junk Cleaner & Inbox Cleaner engine.
- `apps/desktop/` — Tauri v2 desktop host (`src-tauri/`) & zero-bundler vanilla frontend (`frontend/`).

---

## Building & Running

### Linux (Docker Builder — Recommended)
Runs all 49 workspace unit tests, `clippy -D warnings`, release build, static `openpst` + zero-OpenSSL checks, `.deb` packaging (`dist/openoutlook-rust_<ver>_amd64.deb`), and installs `~/.local/bin/openoutlook-desktop` + Apps menu shortcut:

```bash
bash scripts/build-linux-docker.sh all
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
cargo run -p openoutlook-desktop
```

---

## OAuth Configuration

No OAuth client IDs or secrets are committed to this repository. To sign in to Microsoft 365 / Outlook.com or Google Gmail accounts, configure your own OAuth app credentials either:
- Inside the app under **File → Account Information → Configure OAuth Credentials** (saved with `0600` permissions to `~/.config/OpenOutlook/openoutlook-rust-oauth.json` on Linux or `%APPDATA%\OpenOutlook\openoutlook-rust-oauth.json` on Windows), or
- By placing a local gitignored `openoutlook-oauth.json` in the repo root before building.

## License

MIT
