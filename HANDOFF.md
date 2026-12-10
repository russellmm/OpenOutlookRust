# OpenOutlookRust — Project Status & Reboot Handoff

**Last Updated:** 2026-12-09  
**Current Version:** `v0.1.35 (Rev 60)`  
**Repository:** `https://github.com/russellmm/OpenOutlookRust` (Public)  
**Design Specification:** [DESIGN_SPEC.md](DESIGN_SPEC.md)  
**JS-to-Rust Migration Log:** [rustmigration.md](rustmigration.md)  
**Built Linux Package:** `dist/openoutlook-rust_0.1.18_amd64.deb` (7.4 MB, gitignored)  
**Windows 11 Standalone Build:** `scripts/build-windows-docker.sh` → `dist/windows-x64/` (`OpenOutlook.exe` + `WebView2Loader.dll` + `openoutlook-oauth.json`)

---

## 1. Executive Summary

`OpenOutlookRust` is a daily-driver desktop email client built with **Rust + the pure-Rust PST engine `openpst-rs` + Tauri v2 (WebKitGTK on Linux / WebView2 on Windows)** delivering Classic Microsoft Outlook GUI fidelity and feature parity with the original Avalonia `OpenOutlook`.

- **PST engine in pure Rust (since `v0.1.9`):** `crates/openpst-rs` ([README](crates/openpst-rs/README.md)), a byte-for-byte port of the original OpenOutlook C11 engine. The app links no C code. Since v0.1.16 the C engine and its FFI crates are no longer in this repo (it lives in the OpenOutlook project); the last commit with them is `2c9cea6` (v0.1.15). Test bench: `crates/pstlab` ([README](crates/pstlab/README.md)).
- **Cloud mirrors are replicas** of the online mailbox within the "Mail to keep offline" window (default 12 months, or All): Graph delta per folder for Microsoft, history + one copy per label for Gmail.
- **Zero OpenSSL runtime dependency:** Pure-Rust TLS (`rustls` + `oo7` `native_crypto`).
- **11 workspace crates, clippy 0 warnings (`-D warnings`), `cargo test --workspace` passing** (including 14 new unit tests across `oo-domain` and `oo-html`, plus ignored tests that need real PST copies).
- **Strict isolation from original Avalonia `OpenOutlook`:** All Rust config files live under `~/.config/OpenOutlook/openoutlook-rust-*.json` (including `openoutlook-rust-ui-state.json`, which replaced all browser `localStorage` state) so original `settings.json`, `options.json`, `reminders-state.json`, `recent-recipients.json`, `folder-order.json`, and `junk-*.json` are never overwritten (read-only import buttons are provided).

---

## 2. How to Resume After Reboot

### Launch the Installed App Immediately
Launch **OpenOutlook Rust** from your **Apps menu**, or run directly from the installed path:
```bash
~/.local/bin/openoutlook-desktop
```
> **Permanent Install & Upgrade Convention:** `scripts/install-linux-user.sh` installs the binary to `~/.local/bin/openoutlook-desktop`, icons to `~/.local/share/icons/hicolor/*/apps/openoutlook-desktop.png`, and the Apps menu shortcut to `~/.local/share/applications/openoutlook-rust.desktop`. `scripts/build-linux-docker.sh all` automatically upgrades this installation in-place on every build!

