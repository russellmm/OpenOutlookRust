# OpenOutlookRust — JavaScript to Rust Migration Plan

This document tracks the systematic migration of business logic, state management, formatting, layout math, and HTML/payload processing from the vanilla JavaScript frontend (`apps/desktop/frontend/*.js`) into pure, unit-tested Rust workspace crates (`oo-domain`, `oo-html`, `oo-junk`) and modular Tauri command modules (`apps/desktop/src-tauri/src/commands/`).

---

## Frontend Inventory & Progress (v0.1.21 / Rev 44)

| File | Baseline Lines (KB) | Current Lines (KB) | Delta | Status |
|---|---:|---:|---:|---|
| `apps/desktop/frontend/calendar.js` | 1,079 (40.3 KB) | 802 (28.5 KB) | -277 (-25.7%) | Migrated to `oo-domain::calendar_view` + `UiState` |
| `apps/desktop/frontend/main.js` | 6,503 (253.7 KB) | 6,238 (240.2 KB) | -265 (-4.1%) | Migrated to Rust message cache, `UiState`, `display`, `oo-junk`, declarative `data-opt`, non-blocking reader |
| `apps/desktop/frontend/compose.js` | 1,859 (62.2 KB) | 1,710 (56.8 KB) | -149 (-8.0%) | Migrated to `oo-domain::recipients` + `oo-html::compose` + `UiState` |
| `apps/desktop/frontend/people.js` | 751 (28.1 KB) | 669 (24.8 KB) | -82 (-10.9%) | Migrated to `oo-domain::contacts_view`, Rust photo batcher + `UiState` |
| `apps/desktop/frontend/reminders.js` | 231 (7.0 KB) | 186 (5.6 KB) | -45 (-19.5%) | Migrated to `get_reminders_view` + `UiState` |
| `apps/desktop/frontend/reader.js` | 217 (8.0 KB) | 208 (7.9 KB) | -9 (-4.1%) | Migrated to `RenderedMessage` display fields + `UiState` |
| `apps/desktop/frontend/email-links.js` | 46 (1.9 KB) | 46 (1.9 KB) | 0 | Thin DOM iframe click bridge (remains in JS) |
| **Total** | **10,686 (401.2 KB)** | **9,859 (365.7 KB)** | **-827 (-35.5 KB)** | **Phases 1–3 + reading-pane speed overhaul complete; 0 `localStorage` calls remain** |

### Backend Module Split (`apps/desktop/src-tauri/src/`)

`main.rs` was reduced from **8,233 lines → 1,430 lines (-82.6%)**, split into 9 feature modules under `apps/desktop/src-tauri/src/commands/`:

| Module | Lines | Scope |
|---|---:|---|
| `main.rs` | 1,430 | `AppState`, `StoreRegistry`, `ImageCache`, `RenderedMessageCache`, async `oo-img` URI scheme, tray/window bootstrap & `generate_handler!` |
| `commands/mail.rs` | 2,408 | Non-blocking mail reading & caching, folder tree CRUD, search, async message state, delete/move/transfer, EML & attachments |
| `commands/compose.rs` | 1,494 | Compose window, draft/reply/forward loading, recipient directory/Check Names, send/save draft |
| `commands/junk.rs` | 1,062 | 19-rule Junk Cleaner, Safe/Blocked lists, Trust Center, chunked inbox spam check, Clean Junk Now |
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
- [ ] **3.3 (Optional future evaluation) Rust-WASM UI (`Leptos` / `Dioxus`)**
  - Only pursue if near-zero JS is desired after Phases 1–3.
  - Pilot first on `reminders.html` / `reader.html` to benchmark binary size and Docker cross-compile impact before touching `main.js`.
  - **Not recommended:** Replacing Tauri WebView with a pure native Rust GUI (`iced`/`egui`/`gpui`), because rich HTML email rendering and WYSIWYG HTML compose still require a real browser engine (`wry`/WebView2/WebKitGTK).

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
