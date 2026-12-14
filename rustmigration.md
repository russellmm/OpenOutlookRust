# OpenOutlookRust — JavaScript to Rust Migration Plan

This document tracks the systematic migration of business logic, state management, formatting, layout math, and HTML/payload processing from the vanilla JavaScript frontend (`apps/desktop/frontend/*.js`) into pure, unit-tested Rust workspace crates (`oo-domain`, `oo-html`, `oo-junk`) and modular Tauri command modules (`apps/desktop/src-tauri/src/commands/`).

---

## Frontend Inventory & Progress (v0.1.43 / Rev 68 — MIGRATION COMPLETE!)

| File | Baseline Lines (KB) | Current Lines (KB) | Delta | Status |
|---|---:|---:|---:|---|
| `apps/desktop/frontend/main.js` *(deleted)* | 6,503 (253.7 KB) | 7 (0.21 KB) (`boot-main-views.js` shared) | -6,496 (-99.9%) | **100% Migrated to Rust-WASM (`ui-wasm/src/mail_shell/*.rs` + `main_dialogs/*.rs`)** |
| `apps/desktop/frontend/compose.js` *(deleted)* | 1,859 (62.2 KB) | 2 (0.09 KB) (`boot-compose.js`) | -1,857 (-99.9%) | **Migrated to Leptos 0.7 Rust-WASM (`ui-wasm/src/{compose,compose_dom}.rs`)** |
| `apps/desktop/frontend/calendar.js` *(deleted)* | 1,079 (40.3 KB) | 0 (`boot-main-views.js` shared) | -1,079 (-100%) | **Migrated to Leptos 0.7 Rust-WASM (`ui-wasm/src/calendar.rs`)** |
| `apps/desktop/frontend/people.js` *(deleted)* | 751 (28.1 KB) | 0 (`boot-main-views.js` shared) | -751 (-100%) | **Migrated to Leptos 0.7 Rust-WASM (`ui-wasm/src/people.rs`)** |
| `apps/desktop/frontend/reminders.js` *(deleted)* | 231 (7.0 KB) | 2 (0.09 KB) (`boot-reminders.js`) | -229 (-99.1%) | **Migrated to Leptos 0.7 Rust-WASM (`ui-wasm/src/reminders.rs`)** |
| `apps/desktop/frontend/reader.js` *(deleted)* | 217 (8.0 KB) | 2 (0.09 KB) (`boot-reader.js`) | -215 (-99.1%) | **Migrated to Leptos 0.7 Rust-WASM (`ui-wasm/src/reader.rs`)** |
| `apps/desktop/frontend/email-links.js` *(deleted)* | 46 (1.9 KB) | 0 (pure Rust `tauri::wire_email_frame_links_dyn`) | -46 (-100%) | **Migrated to Rust-WASM (`ui-wasm/src/tauri.rs`)** |
| **Total (handwritten JS)** | **10,686 (401.2 KB)** | **13 (0.49 KB)** | **-10,673 (-400.7 KB)** | **ALL PHASES (1–3 + 4.1–4.4B) COMPLETE — 99.9% of handwritten JS eliminated!** |

### Backend Module Split (`apps/desktop/src-tauri/src/`)

`main.rs` was reduced from **8,233 lines → 1,430 lines (-82.6%)**, split into 9 feature modules under `apps/desktop/src-tauri/src/commands/`:

| Module | Lines | Scope |
|---|---:|---|
| `main.rs` | 1,430 | `AppState`, `StoreRegistry`, `ImageCache`, `RenderedMessageCache`, async `oo-img` URI scheme, tray/window bootstrap & `generate_handler!` |
| `commands/mail.rs` | 2,408 | Non-blocking mail reading & caching, folder tree CRUD, search, async message state, delete/move/transfer, EML & attachments |
| `commands/compose.rs` | 1,494 | Compose window, draft/reply/forward loading, recipient directory/Check Names, send/save draft |
| `commands/junk.rs` | 1,062 | 20-rule Junk Cleaner (+ `add_junk_keywords`), Safe/Blocked lists, Trust Center, chunked inbox spam check, Clean Junk Now |
| `commands/accounts.rs` | 1,023 | Accounts, OAuth config/sign-in, store mounting/reordering, PST data files & repair |
| `commands/ui.rs` | 736 | Rust UI state, cached message arrangement, calendar/contacts view models, compose/junk UI helpers |
| `commands/scheduler.rs` | 471 | Background outbox push, periodic sync & chunked `spawn_blocking` junk maintenance |
| `commands/calendar.rs` | 447 | Graph calendars/events CRUD, reminders polling, dismiss/snooze |
| `commands/settings.rs` | 235 | Env info, AppSettings/OutlookOptions, legacy import, GPU info, external URLs, secret probe |
| `commands/people.rs` | 198 | Graph contact folders, contacts CRUD & photo lookup |