### Rebuild, Test, Lint, Package & Auto-Install (Docker — Never Touch Host `apt`)
```bash
bash scripts/build-wasm-ui.sh
bash scripts/build-linux-docker.sh all
```
The Docker build runs:
1. `cargo test --workspace` (28 suites)
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo build --release -p openoutlook-desktop`
4. No-`libopenpst` link check + zero-OpenSSL check
5. `.deb` packaging to `dist/openoutlook-rust_<version>_amd64.deb`
6. Automatic in-place upgrade via `scripts/install-linux-user.sh` → `~/.local/bin/openoutlook-desktop` + Apps menu shortcut

> **How builds are actually done on this PC (the Docker builder image is not present here):** Windows: `cargo build --release -p openoutlook-desktop`, copy the exe to `C:\StandAlone\OpenOutlookRust\OpenOutlook.exe` (close the app first). Linux: rsync the repo into `~/oo-linux-build` in WSL `Ubuntu`, `chmod -R u+rwX,go+rX apps crates native scripts` (drvfs files can show mode 000), `cargo build --release`, `scripts/build-linux-deb.sh`, copy the `.deb` to `dist/`.
>
> **PST engine checks** (run after any engine change; details in [crates/openpst-rs/README.md](crates/openpst-rs/README.md#testing)): `cargo test -p openpst-rs`, `cargo test -p pstlab --features gui --bin pstlab -- --include-ignored`, `OO_TEST_PST=<copy> cargo test -p openoutlook-desktop real_pst -- --ignored`, ScanPST on a file written by the change (`crates/pstlab/scripts/run_scanpst.ps1`).

> **Revision Tracking:** Bump `BUILD_REVISION` in `apps/desktop/src-tauri/build.rs` (currently `56`) on every shipped build so **Help → About OpenOutlook** and **File → Office Account** always confirm which build is running.

---

## 3. Architecture & Workspace Inventory

| Crate / Path | Role | Key Files |
|---|---|---|
| `crates/openpst-rs/` | **The app's PST engine**, pure Rust (`forbid(unsafe_code)`): reader, journaled in-place writer, folder/message ops, cross-PST copy, search, RTF→HTML, `check`/`verify`/`fix` (R1–R14). [README](crates/openpst-rs/README.md) | `ndb.rs`, `ltp.rs`, `msg.rs`, `wr.rs`, `edit.rs`, `ops.rs`, `folders.rs`, `xcopy.rs`, `check.rs`, `fix.rs`, `api.rs` |
| `crates/openpst-text/` | Unicode search folding (`unicode-normalization` + `caseless`) and HTML5 named entities (`markup5ever`), used by the engine and by message-list sorting | `src/lib.rs` |
| `crates/pstlab/` | Engine test bench: `pstop`, PST Lab GUI + headless GUI tests, >8 GB / boundary / SCANPST scripts. [README](crates/pstlab/README.md) | `src/lib.rs`, `src/bin/*.rs`, `scripts/*` |
| `crates/oo-domain/` | Shared domain models, `AppSettings`, `TrustCenterSettings`, `OutlookOptions`, `UiState`, shared `display` formatters, `message_view`, `calendar_view`, `contacts_view`, `recipients`, atomic `0600` persistence | `src/models.rs`, `src/settings.rs`, `src/ui_state.rs`, `src/display.rs`, `src/message_view.rs`, `src/calendar_view.rs`, `src/contacts_view.rs`, `src/recipients.rs`, `src/paths.rs` |
| `crates/oo-auth/` | OAuth 2.0 PKCE + loopback callback (`localhost/callback` MS, `127.0.0.1/callback` Google) + OS Credential Store (`oo7` / Windows CredMan chunking) | `src/lib.rs` |
| `crates/oo-graph/` | Microsoft Graph client (`$batch` of 20, `Retry-After`, Mail, Calendar, Contacts, `list_folder_messages_before`, `PermanentDeleteGuard`) | `src/lib.rs` |
| `crates/oo-gmail/` | Gmail REST API client + RFC 2822 MIME builder (inline `cid:` & 25 MB cap) | `src/lib.rs` |
| `crates/oo-mirror/` | Local PST + SQLite WAL (`<address>.pst` + `<address>.sync`) offline mirror, 12-month window, tombstones, optimistic mutations & outbox | `src/lib.rs` |
| `crates/oo-html/` | HTML email sanitizer, CSP lock-down, `cid:` → `oo-img` rewrite, CSS beacon & 1×1 pixel filter, dark-mode stripper + `color-scheme: light only`, outgoing compose `data:`→`cid:` & HTML↔plain-text (`compose.rs`) | `src/lib.rs`, `src/image.rs`, `src/compose.rs` |
| `crates/oo-junk/` | Exact 19 OpenOutlook Junk Cleaner / Inbox Cleaner rules, Safe/Blocked lists + tab mutators, From-line keywords, Outlook `.txt` import/export, read-only `.ost` junk list importer, cleaner log | `src/config.rs`, `src/rules.rs`, `src/lists.rs`, `src/lib.rs` |
| `apps/desktop/src-tauri/` | Modular Tauri v2 backend (`main.rs` + `commands/{accounts,calendar,compose,junk,mail,people,scheduler,settings,ui}.rs`, `sync_engine.rs`, `tray.rs`, `gpu_select.rs`, `remote_img.rs`, `sample_pst.rs`, `secret_probe.rs`), custom `oo-img` URI scheme, single-instance lock, system tray + Unity D-Bus dock badge, Linux multi-GPU binding, multi-window capabilities | `src/main.rs`, `src/commands/*.rs`, `src/tray.rs`, `src/gpu_select.rs`, `build.rs`, `capabilities/*.json` |
| `apps/desktop/ui-wasm/` | Shared Leptos 0.7 (CSR) Rust-WASM UI crate (`oo_ui_wasm_bg.wasm`) powering **100% of all 4 windows**: Core 3-Pane Mail Shell (`mail_shell/*.rs`), Dialogs & Backstage (`main_dialogs/*.rs`), Compose, Calendar, People + Photo Upload, Popout Reader, and Reminders (`scripts/build-wasm-ui.{ps1,sh}`) | `src/{lib,tauri,reminders,reader,people,calendar,compose,compose_dom}.rs`, `src/mail_shell/*.rs`, `src/main_dialogs/*.rs` |
| `apps/desktop/frontend/` | Thin static HTML/CSS Classic Outlook shell + compiled `wasm/` bundle (zero `localStorage`, **99.9% JS removed** — only 13 lines / 491 bytes of `wasm/boot-*.js` loaders remain) | `index.html`, `styles.css`, `compose.html`, `reader.html`, `reminders.html`, `wasm/boot-*.js`, `wasm/oo_ui_wasm*` |

---

## 4. Complete History of What Has Been Built & Verified (`Rev 1` → `Rev 56`)

### Foundation & Spike (`v0.1.0 – v0.1.1`, `Rev 1 – 3`)
- Statically linked C `openpst` (replaced by `openpst-rs` in `v0.1.9`) + pure-Rust TLS + Tauri v2 multi-window desktop shell. The spike's platform findings now live in DESIGN_SPEC §10; `SPIKE_STATUS.md` was removed in `v0.1.16`.
- Embedded `openoutlook-oauth.json` (gitignored, compiled into `OUT_DIR/embedded_oauth.json` with local override support).
- Simultaneous mounting of all connected Microsoft (Hotmail/Outlook.com) and Google (Gmail) offline mirrors plus user `.pst`/`.ost` files via `StoreRegistry`, with drag-to-reorder stores.
- Classic Microsoft Outlook 3-pane workspace, Office Light & Dark themes, Ribbon (`File`, `Home`, `Send / Receive`, `Folder`, `View`, `Help`), Single-Line Grid & Compact 2-Line views, date grouping, column sorting, resizable and drag-to-reorder columns, Field Chooser, zoom slider, sandboxed `<iframe>` reading pane, and WYSIWYG compose window with inline image resize.

### Phase A — Daily-Driver Mail, Sync, Popout Reader, Attachments, EML & Properties (`v0.1.2`, `Rev 4 – 5`)
- **Detached 4-second silent outbox push** (`sync_engine::push_pending_ops_detached`) for Microsoft Graph and Gmail — local deletes/moves/read/flag push silently without unmounting mirrors, triggering full syncs, or flickering the UI.
- **Periodic background sync** (now configurable 1–60 min via **Options → Advanced**; default 3 min).
- **"Load 100 more older items from server"** footer bar on Hotmail & Gmail folders (`load_more_folder_messages`).
- **Standalone Popout Message Reader** (`reader.html` / `reader.js` / `open_message_window`) on double-click with Reply, Reply All, Forward, Delete, Export EML, and Plain Text toggle.
- **Attachments & EML:** Clickable attachment chips (**Save As…** and **Open** blocking 29 risky executable extensions), Home ribbon **Save Attachment** & **Export EML** (RFC 2822 `.eml`).
- **Properties & Integrity:** **Message Properties** modal (full metadata + raw Internet Headers + Copy), **Folder Properties** modal, and **PST Integrity Report** modal (`opst_check` + `opst_verify` real counts & full text log).
- **Triage Ergonomics:** Right-click context menus on messages, folders, and store roots; **Empty Deleted Items** with confirmation; **Select-Next-Row** after delete/move/archive; the full classic Outlook keyboard map (see the `v0.1.28` entry below and the README table).

### Phase B — Exact 19 OpenOutlook Junk Cleaner & Inbox Cleaner Suite (`v0.1.3`, `Rev 6 – 7`)
- Ported all **19 exact rules** for Hotmail/Outlook junk and inbox inspection:
  - Core 6: `NotToMe`, `MissingTo`, `WithBcc`, `OnBehalfOf`, `HighImportance`, `Flagged`.
  - Header/Subject 13: `Unauthenticated`, `FakeSenderAddress`, `Impersonation` (32 `DEFAULT_BRANDS`), `HiddenText`, `Invitations`, `Crowd`, `ForeignScript`, `UsernameInSubject`, `EmojiSubject`, `Bulk`, `FreeMail`, `RandomCode`, `RandomMailer`.
- Immediate-match semantics on any enabled rule or From-line keyword; separate **Junk Cleaner** vs **Inbox Cleaner** rule sets; Safe Senders/Recipients/Contacts always bypass first; Blocked Senders/Domains/TLDs match immediately.
- Wired full MAPI/MIME message facts (`own_address`, `cc`, `bcc` `0x0E02`, `representing` `0x0042/0x0065`, `importance` `0x0017`, `is_flagged` `0x1090`, `transport_headers`).
- **5-Tab Junk E-mail Options** modal (`Options`, `Safe Senders`, `Safe Recipients`, `Blocked Senders`, `International` with Outlook `.txt` Import/Export).
- **Clean Junk Now** tick-box preview modal, **Automatic Inbox Spam Check** with hover reason tooltips & `openoutlook-rust-inbox-spam-check.json` exceptions, 5-min background Safe/Blocked enforcement + optional scheduled auto-clean, `openoutlook-rust-junk-cleaner.log`, and 1-click read-only **Import Original OpenOutlook Rules & Keywords** (`import_original_openoutlook_junk`).
- Made **all `.modal-card` popup windows draggable** by their `.modal-header` (`initDraggableModals`).

### Light-Mode / System-Dark-Mode Email Color Fix (`v0.1.3`, `Rev 8`)
- Fixed white-on-white / washed-out gray text on Slickdeals and marketing emails when Ubuntu OS is in Dark Mode while OpenOutlookRust is in Light Mode:
  - `crates/oo-html/src/lib.rs` strips `@media (prefers-color-scheme: dark)` blocks (`is_dark_color_scheme_media`) and injects `<meta name="color-scheme" content="light only">` + `:root, html, body { color-scheme: light only; background:#fff; color:#000; }`.
  - Covered by unit test `strips_dark_color_scheme_media_queries_to_prevent_white_on_white`.

### Classic Microsoft 365 Outlook `File` Backstage (`v0.1.3`, `Rev 9`)
- Redesigned `#backstage` to match Classic Microsoft Outlook & original OpenOutlook:
  - Left rail with top group (`Info`, `Open & Export`, `Save As`, `Save as Adobe PDF` [disabled], `Save Attachments`, `Print`) and bottom-docked group (`Office Account`, `Junk & Security`, `Options`, `Exit`).
  - `Account Information` page with account dropdown, profile avatar box, and iconic square white action tiles (`Account Settings ▾`, `Junk & Rules`, `Tools`, `Check & Verify`).

### 4-Tab Account Settings & Data Files + Opt-In Editable PSTs (`v0.1.4`, `Rev 10`)
- Draggable **Account Settings** modal (`Email | Data Files | Junk Cleaner | Inbox Cleaner`) matching original OpenOutlook.
- **Email tab:** `New…`, `Repair…`, `Set as Default`, `Remove`, `↑`/`↓` reorder.
- **Data Files tab:** Lists all account mirrors and mounted `.pst`/`.ost` files with live sizes & status (`up to date` / `read-only` / `editable`); toolbar buttons `New…` (creates SCANPST-clean Unicode-512 empty PST), `Add…`, `Add by path…`, `Settings…`, `Remove`, `Open File Location…`.
- **Data File Settings & Check/Repair sub-modal:** Newly added `.pst`/`.ost` files open **Read-Only by default**; Unicode-512 `.pst` files support explicit opt-in **Allow Editing** (with optional `.bak` backup before enabling writes) and live **Scan Integrity / Repair Issues (`opst_fix` R1–R13)**; `.ost` files remain strictly read-only.

### Classic Microsoft Outlook `File → Options` (`v0.1.4`, `Rev 11`)
- Draggable **Outlook Options** dialog with the exact Classic Outlook left category rail (`General`, `Mail`, `Calendar`, `Groups`, `People`, `Tasks`, `Search`, `Language`, `Accessibility`, `Advanced` | `Customize Ribbon`, `Quick Access Toolbar` | `Add-ins`, `Trust Center`) and **OK / Cancel / Esc** semantics.
- **General:** Office Theme (Light/Dark), Interface Text Size (`Small`/`Normal`/`Large`), confirm permanent delete, PST `.bak` backup toggle, quick links to Data Files / Check Archive, and 1-click read-only **Import Original OpenOutlook Options** (`~/.config/OpenOutlook/options.json`).
- **Mail:** Full 9-section classic page (*Compose messages*, *Outlook panes*, *Message arrival*, *Conversation Clean Up*, *Replies and forwards*, *Save messages*, *Send messages*, *Tracking*, *Message format*, *Other*) + draggable sub-dialogs:
  - **Reading Pane…** (also reachable via **View → Reading Pane ▾ → Options…**) — wired live to mark-as-read delay timer, mark-read-on-selection-change, and single-key spacebar reading.
  - **Editor Options…** (Proofing / Accessibility / Advanced).
  - **Signatures…** — wired live to `compose.js` (alongside `always_use_default_account`, `ctrl_enter_sends`, and reply/forward original-text policy).
- **Calendar, Search, Advanced:** Live default search scope (`#search-scope`), live automatic Send/Receive interval (`1–60` min driving `spawn_background_sync_scheduler`), Calendar work hours & Reminders config, and Diagnostics & Activity Log jump.
- **Trust Center:** Classic nested 2-column card with **Automatic Download** (*Pictures* blocking toggle, live *Permit downloads from Safe Senders and Safe Recipients*, encrypted/signed toggle, `64/128/256 MP` memory dropdown) and **Privacy Options** (tracking-pixel / CSS-beacon toggles + live Trusted Senders & Trusted Domains list with **Remove**).

### Phase C — Outlook Compose & Recipient Intelligence (`v0.1.5`, `Rev 12`)
- **Recipient Intelligence & Autocomplete (`crates/oo-domain/src/recipients.rs`):**
  - Atomic `0600` `openoutlook-rust-recent-recipients.json` (max 500 per account), lazily seeded from `Sent Items` across mounted accounts/PSTs and updated on every send.
  - Classic Outlook autocomplete popup on `To`, `Cc`, and `Bcc` with colored initials avatars, word-start & multi-word matching (`"bryan petri"` → `"Petri, Bryan"`), `↑`/`↓`/`Enter`/`Tab`/`Esc` navigation, `Contact`/`Recent` badges, hover `×` to remove stale entries, and respect for `options.use_auto_complete_list`.
- **Select Names: Contacts Modal:**
  - Clickable `To…`, `Cc…`, `Bcc…` buttons and ribbon **Address Book** open a draggable Outlook-style **Select Names: Contacts** dialog (`All columns` / `Name only` search, Address Book selector for Contacts / Recent / All, multi-select 3-column grid, `To ->` / `Cc ->` / `Bcc ->` buttons).
- **Check Names (`Ctrl+K` + ribbon + pre-Send):**
  - Resolves display names to addresses across `To`/`Cc`/`Bcc` (exact name match first, then unique prefix/word match) and opens a draggable **Check Names** resolution dialog with 1-click candidate selection for ambiguous entries.
- **File Attachments, Graph Upload Sessions > 3 MB & Forward Preservation:**
  - Native multi-file **Attach File** picker (`dialog:allow-open` in `capabilities/compose.json`) + drag-and-drop overlay (both native Tauri `tauri://drag-drop` disk paths and DOM file drops) + attachment chip strip with remove buttons & optional missing-attachment reminder.
  - **Forward** & **Edit Draft** automatically preserve non-inline file attachments directly from the PST without base64 IPC overhead; **Reply All** merges original `To` + `Cc` excluding own address.
  - **Microsoft Graph** server-side drafts (`create_draft` / `update_draft` / `send_draft`) + automatic `createUploadSession` 3.2 MiB chunked `PUT` (`Content-Range`, no Bearer on pre-auth `uploadUrl`) for attachments > 3 MiB (verified by unit test `large_attachment_uses_draft_upload_session_and_send`).
  - **Gmail** server-side drafts (`save_draft` / `send_draft`) + RFC 2822 MIME with `Bcc` and attachments up to 25 MB.
- **Full 4-Tab Classic Outlook Compose Ribbon & Immediate Sent Items Refresh:**
  - Tabs: **Message**, **Insert** (Table modal, Pictures, Link, Horizontal Line, Date & Time, Signature), **Format Text** (HTML / Plain Text mode toggle, Font family & pt size, Grow/Shrink, Sub/Superscript, Highlight & Font color, Indents, Alignment, Quick Styles `Normal/H1/H2/H3/Quote/Code`, HTML Source), and **Options** (**Bcc** row toggle, **High/Low Importance** toggles).
  - Sending via Graph or Gmail automatically records recent recipients, deletes replaced local draft, and triggers a fast targeted `refresh_sent_items_remote` so **Sent Items** refreshes immediately.

### Phase D Remainder — Cross-Store Move/Copy & Folder Reorder (`v0.1.6`, `Rev 13`)
- **Outlook-Style Move / Copy Items Modal (`#move-copy-modal`):**
  - Reachable via Home ribbon **Move ▾ → Other Folder… (`Ctrl+Shift+V`)** / **Copy to Folder…** and message right-click **Move to Folder…** / **Copy to Folder…**.
  - Lists all mounted writable accounts & PSTs in exact folder-pane order with live filter search, double-click confirm, and **New…** folder creation (creating folders live on Microsoft Graph, Gmail labels, or editable PSTs and selecting them immediately).
- **Full Cross-Store Transfer Engine (`transfer_messages` / `MailTransfer`):**
  - **Same-store Move / Copy:** Native mirror move (outbox-queued), Graph `POST /me/messages/{id}/copy`, Gmail label add, and writable PST copy/move.
  - **Any Source → Local Writable PST:** Uses `openpst::Pst::copy_messages_to` for full MAPI & attachment fidelity.
  - **Any Source → Microsoft Graph / Gmail:** Downloads exact original MIME (`graph.download_mime` / `gmail.get_message_raw`) or builds RFC 2822 MIME from PST, imports via `POST /me/mailFolders/{id}/messages` (`text/plain` base64 MIME + `isRead`) or Gmail `POST /users/me/messages/import?internalDateSource=dateHeader&neverMarkSpam=true`, and immediately updates destination local mirror + `sync_db`.
  - **Strict Move Safety Invariant:** Commits destination copy FIRST; removes originals from source ONLY for messages whose destination commit succeeded (cloud moves send originals to Deleted Items / Trash, never permanent delete).
- **Right-Drag Move Here / Copy Here & Child Folder Drag-to-Reorder:**
  - Right-dragging selected message(s) onto any folder in the tree opens an Outlook-style **Move Here / Copy Here / Cancel** popup at the cursor; `Ctrl+Left-Drag` copies directly.
  - Dragging any sibling folder within the same mailbox/parent reorders it with crisp drop indicator lines and persists atomically (`0600`) to `openoutlook-rust-folder-order.json` (`FolderOrderStore` in `crates/oo-domain/src/folder_order.rs`).
- **Live Testing Polish (`Rev 14`):**
  - Single-spaced Compose editor & outgoing HTML (`defaultParagraphSeparator = div`, zero default `<p>`/`<div>` margin) plus cleaner `From` dropdown labels.
  - Clicking a mailbox/PST root name selects the top-level store root (so **Folder → New Folder** creates a top-level folder inside it), while clicking the chevron `›`/`⌄` (or double-clicking) expands/collapses independently.
  - Lightweight 32-second `refresh_inbox_remote` background Inbox polling + automatic targeted Inbox refresh on matching local recipient accounts (+4s/+12s) right after Send; default `new_mail_check_minutes` set to 1 min.
- **Microsoft Graph Move Duplicate Fix (`Rev 15`):**
  - Exchange Online assigns a brand-new opaque `id` whenever a message is moved via `/move` (including moves to `Deleted Items` or another Hotmail folder). Fixed at two layers: `push_pending_ops` now captures the returned new `id` and rebinds `sync_db` immediately (`update_message_remote_id`), AND `AccountMirror::apply_remote_messages` deduplicates by `internet_message_id` when a server move changed `remote_id` (verified by unit test `graph_move_reassigned_remote_id_does_not_duplicate_message`).

### Phase E — Full Calendar, Reminders & People (`v0.1.7`, `Rev 16`)
- **Classic Microsoft Outlook Calendar Workspace (`calendar.js` + contextual Calendar ribbon `#rib-cal-home`):**
  - Contextual Classic Outlook Calendar ribbon (**New**: New Appointment, New Meeting | **Go To**: Today, Next 7 Days | **Arrange**: Day, Work Week, Week, Month | **Update**: Refresh, Reminders with live count).
  - Left 248px sidebar with **two stacked mini-month calendars** (`‹`/`›` month arrows, bold days with events, blue Today outline & active date/week highlight) + **My Calendars** (Microsoft account selector + color-coded calendar list from `GET /me/calendars`).
  - Interactive **Month** grid (Today blue top accent & circular badge, left-striped event pills, `+N more` jump to Day) and **Day / Work Week / Week / Next 7 Days** timed grids (sticky day headers, All-Day strip, 24-hour grid with `calendar_work_start`/`calendar_work_end` work-hours shading, live red current-time bar, side-by-side overlap column layout, click to edit, double-click slot to create).
  - Draggable **Appointment / Meeting Editor** modal (`#cal-editor-modal`) synced live via Microsoft Graph (`create_calendar_event`, `update_calendar_event`, `delete_calendar_event`) with UTC normalization (`Prefer: outlook.timezone="UTC"`), All Day toggle, Attendees, Location, Reminder selector, Show As (`Busy`/`Free`/`Tentative`/`Working Elsewhere`/`Out of Office`), and Notes.
- **Microsoft Graph Reminders & Standalone Popout Reminders Window (`reminders.html`, `reminders.js`, `crates/oo-domain/src/reminders.rs`):**
  - Periodic background `reminderView` poller in `spawn_background_sync_scheduler` respecting `options.show_reminders`, `options.reminder_check_minutes`, and `options.reminder_look_back_days` (default 30-day look-back).
  - Atomic `0600` `openoutlook-rust-reminders-state.json` persistence (`RemindersStateStore`) tracking dismissed keys & snooze deadlines with 120-day pruning (verified by unit tests `reminders_state_store_dismiss_snooze_and_roundtrip` and `reminders_view_dismiss_and_snooze_work`).
  - Always-on-top singleton **Reminders** popout window (`540×430`) with bell header, Subject / Due-in list (live 1-min countdown/overdue refresh), **Dismiss All**, **Open Item** (focuses main window & jumps Calendar to that date), **Dismiss**, and **Snooze** (`5 minutes` … `1 week`), plus clickable `🔔 N Reminders` badge in the bottom status bar.
- **Classic Microsoft Outlook People (Contacts) Workspace (`people.js` + contextual People ribbon `#rib-ppl-home`):**
  - Contextual People ribbon (**New**: New Contact | **Current View**: People Card vs sortable List table | **Communicate**: E-mail, Meeting | **Actions**: Edit, Delete, Refresh).
  - Authentic 4-column Classic Outlook layout: **My Contacts** folder pane (`list_contact_folders`) + vertical **A–Z (`123`, `a`–`z`) quick-jump bar** + contact list (`Search People`, item count, lazily loaded Microsoft Graph contact photos via `get_contact_photo` validated through `oo_html::validate_image` with colored initials fallback, or full-width sortable table in List mode) + right **Contact Details Card** (`82px` avatar, bold Display Name, **Send Email** → prefills Compose `?to=`, **Schedule Meeting** → opens Calendar Meeting modal prefilled with attendee, **Edit**, **Delete**, and clickable contact details).
  - Draggable **Contact Editor** modal (`#contact-editor-modal`) synced live via Microsoft Graph (`save_contact`, `delete_contact`) and automatically keeping Compose recipient autocomplete up to date.

### UI Polish, Tray New-Mail Indicator, Unity Dock Badge, Windows 11 Cross-Build & Multi-GPU Binding (`v0.1.7`, `Rev 17 – 27`)
- **UI & Icon Polish (`Rev 17 – 21`):** Updated desktop icons (`32×32`, `128×128`, `128×128@2x`, `icon.ico`, `icon.png`, `app-icon.png`), GNOME hicolor icon cache refresh (`install-linux-user.sh`), reading-pane zoom step/reset controls (`50%–200%`), and search **In Folder** column & reader header.
- **System Tray New-Mail Indicator (`Rev 22` — `apps/desktop/src-tauri/src/tray.rs`):**
  - Enabled Tauri v2 `tray-icon` (`libayatana-appindicator3` on Linux; `Recommends: libayatana-appindicator3-1 | libappindicator3-1` in `.deb`).
  - Tracks brand-new unread Inbox NIDs (`PullStats.imported_unread_nids` across incremental full syncs, 32-second Inbox refresh, manual Send/Receive, and post-send refreshes, skipping brand-new account backfill).
  - Composites a high-contrast anti-aliased red notification badge with white outline onto the tray icon, updates tooltip + tray menu (`Open Inbox`, `Send / Receive All`, `Clear New Mail Indicator`, `Quit OpenOutlook`), auto-clears on local/remote read, delete, move, or junk, and respects **File → Options → Mail → Message arrival → Show an envelope icon in the taskbar** live.
- **Linux Unity D-Bus Dock Unread Badge & Cross-Platform Taskbar Badges (`Rev 23` — `tray.rs`):**
  - Persistent pure-Rust `zbus` session D-Bus publisher emitting `com.canonical.Unity.LauncherEntry.Update` for `application://openoutlook-rust.desktop` (`count: i64`, `count-visible: bool`), keeping the connection open for the app lifetime so Ubuntu Dock retains the green unread count badge until unread Inbox count reaches 0 or the app exits.
  - Native macOS `set_badge_count` and Windows `set_overlay_icon` support; updates live on startup mount, sync, read/unread toggle (`Ctrl+Q`/`Ctrl+U`), delete, move, junk, and options save.
- **Windows 11 Standalone Cross-Build (`scripts/build-windows-docker.sh`):**
  - Reusable Ubuntu 26.04 + MinGW-w64 Docker cross-compiler targeting `x86_64-pc-windows-gnu` with static MinGW linking (zero `libgcc`/`libwinpthread` DLLs), `__USE_MINGW_ANSI_STDIO=1` in `openpst-sys/build.rs`, automatic `WebView2Loader.dll` bundling, and side-by-side `<exe_dir>/openoutlook-oauth.json` lookup in `StoredOAuthConfig::load_with_embedded`.
- **In-App Linux Multi-GPU Selector & Multi-GPU NVIDIA Protection (`Rev 24 – 27` — `apps/desktop/src-tauri/src/gpu_select.rs`):**
  - Added **File → Options → Advanced → Display & GPU Rendering** with dynamic GPU dropdown (`Automatic — Default display GPU`, per-GPU slot-independent `pci:vvvv:dddd` / `uuid:GPU-...`, or `System default`), **Disable WebKit DMABUF renderer on multi-GPU NVIDIA / Wayland** toggle, and live active-session GPU status — persisted to `openoutlook-rust-settings.json` (`webkit_gpu_preference`, `webkit_disable_dmabuf_on_nvidia_wayland`) with automatic fallback to the display-connected GPU if a saved GPU is moved or removed.
  - On multi-GPU NVIDIA workstations (e.g., headless RTX PRO 6000 LLM cards alongside a desktop RTX 5060 Ti), sets `WEBKIT_WEB_RENDER_DEVICE_FILE`, `WEBKIT_DISABLE_DMABUF_RENDERER=1`, and `GDK_BACKEND=x11` (clearing `EGL_PLATFORM=wayland`) before GTK/WebKit starts — avoiding both Ubuntu AppArmor nested-`bwrap` breakage and WebKitGTK 2.48+ Wayland non-DMABUF blank viewports while keeping headless compute/LLM GPUs verified at `0 MiB` in `nvidia-smi`.

### C → Rust: Generated Text Tables (`Rev 30`)
- **New crate `crates/openpst-text`:** the C engine's two generated lookup tables (`op_foldtab.inc`, 185 KB Unicode search folding; `op_htmlent.inc`, 62 KB HTML5 entities) and their Python generators are gone. `op_search.c` now calls `op_rs_fold_cp` (NFKD → drop combining marks → full case fold, Hangul syllables untouched) and `op_rtf.c` calls `op_rs_htmlent` (WHATWG list from `markup5ever`, already a dependency of `oo-html`).
- **Verified identical:** all 7,828 old folding entries and all 2,125 entities matched the Rust output exactly before the tables were deleted; the only differences are 137 code points added after Unicode 16, which now fold too.
- **Linking:** `openpst-sys` depends on `openpst-text` (`use openpst_text as _;`), so the symbols resolve with MSVC and GNU ld (checked: Windows debug + release thin-LTO app build, WSL debug + release). The standalone CMake build of `native/openpst` builds the crate with `cargo rustc --crate-type staticlib` and links it (C tests pass, incl. `OPST_SANITIZE=ON`).
- **Note:** the original OpenOutlook (.NET) has its own copy of the C engine and is unaffected; if it ever takes this version, it needs the `openpst-text` staticlib too.
- **Not done:** Docker `.deb` / Windows cross-build packaging not re-run (builder image not present in WSL Docker on this PC).

### Message List & Folder Ordering Moved from JS to Rust (`v0.1.8`, `Rev 31`)
- **New module `crates/oo-domain/src/message_view.rs`:** filter (All / Unread / Flagged), sort (date, From, Subject, In Folder, size, unread, flagged; ties by date), Outlook date groups (Today … Older, weeks start Sunday, local time zone via `chrono`), list date text (`M/D/YYYY h:mm AM`) and search "In Folder" text. Text sorts ignore case and accents (`openpst-text` folding). 8 unit tests.
- **Tauri command `arrange_message_list`:** `renderMessageList()` in `main.js` is now async: it sends slim row keys, gets back display order + groups + date/location text, and ignores results superseded by a newer render (`arrangeSeq`). `getFilteredAndSortedMessages()` returns the cached `arrangedRows`. Removed JS: `filetimeToDate`, `formatOutlookDate`, `dateGroupBucket`, `msgTimestamp`, `formatSearchLocation`, sort/filter body.
- **Folder pane order:** `list_mounted_stores`, `mount_all_stores` and `reorder_stores` return folders already sorted (`folder_sibling_cmp`: saved drag order, well-known folders at top level, name). JS `flattenFolders` only walks the tree; folder drag-reorder refreshes the stores. Removed JS `WELL_KNOWN_FOLDER_ORDER`, `folderSortRank`, `folderOrders`.
- **Checked:** workspace tests + clippy (Windows), WSL tests + release + `.deb`; live app on Windows shows date groups, local times, From sort and folder order correctly.
- **Builds:** Windows MSVC exe in `C:\StandAlone\OpenOutlookRust\OpenOutlook.exe` (0.1.8); Linux `dist/openoutlook-rust_0.1.8_amd64.deb` built natively in WSL (Ubuntu 26.04). The Docker builder image is not present on this PC.

### DONE — C `openpst` engine → pure Rust crate `crates/openpst-rs` (in the app since `v0.1.9`, `Rev 32`, 2026-12-05; see "App swap" below)
**The request:** port the whole C engine to Rust. Before it goes into the app: build a differential test suite and a simple test GUI that exercise move / delete / create PST / copy / folder operations on **copies** of `PST_Test/*.pst` (never touch the originals; scratch copies go in `F:\PSTWork`). ScanPST flags errors in both test files: check that the C engine catches and fixes them, and that the Rust engine does too.

**Done:**
- **C FMap fix** (`op_wr.c/.h`, `op_fix.c`, `op_check.c`): the ScanPST errors were stale FMap bytes ("AMap page has csFree of X, but should have Y"). `opw_fmap_state()` counts them and fixer rule R7 repairs them. C `op_import.c` `now_filetime()` also honours `OPST_TEST_NOW` (Unix seconds).
- **`crates/openpst-rs`, the full Rust port:**
  - Read side: `ndb, ltp, msg, search, rtf, mpbb`.
  - Writer: `wr` (journal, AMap/FMap, B-trees, commit), `edit` (heap/BTH/PC/TC builders).
  - Operations: `ops` (ID map, message index, move/copy/delete/purge/state), `folders`, `npm`, `import`, `create` + `tmpl`.
  - Repair and copy: `xcopy` (`Pst::copy_messages_to`), `fix` (`Pst::fix`, R1–R13 plus the repeat loop), `check` (`Pst::check`; the C hash map is ported exactly).
  - Public API: `api` (write methods matching the `openpst` wrapper, plus `test_rebuild`/`test_validate`).
  - The public API mirrors the C-backed `openpst` crate (same method names and types).
- **`crates/pstlab`, the test bench:**
  - `pstop <c|rs> <file> <script>` runs an op script with one engine, one engine per process. The script language is documented at the top of `src/lib.rs`: `create`, `dump`, `fcreate`/`frename`/`fmove`/`fdelete`/`fpurge`/`fprot`, `move`/`copy`/`delete`/`purge`/`state`, `import`, `xcopy`, `fix`, `check`, `reopen`, `ro`. Folder specs: `ipm`, `deleted`, `last`, `0x…`, `p:Path`. Message specs: `m:<folder>:<start>:<count>`, `new`, joined with `+`.
  - `pstdiff [filter]` copies each scenario's base, runs C and Rust with `OPST_TEST_RANDOM=1` and `OPST_TEST_NOW=1767225600`, and compares the logs and the result files byte for byte. Work dir: `F:\PSTWork\diff` (logs are kept).
  - The bases `F:\PSTWork\h1_orig.pst` (2.8 GB) and `h2_orig.pst` (930 MB) are read-only copies of `PST_Test`. Note: h2 has no Inbox; its folders are Amex, Sent, ….
  - `pstlab` (GUI, `--features gui`, eframe 0.38) picks the engine (C/Rust), makes working copies of h1/h2, and creates new PSTs. It has a folder tree and a message list with checkboxes, and buttons for every folder and message op, imports, copying to another PST, Check / Fix, and running the suite. **Clicked through 2026-12-05 (see below).**
- **Result: all 13 scenarios PASS, logs equal and files byte-identical** (earlier notes said 14; the real count is 13: 7 new-PST + 4 h2 + 2 h1). Re-run after the clippy cleanup on 2026-12-05: 13/13, ~77 s total.
  - New-PST scenarios: empty, folders, import, message ops, folder delete/purge, fix, and an xcopy of 25 h2 messages.
  - h2 copies: check, fix, message ops, folders (the Deleted Items rename is refused with -8).
  - h1 copies: check, fix.
  - **ScanPST problems:** both engines find h1's 187 rows without IDs and 55 stale FMap bytes, fix them identically, and the copy then re-checks with 0 problems. They also find and fix h2's 4 AMap issues identically.
- **PST Lab click-through (2026-12-05, h2 work copy `F:\PSTWork\lab_h2.pst`), all PASS:**
  - Rust engine: Check (the 4 AMap issues) → create subfolder "Lab: Test" under Archive → move 3 messages (Archive 35→32) → copy 2 → flag 1 → delete 2 (to Deleted Items) → import 5.
  - Then the C engine on the Rust-edited file: Check reads it cleanly (only 1 leftover stale-FMap issue; the Rust writes had refreshed the other 3 pages) → Fix (repair) → 0 problems, 2800 messages (2793 + 2 + 5).
  - Back to Rust: Check 0 problems → create `F:\PSTWork\lab_other.pst` and xcopy 2 messages into it (2 rows) → folder delete of Lab: Test (moved under Deleted Items) → rename of Deleted Items refused (Err -8).
  - GUI fixes from it: the flag column shows `F`/`C` (the font had no ⚑/✔ glyphs), and the folder list no longer shrinks to a narrow column.
  - Computer-use note: clicks on the right side of a maximized window landed on the Claude Code window, which sits in the upper right corner. Screenshots hide it because it isn't an allowed app. It's not a pstlab bug: keep the pstlab window clear of it.
- **Clippy: 27 → 0 warnings** (`cargo clippy -p openpst-rs -p pstlab --all-features --all-targets`).
  - Changes: is_multiple_of, as_chunks, sort_by_key, iterator loops, merged identical `if` arms in rtf.rs, the `BthCb` alias (ltp.rs) and the `AttList` alias (msg.rs), and an allow for too_many_arguments on `repoint_rec` and for only_used_in_recursion on `rtf walk`.
  - The 8 unused items are marked `#[allow(dead_code)]` for now; delete whichever are still unused after the app swap: `edit::put_bytes`, `copy_row`, `ltp::value_lossy`, `i64`, `ndb::store_cp`, `npm::count`, `subnids`, `rtf::html_to_text_raw`, `wr::has_pending`.
- **Headless GUI tests (2026-12-05), `crates/pstlab/src/bin/pstlab.rs` `mod tests`, egui_kittest 0.38:** drive the real PST Lab UI (the same `App::draw`, no window) by button label.
  - Each `gui_*_c_vs_rust` test re-runs the test binary once per engine (`child_*`), so each engine is in its own process with `OPST_TEST_RANDOM=1`/`OPST_TEST_NOW` set before start (the MSVC C runtime reads its environment only at startup). The child asserts the effect of every click; the parent compares the logs (paths normalized) and the PST files byte for byte.
  - `gui_new_pst_c_vs_rust` (default run, ~2.5 s) covers every button:
    - New PST.
    - Folder create, including names with ':' and ',;' (the GUI turns ',;' into spaces), set target, import 6.
    - All/None, move, copy, mark read/unread (unread counts must match the list), Flag/Complete/Clear flag, delete twice (to Deleted Items, then for good), and message purge.
    - Folder rename, move, delete twice, folder purge.
    - The protected checks: "Is protected?" on Deleted Items and the top folder; rename, delete and purge of Deleted Items are refused.
    - Create a second PST and copy into it (count=3), Check, Fix (count), Fix (repair), Open/Reload.
    - A cross-read: the radio switches to the other engine, which must read the same tree and check clean.
  - `gui_h2_c_vs_rust` (ignored by default, ~34 s) and `gui_h1_c_vs_rust` (ignored, ~92 s) use work copies (`work_dir` = `F:/PSTWork/gui/<kind>/<engine>`; the PSTs are deleted on success, the logs are kept).
    - h2: Check finds the 4 AMap issues; move/copy/flag/unread/delete on Amex → Archive; new folder plus import; a folder move; Deleted Items move/rename refused; Fix (repair) → 0 problems; cross-read.
    - h1: Check → problems; Fix (repair) → 0; then create, import and delete, re-check 0; cross-read.
  - Run: `cargo test -p pstlab --features gui --bin pstlab` (add `-- --ignored` for h1/h2). **All 3 PASS**, logs and files byte-identical.
  - Not covered by the GUI tests: the two "Run … suite" buttons, which only launch `pstdiff` (tested directly).
- **Bugs the GUI tests found (fixed):**
  - **Engine (C and Rust alike): flags didn't show in the message list for PSTs the engine creates.** The template contents table (TMPL_60E) has no PidTagFlagStatus (0x1090) column, so `set_message_state` set the flag on the message but `messages()` read 0 from the table. Fix (read side, both engines, so parity holds): when the table lacks the column, `flag_status` is read from the message's own PC (`op_msg.c msg_flag_status`, `msg.rs Pst::msg_flag_status`). Tables with the column are unchanged.
  - GUI: 4 text fields and the row checkboxes had no accessible name; they're now `labelled_by` their label, and the checkbox by its row text. Sender and subject are drawn proportional (egui 0.38 bundles no emoji fonts, so symbols show as boxes in the app; the harness uses `allow_missing_glyphs()` to match).
  - My earlier misreading: the cross-PST copy's `count=0` line was IPM_COMMON_VIEWS. The copied folder shows `count=2 rows=2`, which is correct.
- **Speed (release, h1 2.8 GB, read-only):** dump 0.19 s C vs 0.17 s Rust, check 3.47 s vs 3.48 s, fix count 2.73 s vs 2.72 s. The same.
- After the reader fix: `pstdiff` 13/13 byte-identical, clippy clean (14/14 with `dup_ids`, see below).
- **>8 GB PST (2026-12-05), `F:\PSTWork\big\big_rs.pst`, 10,345,260,032 bytes (read-only base):**
  - Contents: h1 three times, h2, then h1 a fourth time; 58,345 messages in 185 copied folders.
  - Built with the new script op `xtree` (re-creates a source PST's IPM folder tree and copies every message, one `copy_messages_to` per folder). Scripts: `crates/pstlab/scripts/big_build.sh` (~27 min per engine) and `big_grow.sh` (~17 min per engine).
  - **Both engines built byte-identical 10.3 GB files with identical logs** (`big_c.pst` = `big_rs.pst`).
  - `pstdiff big` (only runs when asked by name), both PASS with logs and files byte-identical:
    - `big_check` (dump, fix count, check; 73 s): 0 problems; 57,645 messages, 239,452 data-tree blocks, 12,175 attachments.
    - `big_ops` (181 s): copy/move/delete/state/purge/import/folder ops on messages from the start, middle and **past 8 GB** of the file, an xcopy from h2, fix, reopen, check.
  - `big_ops`' final check shows 116 idmap (duplicate ID) problems in BOTH engines. That's expected: `OPST_TEST_RANDOM` restarts the same ID stream in every process, and the big file was built in two earlier processes.
  - With real random IDs (`scripts/big_realrand.sh` → `F:\PSTWork\big\real_{rs,c}.pst`), all 20 operations succeed in both engines, and each result checks with 0 problems, also when checked by the other engine.
  - ScanPST run by the user (first build): "Errors were found" in both `real_rs.pst` and `real_c.pst`. Two causes, both fixed (below), and the big files were rebuilt.
- **Fixes from the ScanPST run (2026-12-05, both engines, byte-identical):**
  - **Attachment table vs attachment (ScanPST "Attachment table for N, row doesn't match sub-object: irow = 6"):** cross-PST copy didn't remap named-property columns (pid 0x8000+) in the copied attachment table (subnode 0x671) and recipient table (0x692). The attachment objects were remapped, so the row and the object disagreed. Fix: `xcopy.rs` `tc_named_pids`/`tc_remap` (C `op_xcopy.c` same names; struct `xc_tcdesc`), which remap the column tags and re-sort the column descriptors. The fixer does NOT repair this in files copied by the old engine (only test files have it).
  - **"??Deleting SDO":** `create` wrote the search domain object (node 0x261) as an empty node; Outlook's has a list of folder NIDs, and ScanPST deletes an empty one. `create` no longer writes 0x261 (the state ScanPST leaves).
- **New fixer rule R14 (duplicate IDs, both engines):** a row whose 16-byte ID (0x0E30) doesn't map back to it in the ID map: if another object owns the ID, the row gets a new ID (plus change number and replica blob, as in R1); if the ID has no record, the record is added. New IDs come from `fresh_id`, which retries until the ID map doesn't have it (R1 and R14). Report field `id_conflicts` (C `opst_fix_report`, sys, wrapper, Rust `FixReport`). pstdiff scenario `dup_ids` (base file `F:/PSTWork/diff/dup_base.pst`, built by 3 C processes that repeat IDs): check 5 → fix count 5 → fix 5 → fix count 0 → check 0, byte-identical.
- **Regression after these fixes (all PASS):** pstdiff 14/14 byte-identical (incl. `dup_ids`), headless GUI tests 3/3 (`--include-ignored`), clippy 0 warnings, `cargo test -p openpst -p openpst-rs`, C ctest 3/3 in WSL with `OPST_SANITIZE=ON` (`OPST_TEST_PST` = a copy of `F:/PSTWork/diff/new_import_c.pst`; `dup_base.pst` is broken on purpose and fails the write test's round trips).
- **Rebuilt >8 GB files with the fixed engines (2026-12-05):** build ~27 min, grow ~17 min per engine, logs identical, `big_c.pst` = `big_rs.pst` byte for byte (10,345,260,032 bytes, set read-only again, no node 0x261). `big_realrand.sh` (its logs are now `ops_{rs,c}.log`; ScanPST writes `real_*.log` next to the PST): both engines 0 errors, both `real_*.pst` check 0 problems, also when checked by the other engine.
  - User's ScanPST on these: still "Errors were found" (the same 8 attachment rows, plus "??Deleting SDO").
- **Real cause of the attachment error (fixed, both engines):** in the source, a large attachment-table cell (30 KB image, row 6) and the attachment's own value share ONE data block (same BID, refcount 2). The copy wrote the same bytes into two blocks; ScanPST compares the BIDs. Fix: `clone_plain` (xcopy.rs / op_xcopy.c) keeps a per-message map source bid -> destination bid for nodes copied unchanged and calls `add_ref` instead of writing a duplicate. Diag: `msg.rs` test `attachment_table` prints `DIAG-HNID` lines (cell/attachment subnodes with their BIDs).
  - Test file `F:\PSTWork\att\africa_{rs,c}.pst` (create + xcopy of h1 TRAVEL/Africa, 49 messages; byte-identical): **user's ScanPST: no errors, no notes** (rs, c, and a copy). The empty-SDO change (above) was a wrong guess; "Deleting SDO" must come from the big file's operations; to be seen in the boundary test.
  - Regression after it: pstdiff 14/14, GUI default test, clippy 0, C ctest 3/3.
- **Size-boundary test (user's idea), `crates/pstlab/scripts/boundary.sh`:** grows `F:/PSTWork/boundary/grow.pst` (Rust, real random IDs) with h1's folders in 200-message xcopy chunks (folder list `F:/PSTWork/h1_folders.tsv`, 4 passes) and saves `snap_<MiB>MiB.pst` at 1900, 2100, 3950, 4150, 4600 ... 7600, 8050, 8250, 8600 ... 10100 MiB; both engines check each snapshot (`summary.log`). `boundary_scan.sh` runs ScanPST on each snapshot as it appears.
  - **Result (2026-12-05): no size boundary.** 14 snapshots from 1,926 MiB to 8,614 MiB (34 → 157 folders, 12,331 → 53,270 items), plus the final file (9,475,728,384 bytes, where the 4 passes of h1 ran out): Rust check 0, C check 0, and ScanPST "No errors were found" with 0 flagged log lines (no "Deleting SDO") on every one.
  - `sdo_probe.sh`: small files, one per operation (folder delete/purge/rename/move, message ops, fix), all scan clean with no notes, so "Deleting SDO" was not reproduced.
  - `run_scanpst.ps1` (copied from OpenOutlook's `run_scanpst2.ps1`): drives SCANPST.EXE headless with Win32 messages (no mouse or keyboard); prints NO_ERRORS/MINOR/ERRORS/TIMEOUT and the folder and item counts, and appends the result to `-Out`. `-Repair` only on a throwaway copy; repeat until NO_ERRORS (it can take several passes).
  - `big_rescan.sh`: rebuilds the >8 GB files with the current engines (the earlier ones were built before the shared-block fix), runs big_realrand, then runs ScanPST on `scan_big.pst` (a copy of big_rs) and `real_{rs,c}.pst`. Results go to `F:/PSTWork/big/rescan.log`, `scan_results.txt` and `scan_flags.txt`.
  - **big_rescan result (2026-12-05), the original failing recipe with the fixed engines:** build + grow byte-identical across engines (10,345,260,032 bytes), big_ops 0 errors in both, cross-engine checks 0. ScanPST (headless): `scan_big.pst` (before the ops) NO_ERRORS, 190 folders / 57,645 items; `real_rs.pst` and `real_c.pst` (after the ops) NO_ERRORS, 190 / 57,466 (the same counts as the user's failing scan); 0 flagged lines in all three, so no "Deleting SDO". The 8 attachment-row errors and the SDO note are both gone.
- Build: `cargo build --release -p pstlab --features gui` gives `target/release/{pstop,pstdiff,pstlab}.exe`.

**App swap (`v0.1.9`, `Rev 32`, 2026-12-05):**
- `apps/desktop/src-tauri`, `oo-mirror` and `oo-junk` now depend on `openpst-rs`; the app no longer links the C engine (`cargo tree -p openoutlook-desktop` shows only `openpst-rs` + `openpst-text`). `openpst` / `openpst-sys` / `native/openpst` stay in the workspace for `pstlab`/`pstdiff` and as the reference engine.
- API adjustments: `Pst::open`, `create`, `create_ex` take `impl AsRef<Path>` (UTF-8 only, else `Kind::Arg`); `verify()` returns `VerifyReport` with `.text` (serde-skipped), and `VerifyReport` is `Serialize`; `html_to_text` takes bytes; `display_name()` returns `&str`. `PstLock` moved from the wrapper crate to `oo-mirror::lock` (error `MirrorError::Locked{path,detail}`). The app's `OpenStore::RawPst` holds `Box<Pst>` (the Rust `Pst` is ~760 bytes).
- Dead code removed from `openpst-rs` (no `allow(dead_code)` left). `openpst-sys` ABI test updated: `opst_fix_report` is 48 bytes (R14's `id_conflicts`).
- Labels: About/status bar say `openpst-rs <ver> (Rust engine)`; the sample PST, the deb description and the .desktop comment no longer say C11/statically linked. `build-linux-deb.sh`'s check now verifies no libopenpst shared library is linked.
- Verified: clippy 0 warnings (workspace, all targets); `cargo test --workspace` (24 suites); pstdiff 14/14 byte-identical; pstlab headless GUI tests 6/6 (`--include-ignored`); new ignored app test `real_pst_reads_through_app_paths` (`OO_TEST_PST`, default `F:/PSTWork/h2_orig.pst`) runs the app's folder tree, message list, body extraction, EML build, check and verify over every message: h2 2,793 messages, h1 13,713 (2 over the 25 MB EML cap, skipped), verify 0 problems on both (check reports each file's own 1 problem, same as the C engine).
- Builds: Windows `C:\StandAlone\OpenOutlookRust\OpenOutlook.exe` (0.1.9); Linux `dist/openoutlook-rust_0.1.9_amd64.deb` (WSL; the build copy needs `chmod -R u+rwX` after rsync because drvfs files can show mode 000).

**Size limits only at upload (`v0.1.10`, `Rev 33`, 2026-12-05):**
- The PST engines have no message or attachment cap; a value can be up to 4 GiB (the data tree's 32-bit size). New guard in both engines (`put_block_slices` / `opw_put_blocks`): a value over 4 GiB or 1021 x 1021 blocks is refused with `Arg` ("too large for a PST") before anything is written, instead of writing a wrong size. Test `edit::tests::oversize_value_is_refused`.
- `oo_gmail::build_rfc2822_mime` no longer caps the size (EML export and PST transfers build any size). Gmail uploads check `ensure_gmail_size` (25 MB: send, draft, import). Hotmail/Outlook.com import (`import_mime_message`) checks `GRAPH_MAX_IMPORT_MIME_BYTES` = 25 MB (user: Hotmail's cap is also about 25 MB; was 35 MB, the attachment cap `GRAPH_MAX_ATTACHMENT_BYTES` is unchanged).
- `transfer_messages`: an oversize message now fails only itself at upload; it stays in the source (also on a move) and the result says "N not transferred and left in place". Before, the 25 MB check ran while preparing the batch and one big message failed the whole transfer, even to Hotmail.
- Verified: clippy 0, 24 test suites, pstdiff 14/14, C ctest 3/3 with sanitizers (WSL), app test `real_pst_reads_through_app_paths` on h1: all 13,713 messages export to EML (2 are over 25 MB).
- Builds: `C:\StandAlone\OpenOutlookRust\OpenOutlook.exe` (0.1.10), `dist/openoutlook-rust_0.1.10_amd64.deb`.

**Hotmail sync removes what left the server folder (`v0.1.11`, `Rev 34`, 2026-12-05):**
- Bug (user): the Hotmail Inbox showed 26 messages and "Up to date" while Outlook on the web showed 3. Sync only added/updated (newest 150 Inbox / 50 per other folder); messages moved or deleted in another client stayed in the local mirror forever.
- Fix: after all folders are pulled, `sync_microsoft_account` step 2b lists each folder's message IDs on the server (`GraphClient::list_folder_message_ids`, `$select=id`, from one day before the sync window) and calls `AccountMirror::reconcile_folder`, which removes local messages of that folder (within the window) the server no longer has, except those with pending local ops. Local copy only; no server op. Folders whose listing failed are skipped. Summary text shows "N removed". `SyncDb::list_message_ids_in_folder`. Test `reconcile_removes_only_messages_gone_from_the_server_folder`.
- Superseded for Hotmail by the delta replica in `v0.1.12` (below); the reconcile now runs once per folder when its first delta round completes.

**Hotmail mirror = replica of the mailbox within the window (`v0.1.12`, `Rev 35`, 2026-12-05):**
- User: the mirror PST must be a proper replication of the online mailbox; keep the 12-month window by default, with an option for the whole mailbox.
- `sync_microsoft_account` step 2 now runs a Graph delta round per folder (`sync_folder_delta_page`, `$filter=receivedDateTime ge` one day before the window's edge; no filter for "All"). The folder's state is stored in `folders.delta_token` as `next:<nextLink>` (round in progress, saved after every page, so a big first download resumes) or `delta:<deltaLink>` (done; later syncs fetch only changes). Max 20 pages (1,000 changes) per folder per sync (`MAX_DELTA_PAGES_PER_SYNC`); the summary says "first download continues in N folder(s)". `@removed` entries -> `AccountMirror::apply_server_removals` (keeps messages with pending ops). A failed request clears the folder's link (new round next sync). When a folder's first round completes, `reconcile_folder` clears leftovers from before.
- `graph_full_message` (one helper replacing 4 copies): full message + every attachment; attachments not returned inline (large files, attached messages) come from `GraphClient::download_attachment` (`/attachments/{id}/$value`). The old "load older" path also stored no attachments; fixed. `MAX_MIRROR_ATTACHMENT_BYTES` is now the PST per-value limit (4 GiB) instead of 25 MB.
- Window option: Account Settings -> Email, column "Mail to keep offline" (1/3/6/12/24 months, All). Command `set_account_sync_window` (mounts the mirror, `AccountMirror::set_sync_months`, saves `AccountConfig.sync_months`, then the UI starts a sync). Changing the window clears all delta tokens; a shorter window removes local messages older than it (local only, after a confirm). `open_or_create` also clears the tokens when the stored window differs. `SyncDb::clear_delta_tokens`, `list_message_ids_older_than`. Tests: `changing_the_window_restarts_delta_and_trims_older_mail`, mirror test keeps a 30 MB attachment.
- Not yet tried against the live Hotmail account by me. Gmail is NOT yet a replica (newest 100 Inbox + 20/40 per label, one copy per message, Starred/Important skipped, no removals); waiting on the user's choice of how labels map to folders. (Done in `v0.1.13`, below.)

**Gmail mirror = replica, one copy per label like Outlook (`v0.1.13`, `Rev 36`, 2026-12-05):**
- User chose "like Outlook": a message with several labels appears in each mapped label folder (Inbox, Starred, Important, Sent, Drafts, user labels). A message in Trash or Spam shows only there. Archived mail with no mapped label is not mirrored (there is no All Mail folder).
- Each copy is stored under `"<gmailId>|<labelId>"` (`oo_mirror::label_copy_id`, `base_remote_id`). `AccountMirror::set_label_copies(base, folders, read, flag, content)` makes the copies match: duplicates an existing local copy (`pst.copy_messages`) or imports `content`, else returns `CopiesOutcome::NeedsContent` without changing anything; removes copies in other folders (local only); syncs read/flag on all copies; renames old bare-ID rows; skips messages with pending ops (`SyncDb::has_pending_op_for_base_id`). `apply_remote_messages_inner(.., match_by_imid)`: label copies must not be matched by Internet message ID (that would move one copy onto another). Test `gmail_label_copies_follow_the_labels`.
- `sync_google_account`: with no stored history ID (`GMAIL_HISTORY_META`; cleared by `clear_delta_tokens` on a window change) it runs a full pass: profile history ID, every message ID per mapped label + UNREAD with `q=after:` (a day before the window), `set_label_copies` for each (200 per lock), full downloads capped at 500 per sync (`GMAIL_FETCH_BUDGET`), then local messages in the window no label lists are removed. The history ID is stored only when the pass finished with no errors or leftovers, so a large first download continues on the next sync. Later syncs read `users.history` (messagesAdded/Deleted, labelsAdded/Removed), get each message `format=minimal`, and apply; 404 on a message = deleted; 404 on history = expired, full pass.
- `gmail_full_message` now keeps attachments and inline pictures (`GmailMessage::attachment_parts`, small parts inline, others via `get_attachment`); before, Gmail mirrors stored no attachments. Test `gmail_attachment_parts_and_history_labels_parse`.
- Ops: `gmail_push_op` (shared by the sync and the fast push) sends the base ID; a move adds the destination label and removes the copy's own label (from the suffix) and rebinds the row to `id|dest`. Quick Inbox / Sent refresh and "load older" download only messages not held yet, through `set_label_copies`. main.rs: cloud copy maps the new row `id|dest` for Gmail too; cross-account transfer downloads raw MIME by base ID and maps imported Gmail rows as `id|label`.
- Not tried against the live Gmail account by me (no mock-server test of the full sync).

**Links in message bodies open again (`v0.1.14`, `Rev 37`, 2026-12-05):**
- Bug (user): clicking a link in an email did nothing. Cause: the body iframe was `sandbox=""` (no popups, no navigation) and the sanitizer gives links `target="_blank"`, so the click was silently dropped; nothing in the app caught it. Not the Trust Center (that only controls pictures).
- Fix: `frontend/email-links.js` `wireEmailFrameLinks(frame, getStoreId)`, used by the reading pane (`main.js`) and the popout (`reader.js`). The frames are now `sandbox="allow-same-origin"` (still no scripts, so the body can't run code) so the app can listen to clicks inside: http/https go to `open_external_url` (default browser, Rust re-checks the scheme), mailto opens a new message to that address. Middle-click too. Each link gets a tooltip with its URL. Checked in a browser harness (web + mailto calls, frame not navigated, body script blocked); not clicked in the built app by me.

**Phishing warning for hidden link destinations (`v0.1.15`, `Rev 38`, 2026-12-05):**
- User reported a picture link that did nothing. The mail (fake "CanvasPrints Promo" from finfine.it.com, attachments inboxrules.txt / ATT00001.pdf) used relative random hrefs plus `<base href="http://…ms-teams.us.com/">`, so scanners don't see the real address. The sanitizer strips `<base>` and accepts only absolute http/https/mailto links, so those links stay dead (on purpose).
- `oo_html::SanitizeStats.phishing_warning: Option<String>`: set when a `<base>` address would complete relative links (shows its host, or the cleaned-up text when it isn't a valid address), or when a link's text is a web address on another site than its href (`shown_link_host`, `same_site` allows subdomains). Shown as a red infobar (`#phish-bar`, popout `#r-phish-bar`) above the pictures bar. Test `hidden_and_deceptive_links_raise_a_phishing_warning`. Checked in the built app on the real email: bar shows "4 link(s) would lead to xn--_otq_giqzswn-vgb.ms-teams.us.com" and wraps cleanly.

**Documentation pass (`v0.1.16`, `Rev 39`, 2026-12-05):**
- New `crates/openpst-rs/README.md` (engine API, write transactions, size limits, modules with their C originals, repairs R1–R14, tests and verified results, maintainer rules) and `crates/pstlab/README.md` (tools, script language, tests, scripts).
- DESIGN_SPEC: the stack, the architecture diagram and the crate table now show `openpst-rs` as the only engine. §3.2 covers the Rust engine (R1–R14, 4 GiB values, >8 GB files). New §3.5 (mirror replica: window, Graph delta, Gmail label copies). §4.1 covers the reading-pane frame, link handling and the phishing bar. §7 adds `arrange_message_list` and `set_account_sync_window`. §8 has the real test counts and the current build practice. New §10 holds the platform rules from the spike.
- README and HANDOFF §1–3 updated.
- **C engine removed from this repo:** `native/openpst`, `crates/openpst-sys`, `crates/openpst`, `pstdiff` and `openpst-rs/tests/diff_read.rs` are gone (last commit with them: `2c9cea6`, v0.1.15). The C engine lives with the original OpenOutlook project (`F:\Claude\OpenOutlook\native\openpst`), which got the engine fixes made here in its commit `1fdfb8a`, OpenOutlook 0.1.97 (R7 FMap repair, R14, flag-status read fallback, xcopy named-property remap + shared-block `add_ref`, no empty node `0x261`, 4 GiB guard, `OPST_TEST_NOW`). `openpst-text` lost its C ABI (`op_rs_fold_cp`, `op_rs_htmlent`) and is plain Rust. `pstop` takes `<file> <script>`; the PST Lab GUI and the scripts run the Rust engine only (GUI tests `gui_new_pst`, `gui_h2`, `gui_h1`).
- Verified: `cargo test --workspace` 22 suites / 71 tests, clippy 0 warnings, `cargo test -p pstlab --features gui --bin pstlab` pass.
- `SPIKE_STATUS.md` removed (history only; nothing referenced it). The app's leftover spike labels were renamed: sample PST "OpenOutlookRust Sample Mailbox" (`create_sample_pst_file`, dir `state/sample`), and the credential-store self-test namespace is `OpenOutlookProbe` (was `OpenOutlookSpike`; it writes and deletes one test entry).

**PST Integrity Report shows stale FMap bytes (`v0.1.17`, `Rev 40`, 2026-12-05):**
- User ran Check on a copy of `rmarrash_hotmail.pst`: "1 issue(s) detected" but AMAP 53 in the breakdown. The check counts stale FMap bytes as one problem; the breakdown counts the bytes. The user then ran Repair (R7 rewrote them) and the copy scanned clean in both the app's check and SCANPST.
- `main.js runVerifyPst` reads the byte count from the check text (`N FMap bytes disagree`) and shows it: Status "⚠ 1 issue(s) detected (53 stale FMap bytes)", Structure Check Problems "1 (53 stale FMap bytes), minor; Repair rewrites them". Rendered with the real frontend and a stubbed backend: wraps cleanly.

**Collapsible folders in the folder pane (`v0.1.18`, `Rev 41`, 2026-12-05):**
- User: every folder's subfolders were always shown, unlike Outlook Classic. Folders with subfolders now have an arrow (drawn in CSS, `.tree-arrow`, pointing down when open and right when collapsed; the mailbox arrow uses it too). Click the arrow or double-click the folder to collapse / expand; right-click a folder: Expand / Collapse Folder; right-click the mailbox: Expand All Folders / Collapse All Folders.
- State is remembered across restarts in `localStorage` `oo.collapsedFolders` (`<storeId>|<nid>`), next to `oo.collapsedStores`. Default is expanded. `flattenFolders` now marks `hasChildren`; `renderFolderTree` skips rows below a collapsed folder.
- Checked with the real frontend and a stubbed backend (a tree like the user's): arrow click, double-click, reload keeps the state, both mailbox menu items. Not clicked in the built app.

**Reading pane keeps up when arrowing quickly through the list (`v0.1.19`, `Rev 42`, 2026-12-08):**
- User: moving up/down quickly through the Inbox (both accounts), the reading pane showed every message passed, one after another, before reaching the highlighted one; the delay grew with each message passed. Cause: `openMessage` sent a `read_message` for every row passed and rendered every reply in order. The backend runs them one at a time (store lock, sanitizing, pictures for trusted senders), so the last one waited behind all the others.
- Fix (`main.js openMessage`): each call takes a sequence number (`readSeq`); at most one `read_message` runs at a time (`readInFlight`), selections made meanwhile wait, and only the newest one is read when it ends; a reply for a message no longer selected is dropped. `clearReadingPane` bumps the sequence so a late reply can't repaint a cleared pane. "Mark item as read when selection changes" now applies to the message that was shown (`shownMsgNid`), not to rows skipped on the way.
- Checked with the real frontend and a stubbed backend (one read at a time, 400 ms each), 10 Down-arrow presses 50 ms apart: before, 10 reads, the pane showed all 10 in turn and reached the highlighted one after 4.1 s; after, 3 reads (first, one in the middle, the last) and the highlighted one showed after 1.3 s. Not timed in the built app.

**JS-to-Rust Migration Phases 1–3 & Modular Backend (`v0.1.20`, `Rev 43`, 2026-12-08):**
- Moved frontend business logic, state, layout math, and HTML processing from vanilla JS into pure-Rust crates (`oo-domain`, `oo-html`, `oo-junk`) and modular Tauri commands; see [rustmigration.md](rustmigration.md) for the complete inventory and metrics.
- **New pure-Rust modules:** `oo-domain::display` (unified byte/date/avatar/reminder formatters), `oo-domain::ui_state` (`openoutlook-rust-ui-state.json` replacing all `localStorage` across every window with live `"ui-state-updated"` broadcasts), `oo-domain::calendar_view` (date grids, dual mini-months, greedy overlap-column layout, Graph UTC/all-day form normalization), `oo-domain::contacts_view` (`openpst-text` folded sort & A–Z jump map), and `oo-html::compose` (`kuchikiki`-based `data:`→`cid:` extraction, `<p style="margin:0;">` normalization, HTML↔plain-text, signature/table builders, missing-attachment check).
- **Eliminated IPC & JS duplication:** Added Rust-side `ActiveMessageCache` (`get_arranged_messages`, `search_arranged_messages`, `rearrange_active_messages`, `compute_neighbor_selection`) removing the full-list JS→Rust round-trip; wired `compose.js` autocomplete/Select Names/field editing directly to `oo-domain::recipients` (quoted-comma safe); moved auto-spam-check 30s throttle and People batched photo fetching (`tokio::sync::Semaphore(4)`) into Rust; moved Junk Options working-list normalization into `oo-junk::JunkLists`.
- **Modular Tauri host & declarative Options:** Split `apps/desktop/src-tauri/src/main.rs` (8,233 → 1,204 lines) into 9 feature modules under `apps/desktop/src-tauri/src/commands/`. Annotated all 80 File → Options / Trust Center controls in `index.html` with `data-opt` / `data-tc-opt` attributes so `main.js` binds directly to Rust's `OutlookOptions` / `TrustCenterSettings` schema (-813 lines / -35.1 KB of JS removed across all 6 active JS files; 0 `localStorage` calls left).
- Verified: `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings across all 11 crates), 14 new unit tests in `oo-domain` & `oo-html`, and release `openoutlook-desktop.exe` built cleanly with MSVC.

**Instant Reading Pane & Progressive Async Image Streaming (`v0.1.21`, `Rev 44`, 2026-12-08):**
- User reported emails taking a long time to appear in the reading pane. Investigation found five compounding bottlenecks (email bodies were already read from the local PST mirror, not the mail server):
  1. `read_message` blocked synchronously on `remote_img::fetch_many_safe` for trusted/safe senders (up to 12s/URL, 20s batch), constructed a brand-new `reqwest::Client` + TLS handshake per image hop with no cross-message caching, and ran `sanitize_email_html` twice.
  2. `main.js` serialized every click behind `while (readInFlight)` and scanned all `.msg-row` elements via `querySelectorAll(".msg-row")` on each click.
  3. `set_message_state` ran synchronously on the UI thread and invoked `reconcile_tray_indicator` → `pst.messages(inbox_nid)` on every mounted store, which opened every message node in both Inboxes due to `TMPL_60E_COLS` omitting column `0x1090`.
  4. `run_inbox_spam_check` (auto-triggered on clicking Inbox/Junk) and 5-minute background Junk Cleaner loops held the exclusive `state.stores` mutex across 200+ message opens and evaluations, stalling `read_message`.
  5. `read_message` ran `html_to_text` while holding `state.stores` and had no rendered-message cache.
- **Fixes:**
  - `oo-html`: added single-pass `sanitize_email_html_progressive` + `ServedImageSlot` (`Ready` vs `PendingRemote`) and atomic `Debug` `DecodedPixelBudget` (`crates/oo-html/src/lib.rs`, `image.rs`), plus unit test `progressive_sanitize_creates_pending_remote_slots_only_when_allowed`.
  - `remote_img.rs`: replaced per-image client creation with a single shared HTTP/2 + TLS keep-alive `reqwest::Client` backed by `PublicOnlyDnsResolver` (60s verified-public-IP DNS cache, same SSRF/DNS-rebinding protection) plus `RemoteImageCache` (64 MB / 512-entry LRU, 60s negative cache, in-flight dedup with `Drop` cleanup guard).
  - `main.rs` & `commands/mail.rs`: upgraded `oo-img` to `register_asynchronous_uri_scheme_protocol` for non-blocking per-image streaming (inline/cached images respond synchronously; uncached remote images stream asynchronously on Tokio with per-message 32 MB / 64M-pixel budgets); added epoch-invalidated `RenderedMessageCache` (16-entry LRU, invalidated on settings/junk/draft/delete/move/store changes); moved `html_to_text`, HTML sanitization, and junk evaluation outside the `stores` lock; converted `set_message_state` to `async` (`spawn_blocking`).
  - `openpst-rs`, `commands/junk.rs`, `commands/scheduler.rs`: added `Pst::unread_nids` (reads only `0x0E07` flags from the contents table) for `reconcile_tray_indicator`; chunked `run_inbox_spam_check` and periodic Junk Cleaner scans (10–20 messages per lock slice + `yield_now`, with rule evaluation outside `stores` lock, on `spawn_blocking`).
  - `main.js`: removed `while (readInFlight)` stall (keeping `readSeq` stale-response guard) and switched active-row highlighting to O(1).
- Verified: `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings), unit tests passing (`oo-domain` 26/26, `oo-html` 15/15, `oo-junk` 3/3, `openpst-rs` 6/6, `remote_img` SSRF unit test), `main.js` brace check `diff=0`, release `openoutlook-desktop.exe` (`24,592,896` bytes) built and mirrored to `C:\my_programs\OpenOutlookRust\openoutlook-desktop.exe`.

**Shared Leptos Rust-WASM UI (Reminders, Reader, People) & Sync/Forward/Junk/Photo Fixes (`v0.1.22`, `Rev 45`, 2026-12-08):**
- **Shared `oo-ui-wasm` crate (Phases 3.3 & 4.1):** Replaced `reminders.js` (231→2 lines), `reader.js` (217→2 lines, plus pure-Rust `wire_email_frame_links`), and `people.js` (751→2 lines) with one unified Leptos 0.7 CSR crate at `apps/desktop/ui-wasm` compiled into `apps/desktop/frontend/wasm/oo_ui_wasm_bg.wasm` (cumulative `-1,837` lines / `-72.1 KB` of handwritten JS removed; CSP updated with `'wasm-unsafe-eval'` while keeping reading-pane iframe script-free). Unified build scripts added at `scripts/build-wasm-ui.{ps1,sh}`.
- **Reminders auto-popup & auto-close:** Separated `popup_shown_reminder_keys` from `active_reminders` so calendar refreshes cannot suppress popups and snoozed reminders re-pop when expired; moved the periodic reminder poller into a dedicated `sync_lock`-free Tokio loop (8s initial check, then every `reminder_check_minutes`); auto-closed the `"reminders"` window when the last active reminder is snoozed, dismissed, or deleted (`commands/calendar.rs`, `commands/scheduler.rs`).
- **Junk Email Delete & preselection consistency:** Fixed `getEffectiveTargetStoreId()` / `deleteSelectedMessages()` in `main.js` so checked rows always delete from their own store (not a stale `activeMsgStoreId` from another account) and replaced the 30s empty-return spam-check throttle with a 30s result cache (`spam_check_cache` in `main.rs` / `commands/junk.rs`, auto-invalidated on deletes/moves/exceptions/rule changes).
- **Self-sent email Inbox mirroring:** Added `SyncDb::find_movable_by_internet_message_id` (`crates/oo-mirror/src/sync_db.rs`, `mirror.rs`, `sync_engine.rs`) so `internet_message_id` move deduplication never cross-matches between `FolderRole::SentItems` and non-Sent folders—preserving both the Sent Items copy and received Inbox copy when emailing yourself. Unit test `self_sent_email_keeps_both_sent_and_inbox_copies`.
- **Forward / Reply remote image preservation:** Added `oo_html::sanitize_compose_html_for_editor` (`crates/oo-html/src/lib.rs`, `compose.rs`, `commands/compose.rs`) proxying safe remote `https://` newsletter images through our SSRF-safe `oo-img://` cache in the Compose editor (filtering tracking pixels & keeping strict CSP) and restoring original `https://` URLs via `data-oo-remote-src` on send/save. Unit test `compose_forward_preserves_remote_images_via_proxy_and_restores_on_send`.
- **People Contact Photo upload:** Added `GraphClient::upload_contact_photo` (`PUT /me/contacts/{id}/photo/$value` in `oo-graph`), `commands::people::upload_contact_photo` (4 MB & JPEG/PNG/GIF validation + instant cache update), and **📷 Photo** / **📷 Change Photo…** buttons in `apps/desktop/ui-wasm/src/people.rs`.
- Verified: `cargo clippy --target wasm32-unknown-unknown -- -D warnings` (0 warnings), `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings across all 11 crates), 52/52 unit tests passing (`oo-domain` 26/26, `oo-html` 16/16, `oo-junk` 3/3, `oo-mirror` 7/7), release `openoutlook-desktop.exe` (`24,878,592` bytes) built and mirrored to `C:\my_programs\OpenOutlookRust\openoutlook-desktop.exe`.

**Phase 4.2 — Calendar Workspace Migrated to Shared Leptos Rust-WASM (`v0.1.23`, `Rev 46`, 2026-12-08):**
- Migrated the entire Classic Outlook Calendar workspace (`calendar.js`, 802 lines deleted) and Appointment/Meeting editor modal into [apps/desktop/ui-wasm/src/calendar.rs](apps/desktop/ui-wasm/src/calendar.rs), mounted alongside People from a single unified ES module loader (`apps/desktop/frontend/wasm/boot-main-views.js`, 5 lines) so `index.html` instantiates `oo_ui_wasm_bg.wasm` once.
- Full feature parity: dual mini-months with prev/next navigation, My Calendars sidebar with Graph color indicators, Month / Week / Work Week / Day / Next 7 Days grids, all-day strip, greedy overlap columns, work-hours shading & auto-scroll, 60s live current-time line, double-click slot creation, Appointment/Meeting CRUD modal, and `window.OOCalendar` bridge (`onActivate`, `refreshEvents`, `isEditorOpen`, `closeEditor`, `jumpToIsoDate`, `openNewMeetingWith`).
- Removed 118 lines of static Calendar HTML/modal markup from `index.html`; cumulative handwritten JS is now down to `8,050` lines (`300.7 KB`, **-2,636 lines / -24.7%** from baseline).
- Benchmarks & verification: shared `oo_ui_wasm_bg.wasm` (all 4 modules combined: Reminders, Reader, People, Calendar) is `964,655` bytes (`942 KB` raw); adding Calendar grew the brotli-embedded `openoutlook-desktop.exe` by only **`+40 KB`** (`24,878,592` → `24,919,552` bytes). Zero clippy warnings on `oo-ui-wasm` (`wasm32-unknown-unknown`) and all 11 native workspace crates; mirrored to `C:\my_programs\OpenOutlookRust\openoutlook-desktop.exe`.

**Phase 4.3 — Compose Window Migrated to Shared Leptos Rust-WASM + People → Meeting & Partial Font-Resize Selection Fixes (`v0.1.24`, `Rev 47–48`, 2026-12-08):**
- **Compose window migrated to `oo-ui-wasm`:** Replaced all 1,710 lines of `apps/desktop/frontend/compose.js` (deleted) with [apps/desktop/ui-wasm/src/compose.rs](apps/desktop/ui-wasm/src/compose.rs) (`2,973` lines) + [apps/desktop/ui-wasm/src/compose_dom.rs](apps/desktop/ui-wasm/src/compose_dom.rs) (`412` lines) and a 2-line ES module loader (`apps/desktop/frontend/wasm/boot-compose.js`).
- Full feature parity in pure Rust-WASM: 4-tab Classic Ribbon (`Message`, `Insert`, `Format Text`, `Options`), WYSIWYG `contenteditable` formatting + saved selection restore, font family/size/color/highlight/Quick Styles/HTML source toggle, inline image paste & `blob:` normalization + interactive Leptos `.img-resizer` overlay (`25% / 50% / 75% / 100%` + pointer drag handle), native multi-file attachment picker + drag-and-drop overlay + forward/draft attachment preservation, reactive recipient autocomplete (`To`/`Cc`/`Bcc`), draggable **Select Names: Contacts** modal, **Check Names (`Ctrl+K` + pre-send resolution modal)**, **Insert Table**, **Signature** insertion, **Save Draft**, **Send**, and cross-window live theme sync.
- **Compose partial-selection font grow/shrink fix (`Rev 48`):** Fixed `compose_dom::apply_font_size_pt` (which previously detached `<font size="7">` without re-selecting the replacement `<span>`, causing WebView2 to collapse partial-word/partial-line selections back to offset 0) to keep live editor selections, move child nodes, clear nested `font-size` styles on descendants so repeated grow/shrink always takes effect, and re-select the newly inserted span(s) while updating `saved_range`.
- **People → Meeting button enabled for all contacts:** Updated `apps/desktop/ui-wasm/src/people.rs`, `calendar.rs`, and `tauri.rs` so both the ribbon **Meeting** button and the contact card **Meeting** button stay enabled even when a contact has no email address stored (opening the Calendar New Meeting modal pre-filled with `"Meeting with <Name>"`, or pre-filling the `Required` attendee field when an email is present).
- Benchmarks & verification: cumulative handwritten JS across the entire frontend is now **`6,342` lines (`243.9 KB`, `-4,344` lines / `-40.7%` from baseline)**; shared `oo_ui_wasm_bg.wasm` (all 5 modules: Reminders, Reader, People, Calendar, Compose) is `1,270,734` bytes (`1,241 KB` raw); adding all of Compose grew the brotli-embedded `openoutlook-desktop.exe` by only **`+68 KB`** (`24,919,552` → `24,989,184` bytes). Zero clippy warnings on `oo-ui-wasm` (`wasm32-unknown-unknown`) and all 11 native workspace crates; mirrored to `C:\my_programs\OpenOutlookRust\openoutlook-desktop.exe`.

**Phase 4.4A — Main Window Dialogs & Backstage Pages Migrated to `oo-ui-wasm` + Headless E2E Harness (`v0.1.25`, `Rev 49–50`, 2026-12-09):**
- Extracted and migrated all 4 standalone dialog & Backstage suites from `apps/desktop/frontend/main.js` (`6,285` → `4,076` lines, **`-2,209` net lines / `-92.5 KB`** removed) into modular Rust-WASM files under `apps/desktop/ui-wasm/src/main_dialogs/`:
  - [main_dialogs/mod.rs](apps/desktop/ui-wasm/src/main_dialogs/mod.rs): shared DOM helpers, `init_draggable_modals` / `reset_modal_position`, `window.OOMainDialogs` bridge, and JSON-compatible `serde_wasm_bindgen` IPC serialization in `tauri.rs`.
  - [main_dialogs/movecopy.rs](apps/desktop/ui-wasm/src/main_dialogs/movecopy.rs): Outlook-style **Move / Copy Items** modal (`Ctrl+Shift+V`) with filterable store/folder tree and live `New…` folder creation.
  - [main_dialogs/junk.rs](apps/desktop/ui-wasm/src/main_dialogs/junk.rs): **5-tab Junk E-mail Options** modal (with `.txt` Import/Export), **Clean Junk Now** tick-box preview modal, and Backstage **Junk Cleaner / 19 Rules / Keywords / Cleaner Log** controller.
  - [main_dialogs/accounts.rs](apps/desktop/ui-wasm/src/main_dialogs/accounts.rs): Classic Outlook **Backstage** controllers (Info, Save As, Save Attachments, Print, Office Account), **4-tab Account Settings** (`Email | Data Files | Junk Cleaner | Inbox Cleaner`), and **Data File Settings & Check/Repair** sub-modal.
  - [main_dialogs/options.rs](apps/desktop/ui-wasm/src/main_dialogs/options.rs): Classic Outlook **File → Options** (declarative `data-opt` / `data-tc-opt` schema binding), Trust Center trusted lists, Linux Multi-GPU picker, and **Reading Pane / Editor Options / Signatures** sub-dialogs.
- Mounted via `mount_main_dialogs()` in `apps/desktop/frontend/wasm/boot-main-views.js` (6 lines).
- **Zero-Dependency Headless E2E Test Environment (`Rev 50`):** Added [scripts/test-frontend-headless.ps1](scripts/test-frontend-headless.ps1) + `scripts/headless-tests/{mock-tauri,suite-main,suite-compose,suite-reader,suite-reminders}.js` serving `apps/desktop/frontend` with stateful dummy Microsoft/Gmail/PST accounts inside real headless Microsoft Edge (WebView2/Chromium) without modifying production files. Immediately caught and fixed a nested `FolderNodeDto` (`info: { nid, name, unread_count }`) deserialization bug in `main_dialogs/mod.rs` for Move/Copy Items; **13/13 E2E suites pass in ~14s** with 0 console/WASM errors.
- Benchmarks & verification: cumulative handwritten JS across the entire frontend is now **`4,134` lines (`153.7 KB`, `-6,552` lines / `-61.3%` from baseline)**; shared `oo_ui_wasm_bg.wasm` is `1,612,234` bytes (`1,574 KB` raw); adding all 4 dialog & Backstage suites grew `openoutlook-desktop.exe` by only **`+68 KB`** (`24,989,184` → `25,058,816` bytes). Zero clippy warnings on `oo-ui-wasm` (`wasm32-unknown-unknown`) and all 11 native workspace crates; mirrored to `C:\my_programs\OpenOutlookRust\openoutlook-desktop.exe`.

**Phase 4.4B — Core 3-Pane Mail Shell Migrated to `oo-ui-wasm` (100% Rust-WASM UI Complete!) (`v0.1.26`, `Rev 51`, 2026-12-09):**
- Migrated the entire remaining Core 3-Pane Classic Outlook Mail Shell (`apps/desktop/frontend/main.js`, 4,076 lines + `apps/desktop/frontend/email-links.js`, 46 lines — **both deleted!**) into 8 modular pure-Rust WASM files under `apps/desktop/ui-wasm/src/mail_shell/`:
  - [mail_shell/state.rs](apps/desktop/ui-wasm/src/mail_shell/state.rs) (`1,429` lines): `AppShellState` (`ShellCtx`), DTOs, Office Light/Dark theme, Reading Pane zoom (`50%–200%`), resizable split panes, floating popup/context menus, classic ribbon/Backstage/module switching.
  - [mail_shell/drag.rs](apps/desktop/ui-wasm/src/mail_shell/drag.rs) (`828` lines): Shift-drag range selection with auto-scroll, left/Ctrl/right-drag message Move/Copy pointer DnD, folder drag-to-reorder, and store root drag-to-reorder.
  - [mail_shell/tree.rs](apps/desktop/ui-wasm/src/mail_shell/tree.rs) (`1,207` lines): Multi-account + pinned PST folder tree, collapse persistence, automatic Inbox/Junk spam check, and folder CRUD prompts.
  - [mail_shell/columns.rs](apps/desktop/ui-wasm/src/mail_shell/columns.rs) (`589` lines): Message-list column resize (header dividers), drag-to-reorder, right-click reset and the **Field Chooser** dialog (show/hide columns); writes one generated `<style id="oo-col-layout">` (grid tracks + CSS `order`) so rows are never rebuilt; saved as `list_columns` / `list_column_widths` in `UiState`.
  - [mail_shell/list.rs](apps/desktop/ui-wasm/src/mail_shell/list.rs) (`1,249` lines): Grouped message list (Single-Line Grid & Compact 2-Line), column sort, All/Unread/Flagged filter tabs, Ctrl/Shift multi-select (plain click selects only the clicked row), spam infobar, Load More footer, and Search execution.
  - [mail_shell/reader.rs](apps/desktop/ui-wasm/src/mail_shell/reader.rs) (`1,166` lines): Sandboxed Reading Pane (`sandbox="allow-same-origin"`), mark-as-read timer & selection-change rules, attachment Save/Open, EML export, Popout Reader launch, Message/Folder Properties, PST Integrity Report, and About OpenOutlook modals.
  - [mail_shell/actions.rs](apps/desktop/ui-wasm/src/mail_shell/actions.rs) (`1,283` lines): Move/Copy transfer, Delete (incl. confirmed permanent delete), Archive, Read/Unread, Flag, Junk/Not-Junk, Scan, Compose launcher, PST mounting, OAuth sign-in, Account Sync, Backstage Accounts view, and OS Secret Store probe.
  - [mail_shell/events.rs](apps/desktop/ui-wasm/src/mail_shell/events.rs) (`2,719` lines): All Ribbon/QAT/Reading-Pane/Backstage DOM listeners, pure-Rust `#reader-frame` link bridge (`tauri::wire_email_frame_links_dyn`), the classic Outlook keyboard map (`handle_outlook_shortcut` for global and mail keys, then the list keys `Esc`, `Ctrl+Shift+V`, `Ctrl+R/Q/U/A`, `Del`, `↑`/`↓` + Shift range, `Space` single-key reading), all 11 Tauri backend event listeners, and `boot_app`.
  - [mail_shell/mod.rs](apps/desktop/ui-wasm/src/mail_shell/mod.rs) (`501` lines): `mount_mail_shell()` entrypoint and complete `window.OO` interop bridge (returning `Promise` via `future_to_promise` for async calls from `main_dialogs`, `calendar`, and `people`).
- Updated `apps/desktop/frontend/wasm/boot-main-views.js` (7 lines) to mount `mount_mail_shell()`, `mount_calendar()`, `mount_people()`, and `mount_main_dialogs()`; removed `<script src="email-links.js">` and `<script src="main.js">` from `index.html`.
- **JS → Rust Migration Milestone:** Handwritten JS across the entire 4-window frontend dropped from **`10,686` lines (`401.2 KB`)** → **`13` lines (`491 bytes`)** (**`-10,673` lines / `-99.9%`** — only the 4 tiny ES module `boot-*.js` loaders remain!). WebView2 / WebKitGTK remains the HTML email render and WYSIWYG compose engine.
- **Headless E2E Verification (`14/14` PASS, 0 console/WASM errors):** Expanded `scripts/headless-tests/suite-main.js` with full Mail Shell E2E tests (Unread/All filter tabs, Compact/Grid density toggle, Search + clear, Plain Text toggle, Reading Pane zoom, Light/Dark theme, About modal, and PST Integrity report). The harness immediately caught and let us fix a Leptos `any_spawner` startup-ordering issue (switched `mail_shell/*` to `wasm_bindgen_futures::spawn_local`) and an instant Backstage Info header sync polish.
- **Full-Stack Daily-Driver Automated Test Suite (`scripts/test-daily-driver.ps1`):** Added a unified two-layer daily-driver E2E harness exercising OpenOutlookRust end-to-end without touching real accounts or PSTs:
  - **Layer 1 (`apps/desktop/src-tauri/tests/daily_driver_e2e.rs`, 6/6 PASS in 0.32s):** Isolated `TempDir` tests driving real `openpst-rs` Unicode-512 `.pst` creation/nested-folder CRUD/read-only safety/`opst_check`+`opst_verify`, live loopback HTTP Mock Microsoft Graph v1.0 & Google Gmail v1 servers with real `GraphClient` + `GmailClient` + `AccountMirror` (PST + SQLite WAL), compose/send/receive/reply/forward/self-send/drafts, 4-store simultaneous cross-PST Copy/Move/Delete + `$batch` outbox push + tombstone non-resurrection, `oo-html` reading-pane security/phishing/dark-mode, 20-rule `oo-junk` cleaner + `.txt` round-trip, accent-folded PST search, live Calendar/Reminders/Contacts CRUD + Contact Photo upload, and atomic config persistence.
  - **Layer 2 (`scripts/test-frontend-headless.ps1`, 18/18 PASS across 5 suites):** Real headless Microsoft Edge driving our compiled 100% Rust-WASM UI across `index.html`, `compose.html` (New + Forward mode with preserved attachments & remote image proxy), `reader.html` (Download Pictures, Reply/Reply All/Forward, Export EML, Delete), and `reminders.html` (Open Item, Snooze, Dismiss), including stateful PST creation, nested folder creation, cross-store Copy/Move, Junk Cleaner infobar triage, `F9` sync, Calendar event creation, and Contact creation + Photo upload.
- **Benchmarks & Build Verification:** Combined `oo_ui_wasm_bg.wasm` (all 4 windows / 100% of UI) is `2,118,783` bytes (`2.02 MB` raw); adding the entire 4,076-line Mail Shell grew brotli-embedded `openoutlook-desktop.exe` by only **`+84 KB`** (`25,058,816` → `25,144,832` bytes; **`+539 KB` / `+2.2%` total** across all 4 windows compared to pure-JS `v0.1.21`). Zero clippy warnings on `oo-ui-wasm` (`wasm32-unknown-unknown`) and all 11 native workspace crates; release `openoutlook-desktop.exe` built and mirrored to `C:\my_programs\OpenOutlookRust\openoutlook-desktop.exe`.

**Test-Suite Hardening & Move/Copy Shortcut Fix (`v0.1.27`, `Rev 52`, 2026-12-09):**
- **Fix:** `Ctrl+Shift+V` and ribbon **Move → Move to Other Folder… / Copy to Folder…** silently did nothing: `mail_shell/events.rs::open_move_copy_modal` passed a JS `Map` (`serde_wasm_bindgen::to_value` on a `json!` value) that `OpenMoveCopyArgs` could not deserialize. Now uses `tauri::to_json_js` (plain object).
- **Strict headless mock:** unmocked Tauri commands fail the run; added the 26 missing command mocks; boot-time and late async errors are reported; per-test progress streams to the runner (`-SuiteTimeoutSec`, default 120 s).
- **Mock contract drift fixed** (`get_oauth_config_status`, `check_recipient_names`, `read_message`, `compute_neighbor_selection`).
- **Suites rewritten** to open dialogs via ribbon/Backstage/keyboard, assert only on new IPC calls plus the visible outcome, with no fixed sleeps: **Layer 2 now `22/22` PASS** (Options Cancel/reopen, Reply All, `Ctrl+Q`/`Ctrl+U`, Flag, `Delete` + neighbour selection, Zoom out, `F9` = Send/Receive All, Select Names OK, send/delete close their windows, reminders empty state). See [TEST_GAP_ANALYSIS.md](TEST_GAP_ANALYSIS.md) for the remaining gaps.

**Outlook Keyboard Map (`v0.1.28`, `Rev 53`, 2026-12-09):**
- **Main window:** `Ctrl+Shift+R` Reply All (was a plain Reply), `Ctrl+F` Forward (search moved to `Ctrl+E` / `F3`), `Enter` / `Ctrl+O` open in window, `Ctrl+P` print, `F12` Save As .eml, `Ctrl+D` delete, `Shift+Delete` permanent delete after a confirmation, `Backspace` archive, `Insert` toggle flag, `Ctrl+Alt+J` junk / `Ctrl+Alt+Shift+J` not junk, `Ctrl+Shift+Y` Copy to Folder, `Ctrl+Shift+I` Inbox, `Ctrl+Y` go to folder, `Ctrl+Shift+E` new folder, `F2` rename folder, `Ctrl+=` / `Ctrl+-` / `Ctrl+0` reading-pane zoom, `Home` / `End`, `Shift+F9` sync the active account, `Ctrl+M` = `F9`, `Ctrl+1/2/3` Mail/Calendar/People, `Ctrl+Shift+M/A/Q/C` new message/appointment/meeting/contact, `Ctrl+Shift+B` People.
- **Fix:** list keys (`Delete`, arrows, `Ctrl+R`, `Ctrl+Q`…) no longer act on the hidden mail selection while Calendar or People is shown.
- **Popout reader:** `Ctrl+R`, `Ctrl+Shift+R`, `Ctrl+F`, `Delete` / `Ctrl+D`, `F12`, `Ctrl+P`. **Compose:** `Alt+S` send, `Ctrl+Shift+B` Select Names, `Ctrl+Shift+>` / `<` font size.
- **Tests:** new `suite-shortcuts.js` (12 tests) presses each key and checks the IPC and visible result; reader and compose suites gained key tests. **Layer 2 now `36/36` PASS.**

**Junk selection fix (`v0.1.29`, `Rev 54`, 2026-12-09):**
- **Fix:** a plain click now selects only the clicked message. Before, the Junk Cleaner's flagged messages stayed ticked, so Not Junk, Delete or Move on a legitimate message in Junk Email (ribbon or key) also moved the flagged spam.
- Flagged messages stay highlighted, and the spam bar's buttons (Not Junk / Move to Junk, Delete, Block & Delete) still act on all of them when nothing is ticked. The bar's text says "highlighted" instead of "ticked" in that case.
- Junk / Not Junk now forgets only the messages it moved, so the rest stay flagged.
- **Tests:** `suite-shortcuts.js` checks that Not Junk sends only the clicked message and the two spam messages stay; `suite-main.js` checks that a click unticks the flagged rows and the bar's Delete still removes both.

**About / version details and column layout (`v0.1.30`, `Rev 55`, 2026-12-09):**
- **Fix:** Help → About showed `Version 0.1.1 (Rev 1)` with every row blank, and File → Office Account had no version line. On Windows `get_env_info` sends `xdg_session_type: null`; the UI DTOs declared it as `#[serde(default)] String`, which rejects `null`, so the whole reply failed to parse. New `tauri::null_as_default` helper on those fields.
- **Same bug class fixed:** Message Properties failed for a message with no sent time (drafts), and Clean Junk Now failed when any junk message had no received time (`sent_iso` / `received_iso` are `Option<String>` in the backend).
- **New: message-list columns** can be resized (drag the divider at a header's right edge; double-click it for the default width) and reordered (drag a header). Right-click the header for Reset Columns / Widths / Order. Saved in `openoutlook-rust-ui-state.json` (`list_columns`, `list_column_widths`). The JS UI never had this; columns were fixed CSS widths before.
- **Tests:** the mock's `get_env_info`, `get_message_properties` and `preview_clean_junk` now send the backend's real `null`s; the About test checks every row; new Message Properties and column tests (resize, reorder with rows following, click still sorts, reset). Run against the previous UI build these tests fail on About, Office Account, Clean Junk Now and the columns. Layer 2: `37/37`.

**Field Chooser (`v0.1.31`, `Rev 56`, 2026-12-09):**
- **View → Field Chooser** (or right-click the column header → *Field Chooser…*) shows or hides message-list columns. New columns: **To**, **Cc**, **Sent**, **Importance** (red `!` high, blue `↓` low), **Conversation** and **Message Class**. From, Received and Size can be hidden; Subject is always shown; In Folder stays automatic in search results. Right-clicking a header also offers *Remove "X" Column*. Reset restores the default set.
- The data was already read from the PST contents table (`openpst_rs::MsgRow`): `commands/ui.rs::CachedMessageRow` now passes `to`, `cc`, `importance`, `topic`, `message_class`; `oo_domain::message_view` sorts by all six and returns `sent_text`. Search hits carry only `to` (the engine's `SearchHit` has no Cc / importance / topic / class).
- Every row builds all cells; `mail_shell/columns.rs` hides unchosen ones in the same generated style as the column order and widths, so toggling a field never re-renders. Saved as `list_visible_columns` in `UiState` (empty = default set).
- **Tests:** oo-domain unit tests for the new sorts, `sent_text` and the visible-columns rules; a new `suite-main.js` test opens the chooser from the View ribbon, adds To / Sent / Importance and removes Size, checks the cells and header alignment, sorts by Importance both ways, removes a column from the header menu, closes with Esc and resets. Layer 2: `38/38`.

**Junk rules from a real Junk folder (`v0.1.32`, `Rev 57`, 2026-12-09):**
- **Why:** none of the 26 messages in the user's Hotmail Junk Email folder tripped a Junk Cleaner rule. They passed SPF / DKIM / DMARC / compauth, were addressed only to the user, and had bulk rating `BCL 4` (the Bulk rule started at 5). 25 of 26 carried Microsoft's own spam verdict, `X-MS-Exchange-Organization-SCL: 6`.
- **New rule `SpamScore`** ("Microsoft rated as spam (SCL)"): SCL ≥ 5 from `X-MS-Exchange-Organization-SCL`, else the `SCL:` field of `X-Forefront-Antispam-Report`; `-1` (trusted) never matches. On by default in both the Junk and Inbox rule sets; older saved configs without the field get it on. On a read-only copy of that PST it flags 25 of 26 Junk messages and none of 22 Inbox messages.
- **Bulk cutoff picker:** File → Junk & Security now picks the `BCL ≥` level from a 1–9 list with plain-language labels (it was a number box). At 4 it catches 23 of 26 of those messages, but also 2 real Inbox messages (a hotel booking, a settlement notice), so the default stays 5.
- **Message right-click → Junk: Add Junk Keyword…** (`mail_shell/junk_keyword.rs`): prefilled with the sender's display name, address and `@domain`, one per line (no `@domain` for shared webmail like gmail.com; checked rows each add their sender). Add calls the new `commands::junk::add_junk_keywords`, which skips blanks and duplicates, saves `openoutlook-rust-junk-keywords.json`, and clears the 30-second spam-check cache.
- **Tests:** `oo-junk` unit tests for `SpamScore`, the bulk cutoff and `add_new_phrases`; ui-wasm unit tests for the keyword suggestions; `suite-main.js` checks 20 rules, the picker saving `bulk_level`, and the Add Junk Keyword dialog. Layer 2: `39/39`.

**Arrow-key list scrolling (`v0.1.33`, `Rev 58`, 2026-12-09):**
- **Fix:** moving through the message list with `↑` / `↓` (and `Home` / `End`) put the selected message at the top of the list on every key press, so the newest mail scrolled out of sight. Both call sites in `mail_shell/events.rs` used `Element::scroll_into_view()`, which aligns to the top. The new `mail_shell/state.rs::scroll_row_into_view` uses `block: "nearest"`: no scroll while the row is visible, and only as far as needed when it is not, as in Outlook.
- **Tests:** a new `suite-shortcuts.js` test shrinks the list to two rows, presses `↓` twice, and checks the list does not scroll for the visible row and leaves the third row at the bottom. Layer 2: `40/40`.

**Reading-pane links (`v0.1.34`, `Rev 59`, 2026-12-09):**
- **Fix:** clicking a link in an email did nothing, in the reading pane and the popout reader. Broken since `v0.1.26` (Rev 51), the move of the mail shell to Rust. `tauri.rs::wire_email_frame_links_dyn` found the clicked `<a>` with `target.dyn_ref::<Node>()` / `dyn_ref::<Element>()`; wasm-bindgen's `dyn_ref` is an `instanceof` test against the main window's classes, and nodes of the sandboxed iframe's document belong to the iframe's own window, so it was always false and the click was dropped. Now cast with `unchecked_ref` and checked with `node_type()` (the same fix for the link tooltips, which were never set either).
- **Why the tests missed it:** no test clicked a link. The mock answered `open_external_url` but no mock message had a link. Now the Rust 1.90 mock message has an `https:` link with nested text and a `mailto:` link under the backend's real CSP head, and `suite-main.js` clicks both. Layer 2: `41/41`.
- Checked with the user's own mailbox (read-only copy): the sanitizer keeps all 8 links of the reported message, so the sanitizer was not the cause.

**Links wrapped across lines (`v0.1.35`, `Rev 60`, 2026-12-10):**
- **Fix:** a Taj Hotels message kept only 1 of its 23 links. The mailer breaks its long tracking links across lines inside the `href` (`…&ul=` CR LF `AV0A…`). Browsers drop ASCII tab / LF / CR anywhere in a URL (WHATWG URL parsing), but `oo_html::try_parse_link` rejected any control character, so the sanitizer removed the link. It now drops tab / LF / CR first, then refuses any other control character as before. The fix is in the sanitizer, so it covers the reading pane, the popout reader and the phishing checks.
- On a read-only copy of the user's mailbox the newest 13 Inbox messages now keep every link except `tel:` phone links (one each in the Taj and U.S. Bank mail), which the link allow-list (`http`, `https`, `mailto`) leaves out by design.

**Next steps:**
1. Not yet tried by hand in the running app with the user's own PSTs (open, read, move/copy, repair).
2. Check the headless mock against the real Tauri commands (TEST_GAP_ANALYSIS step 3): `v0.1.30` showed the mock can hide a reply-shape bug (a `null` the UI could not parse).
3. Add a link click to the popout reader suite (it shares `wire_email_frame_links_dyn`, but only the main reading pane is tested) and check links in Compose.
4. Junk rules suggested from the real Junk folder but not built yet: one domain sending under 3+ display names, a Subject keyword list, and more insurer / lender brands for Impersonation (checking the subject too).
5. Optional: import messages over 25 MB into Hotmail by recreating them with Graph upload sessions (attachments up to 150 MB) instead of raw MIME import.
6. Phase F (below).

---

## 5. Remaining Roadmap (What to Build Next)

1. **Phase F — Power-User Polish & Installers** *(Next recommended phase!)*
   - Configurable keyboard shortcuts (`openoutlook-rust-shortcuts.json`).
   - Persistent 2 MB rotating `openoutlook-rust.log` + **View Log** window.
   - Responsive ribbon collapse, window geometry restore, and Windows 11 MSI/NSIS installer packaging.

---

## 6. Non-Negotiable Safety & Configuration Invariants

- **Config file isolation:** Only ever write `openoutlook-rust-*.json` / `openoutlook-rust-*.log` in `~/.config/OpenOutlook/`. Never write to original OpenOutlook's `settings.json`, `options.json`, `junk-lists.json`, `junk-keywords.json`, or `junk-cleaner.json` (read-only import only).
- **PST safety:** User `.pst`/`.ost` files always open **Read-Only by default**. Editing requires explicit opt-in via **Account Settings → Data Files → Settings → Allow Editing** (Unicode-512 `.pst` only; `.ost` and ANSI PST stay strictly read-only).
- **Secrets hygiene:** OAuth tokens stay exclusively in the OS Credential Store (`oo7` Linux Secret Service / Windows Credential Manager). Never commit `openoutlook-oauth.json`, tokens, logs, or real PSTs.
- **Permanent install path:** Every build automatically installs over the top into `~/.local/bin/openoutlook-desktop` + `~/.local/share/applications/openoutlook-rust.desktop` via `scripts/install-linux-user.sh`.