Prior migration completed before this plan:
- `crates/oo-domain/src/message_view.rs`: Message-list filtering, sorting, Outlook date grouping, `M/D/YYYY h:mm AM` date formatting, search `"In Folder"` location formatting, and folder-tree sibling ordering.

---

## Guiding Principles

1. **Pure logic in workspace crates:** Keep all business logic, math, formatting, and parsing in `oo-domain`, `oo-html`, and `oo-junk` with unit tests—never depend on Tauri types inside those crates.
2. **Modular Tauri command layer:** Commands in `apps/desktop/src-tauri/src/commands/` translate cleanly between `AppState` / stores and crate functions.
3. **Zero IPC bloat:** Avoid round-tripping large datasets (such as the full message list or individual photo requests) across the JS↔Rust bridge when Rust already owns the data.
4. **Preserve the lean Tauri architecture:** Keep zero bundler/Node dependencies, the ~7.4 MB native binary footprint, WebView2/WebKitGTK HTML email rendering, and `styles.css`.
5. **Strict verification:** `cargo test` and `cargo clippy --workspace --all-targets -- -D warnings` must pass with zero warnings after every phase.

---

## Migration Roadmap & Status

### Phase 1 — Immediate Wins (Eliminate Duplication & Wasteful IPC)

- [x] **1.1 Shared display & formatting helpers (`oo-domain::display`)**
  - Implemented `crates/oo-domain/src/display.rs` (`format_bytes`, `format_bytes_exact`, `avatar_initials`, `avatar_color`, `format_from_display`, `parse_iso_datetime`, `format_short_time`, `format_reader_date`, `format_reminder_due_in`, `format_reminder_range`).
  - Enriched `RenderedMessage` (`from_display`, `avatar_initials`, `avatar_color`, `formatted_date`, `attachment_size_texts`), `ArrangedItem` (`size_text`), and added `get_reminders_view` (`ReminderViewItem`).
  - Removed duplicated formatting/duration code from `reader.js`, `reminders.js`, `compose.js`, `people.js`, and `main.js`.
- [x] **1.2 Consolidate `localStorage` UI state into Rust (`oo-domain::ui_state`)**
  - Implemented `crates/oo-domain/src/ui_state.rs` persisted atomically to `openoutlook-rust-ui-state.json` with clamping/sanitization (`UiState`, `UiStatePatch`).
  - Exposed `get_ui_state` and `update_ui_state` (broadcasts `"ui-state-updated"` across all windows).
  - Removed **all** `localStorage` usage from `main.js`, `compose.js`, `calendar.js`, `people.js`, `reader.js`, and `reminders.js`.
- [x] **1.3 Wire `compose.js` recipient matching & Select Names to existing `oo-domain::recipients`**
  - Added `RecipientDisplayEntry`, `current_recipient_token`, `accept_recipient_token`, `append_recipient_addresses`, `replace_recipient_token`, `suggest_for_field_input`, and `filter_recipients_for_book` in `crates/oo-domain/src/recipients.rs` (preserving quoted commas like `"Petri, Bryan" <b@x.com>`).
  - Exposed `suggest_recipient_input`, `filter_recipient_book`, and `edit_recipient_field` in `commands/ui.rs`.
  - Deleted duplicated JS `splitTokens`, `extractEmailOnly`, `entryWords`, `matchesRecipient`, `suggestRecipientsLocal`, `initialsFor`, and `avatarColorFor` in `compose.js`.
- [x] **1.4 Server-side active message list cache & single-pass arrange**
  - Added `ActiveMessageCache` in `AppState` (`commands/ui.rs`).
  - Added `get_arranged_messages`, `search_arranged_messages`, `rearrange_active_messages`, `update_cached_message_state`, and `compute_neighbor_selection`—eliminating the full-list JS→Rust round-trip on every folder load, search, sort, and filter.
  - Added `compute_neighbor_after_removal` and `junk_folder_role` (via `FolderRole::infer_from_name`) to `oo-domain::message_view`.
  - Moved the 30-second per-folder `lastSpamCheckAt` throttle into `run_inbox_spam_check` in Rust.

### Phase 2 — Module Migrations (Calendar, People, Compose HTML/CID, Junk Lists)

- [x] **2.1 Calendar layout & date engine (`calendar.js` → `oo-domain::calendar_view`)**
  - Implemented `crates/oo-domain/src/calendar_view.rs` using `chrono` (`visible_days`, `step_calendar_range`, `fetch_range_iso`, `format_heading`, `parse_work_hours`, `layout_timed_events` greedy overlap clustering, `build_calendar_view_local`, `normalize_calendar_form_local`, `format_event_for_editor_local`).
  - Exposed `compute_calendar_view`, `step_calendar_view_dates`, `shift_calendar_mini_month`, `iso_to_calendar_date_key`, `format_calendar_event_for_editor`, and `save_calendar_event_form`.
  - Rewrote `calendar.js` as a thin DOM painter (-277 lines).
- [x] **2.2 People filtering, sorting, A–Z jump & Rust photo cache (`people.js` → `oo-domain::contacts_view` + `src-tauri`)**
  - Implemented `crates/oo-domain/src/contacts_view.rs` (`arrange_contacts` with `openpst-text::fold_str` accent/case folding and precomputed A–Z jump map).
  - Exposed `arrange_contacts_view` and `fetch_contact_photos_batch` (bounded `tokio::sync::Semaphore(4)` concurrency backed by Rust `AppState::contact_photos`).
  - Rewrote `people.js` to drop JS filtering/sorting/worker-pool logic (-82 lines).
- [x] **2.3 Compose HTML/plain-text, CID extraction & pre-send validation (`compose.js` → `oo-html`)**
  - Implemented `crates/oo-html/src/compose.rs` using `kuchikiki` (`prepare_outgoing_compose_html`, `html_to_plain_text`, `plain_text_to_compose_html`, `build_signature_html`, `build_table_html`, `mentions_missing_attachment`).
  - Updated `save_compose_draft` and `send_compose_message` to extract inline `data:image/...` URIs into `cid:` attachments, normalize `<p style="margin:0;">`, and derive plain text automatically in Rust before enforcing `MAXIMUM_HTML_LENGTH`.
  - Exposed `convert_compose_body`, `build_compose_signature_html`, `build_compose_table_html`, and `preflight_compose_send`.
- [x] **2.4 Junk Options working-list normalization (`main.js` → `oo-junk`)**
  - Added `JunkLists::add_entry_for_tab`, `remove_entries_for_tab`, and `entries_for_tab` to `crates/oo-junk/src/lists.rs`.
  - Exposed `mutate_junk_options_list` and replaced JS list normalization & mutual-exclusion code in `main.js`.

### Phase 3 — Structural Cleanups & Future UI-Layer Options

- [x] **3.1 Split `apps/desktop/src-tauri/src/main.rs` into feature command modules**
  - Split `main.rs` (8,233 → 1,204 lines) into `commands/{accounts,calendar,compose,junk,mail,people,scheduler,settings,ui}.rs` with `commands/mod.rs` and grouped `tauri::generate_handler![]`.
- [x] **3.2 Declarative Options form binding (`data-opt` / `data-tc-opt`)**
  - Annotated all 80 File → Options & Trust Center controls in `apps/desktop/frontend/index.html` with `data-opt` / `data-tc-opt` attributes verified 1:1 against `crates/oo-domain/src/settings.rs`.
  - Replaced 211 lines of manual field-by-field mapping in `applyOutlookOptionsToUI` / `collectOutlookOptionsFromUI` (`main.js`) with a 48-line schema-driven binder (-163 lines).
- [x] **3.3 Rust-WASM UI Pilot (`Leptos` 0.7 CSR on `reminders.html`)**
  - Built standalone crate `apps/desktop/wasm-reminders` (excluded from native workspace targets) using `leptos = { version = "0.7", features = ["csr"] }` + typed `window.__TAURI__` bindings (`src/tauri.rs`).
  - Replaced `apps/desktop/frontend/reminders.js` (186 lines) with compiled WASM output in `apps/desktop/frontend/wasm/reminders/` (`oo_reminders_wasm_bg.wasm` + auto-generated `oo_reminders_wasm.js` + 2-line `boot.js`) and added `'wasm-unsafe-eval'` to `script-src` in `tauri.conf.json` (zero `eval()`, zero inline scripts; reading-pane iframe remains sandboxed without scripts).
  - Added reproducible build helpers `scripts/build-wasm-reminders.ps1` and `scripts/build-wasm-reminders.sh`.
  - **Pilot Benchmarks:**
    - Stripped release `.wasm` size: **284,478 bytes (278 KB)** (`--remove-name-section --remove-producers-section`, 0 warnings) + `41,091` bytes generated `wasm-bindgen` glue + `51` bytes `boot.js`.
    - Net `openoutlook-desktop.exe` size impact (brotli-embedded by Tauri): **`+98,304` bytes (`+96 KB` / `+0.40%`)** (`24,592,896` → `24,691,200` bytes).
    - Cold WASM release build: `2m 07s`; **true incremental release rebuild (`opt-level = "z"`, full LTO): `3.18s`**.
    - **Not recommended:** Replacing Tauri WebView with a pure native Rust GUI (`iced`/`egui`/`gpui`), because rich HTML email rendering and WYSIWYG HTML compose still require a real browser engine (`wry`/WebView2/WebKitGTK).

### Phase 4 — Shared Rust-WASM UI Migration (`apps/desktop/ui-wasm`)

- [x] **4.1 Consolidate into shared `oo-ui-wasm` crate + migrate `reader.html` & `people.js`**
  - Upgraded `apps/desktop/wasm-reminders` into a single shared Leptos 0.7 CSR crate (`apps/desktop/ui-wasm`) exporting `mount_reminders()`, `mount_reader()`, and `mount_people()` from one `.wasm` binary (`apps/desktop/frontend/wasm/oo_ui_wasm_bg.wasm`), with unified build scripts `scripts/build-wasm-ui.{ps1,sh}`.
  - Deleted `apps/desktop/frontend/reader.js` (208 lines) and `apps/desktop/frontend/people.js` (669 lines), plus replaced `email-links.js` inside `reader.html` with pure Rust `tauri::wire_email_frame_links`.
  - **Benchmarks:** Combined `.wasm` for all 3 modules is `700,816` bytes (`684 KB` raw) + `53,127` bytes generated glue; adding **both Reader and People** grew the brotli-embedded `openoutlook-desktop.exe` by only **`+68 KB`** (`24,750,592` → `24,820,224` bytes).
- [x] **4.2 Migrate Calendar workspace (`calendar.js`, 802 lines) into `oo-ui-wasm`**
  - Implemented `apps/desktop/ui-wasm/src/calendar.rs`, wired `index.html` to a single `wasm/boot-main-views.js` mounting both Calendar and People once, deleted `calendar.js` and `boot-people.js`, and removed 118 lines of static Calendar HTML/modal markup.
  - **Benchmarks:** Combined `oo_ui_wasm_bg.wasm` (all 4 modules: Reminders, Reader, People, Calendar) is `964,655` bytes (`942 KB` raw); adding Calendar grew the brotli-embedded `openoutlook-desktop.exe` by only **`+40 KB`** (`24,878,592` → `24,919,552` bytes).
- [x] **4.3 Migrate Compose window (`compose.js`, 1,710 lines) into `oo-ui-wasm`**
  - Implemented `apps/desktop/ui-wasm/src/compose.rs` (2,973 lines) + `apps/desktop/ui-wasm/src/compose_dom.rs` (412 lines) with pure Rust-WASM `contenteditable` helpers (including partial-selection preservation on font resize), Leptos reactive islands (attachments bar, recipient autocomplete popup, Select Names list, Check Names modal, inline image resizer overlay), and 2-line `wasm/boot-compose.js`; deleted `apps/desktop/frontend/compose.js`.
  - **Benchmarks:** Combined `oo_ui_wasm_bg.wasm` (all 5 modules: Reminders, Reader, People, Calendar, Compose) is `1,270,734` bytes (`1,241 KB` raw); adding Compose grew the brotli-embedded `openoutlook-desktop.exe` by only **`+68 KB`** (`24,919,552` → `24,989,184` bytes).
- [x] **4.4A Migrate Main Window Dialogs & Backstage pages (`main.js` lines 3978–6285, -2,209 net lines) into `oo-ui-wasm`**
  - Implemented `apps/desktop/ui-wasm/src/main_dialogs/{mod,movecopy,junk,accounts,options}.rs` covering draggable modals, Move/Copy Items, 5-tab Junk Options, Clean Junk Now, Backstage Junk/Inbox Cleaner & 19 rules, Backstage Info/Save/Print/Office Account, 4-tab Account Settings + Data File Settings/Repair, and File → Options + Trust Center + Reading Pane/Editor Options/Signatures sub-dialogs; wired via `mount_main_dialogs()` in `wasm/boot-main-views.js`.
  - **Benchmarks:** Combined `oo_ui_wasm_bg.wasm` is `1,612,234` bytes (`1,574 KB` raw); adding all 4 dialog & Backstage suites grew `openoutlook-desktop.exe` by only **`+68 KB`** (`24,989,184` → `25,058,816` bytes).
- [x] **4.4B Migrate Core 3-Pane Mail Shell (`main.js`, 4,076 lines + `email-links.js`, 46 lines) into `oo-ui-wasm` & delete `main.js` + `email-links.js`**
  - Implemented 8 modular Rust-WASM files under `apps/desktop/ui-wasm/src/mail_shell/{mod,state,drag,tree,list,reader,actions,events}.rs` (9,876 lines total) plus `tauri::wire_email_frame_links_dyn` and `copy_text_to_clipboard` in `tauri.rs`.
  - Updated `apps/desktop/frontend/wasm/boot-main-views.js` (7 lines) to mount `mount_mail_shell()`, `mount_calendar()`, `mount_people()`, and `mount_main_dialogs()`; removed `<script src="email-links.js">` and `<script src="main.js">` from `index.html`; deleted `main.js` and `email-links.js`.
  - **Benchmarks:** Combined `oo_ui_wasm_bg.wasm` (all 4 windows / 100% of UI) is `2,118,783` bytes (`2.02 MB` raw); adding the entire 4,076-line Mail Shell grew brotli-embedded `openoutlook-desktop.exe` by only **`+84 KB`** (`25,058,816` → `25,144,832` bytes; **`+539 KB` / `+2.2%` total** vs pure-JS `v0.1.21`). Verified **14/14 PASS** in headless Edge E2E suite (`scripts/test-frontend-headless.ps1`) with 0 console/WASM errors.

---

## Progress Log

- **2026-12-08 — Phases 1 & 2 landed:**
  - Added 4 new Rust modules in `oo-domain` (`display.rs`, `ui_state.rs`, `calendar_view.rs`, `contacts_view.rs`), 1 new module in `oo-html` (`compose.rs`), tab mutators in `oo-junk` (`lists.rs`), and 24 new Tauri commands in `commands/ui.rs`.
  - Migrated `main.js`, `compose.js`, `calendar.js`, `people.js`, `reader.js`, and `reminders.js` (-650 lines / -25.6 KB of JS; zero `localStorage` calls remaining).
- **2026-12-08 — Phase 3 (3.1 & 3.2) landed:**
  - Split `apps/desktop/src-tauri/src/main.rs` (8,233 → 1,204 lines) into 9 feature command modules under `apps/desktop/src-tauri/src/commands/`.
  - Converted all 80 File → Options / Trust Center controls in `index.html` and `main.js` to declarative `data-opt` / `data-tc-opt` schema binding (-163 more lines of JS; cumulative **-813 lines / -35.1 KB** across the frontend).
  - Verified with `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings across all 11 crates), unit test suites (`oo-domain`, `oo-html`, `oo-junk`, `oo-mirror`, `openpst-rs`, `openpst-text` — 57/57 passed), and bumped version to `v0.1.20 (Rev 43)`.
  - Built optimized Windows release executable: `target/release/openoutlook-desktop.exe` (24,457,728 bytes / 23.3 MiB).
- **2026-12-08 — Reading-Pane Speed Overhaul (`v0.1.21 / Rev 44`):**
  - Added single-pass progressive sanitization (`oo_html::sanitize_email_html_progressive` + `ServedImageSlot`), upgraded `oo-img` to `register_asynchronous_uri_scheme_protocol` for non-blocking per-image streaming, and added a pooled `PublicOnlyDnsResolver` HTTP/2 client + 64 MB LRU `RemoteImageCache` in `remote_img.rs`.
  - Added epoch-invalidated `RenderedMessageCache`, moved `html_to_text`/sanitization/junk evaluation outside `state.stores`, converted `set_message_state` to `async`, added fast `openpst_rs::Pst::unread_nids` for `reconcile_tray_indicator`, chunked `run_inbox_spam_check` and periodic `scheduler.rs` junk scans, and removed the `readInFlight` click stall + O(N) DOM highlight in `main.js`.
  - Verified with `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings), unit test suites passing, and built/mirrored Windows release `openoutlook-desktop.exe` (24,592,896 bytes) to `C:\my_programs\OpenOutlookRust\openoutlook-desktop.exe`.
- **2026-12-08 — Phase 3.3 Rust-WASM Pilot (`reminders.html` → Leptos 0.7 CSR):**
  - Created `apps/desktop/wasm-reminders` (`src/lib.rs`, `src/tauri.rs`), removed `apps/desktop/frontend/reminders.js` (-186 lines; cumulative **-1,011 lines / -41.0 KB** of handwritten JS), updated `reminders.html` + `tauri.conf.json` (`'wasm-unsafe-eval'`), and added `scripts/build-wasm-reminders.{ps1,sh}`.
  - Verified `cargo clippy --target wasm32-unknown-unknown -- -D warnings` (0 warnings), `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings), and full Windows release build (`openoutlook-desktop.exe`: `24,691,200` bytes, **+96 KB** net delta).
- **2026-12-08 — Phase 4.1 Shared `oo-ui-wasm` Crate (Reminders + Reader + People) & Reminder/Junk Fixes:**
  - Fixed Reminders auto-popup (separate `popup_shown_reminder_keys` + dedicated `sync_lock`-free reminder poller) and auto-close when snoozing/dismissing the last reminder, plus fixed Junk Email cross-account Delete routing and 30s `spam_check_cache` consistency.
  - Consolidated into one shared `apps/desktop/ui-wasm` crate (`reminders.rs`, `reader.rs`, `people.rs`, `tauri.rs`), deleted `reader.js` (208 lines) and `people.js` (669 lines) (**-1,837 lines / -72.1 KB** cumulative handwritten JS removed), added `scripts/build-wasm-ui.{ps1,sh}`, passed `clippy -- -D warnings` across WASM and all 11 native crates, and built/mirrored `openoutlook-desktop.exe` (`24,820,224` bytes, **+68 KB** for Reader + People combined).
- **2026-12-08 — `v0.1.22 (Rev 45)` Sync/Forward/Contact Photo Fixes:**
  - Fixed self-sent email Inbox mirroring (`SyncDb::find_movable_by_internet_message_id` never cross-matches `SentItems` vs Inbox; unit test `self_sent_email_keeps_both_sent_and_inbox_copies`).
  - Added Reply/Forward remote `https://` image preservation (`sanitize_compose_html_for_editor` via SSRF-safe `oo-img://` proxy + `data-oo-remote-src` restore on send; unit test `compose_forward_preserves_remote_images_via_proxy_and_restores_on_send`).
  - Added Contact Photo upload (`GraphClient::upload_contact_photo`, `commands::people::upload_contact_photo`, and **📷 Photo** / **📷 Change Photo…** UI in `apps/desktop/ui-wasm/src/people.rs`).
  - Verified 0 warnings across `oo-ui-wasm` and all 11 workspace crates, 52/52 unit tests passing, and built/mirrored `openoutlook-desktop.exe` (`24,878,592` bytes).
- **2026-12-08 — Phase 4.2 Calendar Workspace Migrated to `oo-ui-wasm` (`v0.1.23 / Rev 46`):**
  - Migrated `calendar.js` (802 lines deleted) + Appointment/Meeting modal into `apps/desktop/ui-wasm/src/calendar.rs`; unified `index.html` boot into `wasm/boot-main-views.js` (5 lines); cumulative handwritten JS reduced to `8,050` lines (`300.7 KB`, **-2,636 lines / -100.5 KB**).
  - Verified 0 warnings across `oo-ui-wasm` (`wasm32-unknown-unknown`) and all 11 native workspace crates; built and mirrored `openoutlook-desktop.exe` (`24,919,552` bytes, **+40 KB** net delta for all of Calendar).
- **2026-12-08 — Phase 4.3 Compose Window Migrated to `oo-ui-wasm` + People → Meeting & Partial Font-Resize Fixes (`v0.1.24 / Rev 47–48`):**
  - Migrated `compose.js` (1,710 lines deleted) into `apps/desktop/ui-wasm/src/compose.rs` + `compose_dom.rs` + 2-line `wasm/boot-compose.js`, keeping WebView2/WebKitGTK `contenteditable` WYSIWYG editing with pure-Rust formatting, inline image resize/paste, attachments, autocomplete, Select Names, Check Names, Insert Table, Save Draft, and Send.
  - Fixed partial-word/partial-line font grow/shrink selection loss (`compose_dom::apply_font_size_pt` now re-selects the replacement `<span>` nodes, strips nested `font-size` overrides, and refreshes `saved_range`) and enabled the People **Meeting** button for contacts without an email address.
  - Cumulative handwritten JS reduced to **`6,342` lines (`243.9 KB`, `-4,344` lines / `-157.3 KB` / `-40.7%` from baseline)**.
  - Verified 0 warnings across `oo-ui-wasm` (`wasm32-unknown-unknown`) and all 11 native workspace crates; built and mirrored `openoutlook-desktop.exe` (`24,989,184` bytes, **+68 KB** net delta for all of Compose).
- **2026-12-09 — Phase 4.4A Main Window Dialogs & Backstage Pages Migrated to `oo-ui-wasm` + Headless E2E Harness (`v0.1.25 / Rev 49–50`):**
  - Migrated all 4 standalone dialog & Backstage suites (`main.js` trimmed from `6,285` → `4,076` lines, **`-2,209` net lines / `-92.5 KB`**) into `apps/desktop/ui-wasm/src/main_dialogs/{mod,movecopy,junk,accounts,options}.rs` mounted via `mount_main_dialogs()` in `wasm/boot-main-views.js`.
  - Upgraded `tauri::invoke` / `invoke_unit` to `serde_wasm_bindgen::Serializer::json_compatible()` so nested JSON settings/junk objects serialize cleanly as plain JS objects across Tauri IPC.
  - Added zero-dependency headless Microsoft Edge E2E test harness (`scripts/test-frontend-headless.ps1` + `scripts/headless-tests/*`) with dummy Microsoft/Gmail/PST accounts exercising all 4 windows (`13/13` passing in ~14s), which caught and fixed a nested `FolderNodeDto` deserialization bug in `main_dialogs/mod.rs`.
  - Cumulative handwritten JS reduced to **`4,134` lines (`153.7 KB`, `-6,552` lines / `-247.5 KB` / `-61.3%` from baseline)**.
  - Verified 0 warnings across `oo-ui-wasm` (`wasm32-unknown-unknown`) and all 11 native workspace crates; built and mirrored `openoutlook-desktop.exe` (`25,058,816` bytes, **+68 KB** net delta for all 4 dialog & Backstage suites).
- **2026-12-09 — Phase 4.4B Core 3-Pane Mail Shell Migrated to `oo-ui-wasm` (`v0.1.26 / Rev 51` — JS → Rust Migration Complete!):**
  - Migrated the entire remaining Core 3-Pane Mail Shell (`main.js`, 4,076 lines) and iframe link bridge (`email-links.js`, 46 lines) into `apps/desktop/ui-wasm/src/mail_shell/{mod,state,drag,tree,list,reader,actions,events}.rs` and `tauri::wire_email_frame_links_dyn`, and deleted both `main.js` and `email-links.js`.
  - Cumulative handwritten JS across all 4 windows reduced from **`10,686` lines (`401.2 KB`) → `13` lines (`491 bytes`)** (**`-10,673` lines / `-99.9%`** — only the 4 `wasm/boot-*.js` ES module loaders remain).
  - Expanded headless Microsoft Edge E2E suite (`scripts/test-frontend-headless.ps1`) to **18/18 PASS** across 5 suites (0 console/WASM errors) and added full-stack Rust daily-driver integration suite (`apps/desktop/src-tauri/tests/daily_driver_e2e.rs`, **6/6 PASS** in 0.32s with real PST creation/folder CRUD/cross-store Move & Copy/`opst_check`+`opst_verify` and live loopback Mock Graph & Gmail HTTP servers), unified under `scripts/test-daily-driver.ps1` (as of `v0.1.41`, Layer 2 is **46/46** across 6 suites — adding the strict mock, `suite-shortcuts.js`, column/Field Chooser tests, Folder Pane Normal/Condensed/Off test, Compose Spelling `F7`/pre-send test, Add Junk Keyword, arrow-key scroll, main & popout reader link-click tests, live `__OO_EMIT` backend→UI event tests, per-test page-reload isolation in `suite-main.js` with `-TestFilter`, and a 30-render closure-leak guard — while `cargo test --workspace` is **117 passed / 0 failed / 3 ignored** including 5 Layer 1.5 `sync_engine.rs`/backend tests and 4 `oo-spell` tests). Caught and fixed a `leptos::task::spawn_local` executor startup-ordering bug (`wasm_bindgen_futures::spawn_local` in `mail_shell/*`) and an instant Backstage Info header sync polish.
  - Verified `cargo clippy --target wasm32-unknown-unknown -- -D warnings` (0 warnings), `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings across all 11 crates), and built/mirrored `openoutlook-desktop.exe` (`25,144,832` bytes, **+84 KB** net delta for the entire Mail Shell) to `C:\my_programs\OpenOutlookRust\openoutlook-desktop.exe`.
- **2026-12-10 — Post-Migration Code Review Hardening & Shared `crates/oo-ipc` (`v0.1.36 / Rev 61`):**
  - Replaced recurring `Closure::forget()` leaks across `mail_shell/*`, `tauri.rs`, and `main_dialogs/*` with deferred-drop `tauri::ClosureBag`; unified `wasm_bindgen_futures::spawn_local`; replaced `mail_shell` → `OOMainDialogs` JS reflection with typed Rust `MainDialogsHandles`.
  - Created `wasm32`-compatible `crates/oo-ipc` shared across `oo-domain`, `openoutlook-desktop`, and `oo-ui-wasm`; removed 8 dead legacy Tauri commands (-347 lines).
  - Fixed Windows `AppHangB1` tray/main-thread deadlock (lock-free `app.run_on_main_thread` dispatch), `RemoteImageCache` `Notify` lost-wakeup race (`tokio::sync::watch`), offline timeouts/status/reminders resilience, and moved heavy PST/file commands to `async` + `spawn_blocking`.
  - Verified 0 clippy warnings across all 12 native crates + `oo-ui-wasm`, **111/111** workspace tests, **43/43** headless Edge tests, and built/mirrored `openoutlook-desktop.exe` (`25,420,800` bytes; `oo_ui_wasm_bg.wasm` `2,204,223` bytes). See [CODE_REVIEW_2026-12-10.md](CODE_REVIEW_2026-12-10.md).
- **2026-12-10 — Complete M3 Typed Module Handles, Popout Link Tests & T3 Per-Test Isolation (`v0.1.37 / Rev 62`):**
  - Added typed `CalendarHandles` (`calendar.rs`) and `PeopleHandles` (`people.rs`), replacing all remaining `call_window_method("OOCalendar" | "OOPeople", ...)` JS reflection calls in `mail_shell/{events,state}.rs` and `tauri.rs` and deleting `call_window_method`.
  - Fixed Calendar (`open_new_editor`) and People (`open_new_contact`) startup races caught by `T3` isolation by calling `populate_accounts()` synchronously in both `on_activate` and the new-item handlers.
  - Added `{ isolate: true }` per-test reload isolation + `-TestFilter` in `scripts/test-frontend-headless.ps1` / `suite-main.js` and popout reader link-click coverage in `suite-reader.js` (**44/44** headless Edge E2E, **111** cargo tests, 0 clippy warnings).
