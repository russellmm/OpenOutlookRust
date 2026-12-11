# OpenOutlookRust — Code Review & Language Split

**Review Date:** 2026-12-10  
**Version Reviewed:** `v0.1.35 (Rev 60)`  
**Git Commit:** `af40a52`  
**Scope:** Full repository audit (`crates/*`, `apps/desktop/src-tauri`, `apps/desktop/ui-wasm`, `apps/desktop/frontend`, `scripts/headless-tests/*`, and `apps/desktop/src-tauri/tests/daily_driver_e2e.rs`)

---

## 1. Language Splits (Rust vs. Other Languages)

All measurements are taken from `git ls-files` (excluding `target/` and gitignored build artifacts). Generated artifacts tracked in Git are separated in Section 1E so they do not skew handwritten code ratios.

### 1A. Production App Logic Only (Rust vs. Handwritten JS, excl. HTML/CSS)

| Language | Files | Lines | % Lines | Size (KB) | % Bytes |
|---|---:|---:|---:|---:|---:|
| **Rust** | **104** | **66,372** | **99.98%** | **2,586.6** | **99.98%** |
| **JavaScript** | 4 | 13 | 0.02% | 0.5 | 0.02% |
| **C / C++** | 0 | 0 | 0.00% | 0.0 | 0.00% |
| **Total** | **108** | **66,385** | **100%** | **2,587.1** | **100%** |

*The only 13 lines of handwritten production JS remaining are the 4 ES-module WASM boot loaders (`apps/desktop/frontend/wasm/boot-{main-views,compose,reader,reminders}.js`, 491 bytes total).*

### 1B. Production App Code (Including HTML Templates & CSS)

| Language | Files | Lines | % Lines | Size (KB) | % Bytes |
|---|---:|---:|---:|---:|---:|
| **Rust** | **104** | **66,372** | **90.14%** | **2,586.6** | **90.61%** |
| **CSS** | 1 | 4,729 | 6.42% | 93.3 | 3.27% |
| **HTML** | 4 | 2,515 | 3.42% | 174.4 | 6.11% |
| **JavaScript** | 4 | 13 | 0.02% | 0.5 | 0.02% |
| **Total** | **113** | **73,629** | **100%** | **2,854.7** | **100%** |

#### Production Rust Breakdown by Layer (66,372 lines)

| Layer / Crate | Files | Lines | % of Prod Rust |
|---|---:|---:|---:|
| `apps/desktop/ui-wasm` (Frontend Rust-WASM) | 23 | 24,682 | 37.2% |
| `apps/desktop/src-tauri/src` (Desktop Backend) | 18 | 13,215 | 19.9% |
| `crates/openpst-rs` (Pure-Rust PST Engine) | 23 | 11,212 | 16.9% |
| `crates/oo-domain` (Domain Models & Views) | 12 | 4,837 | 7.3% |
| `crates/oo-junk` (20-Rule Junk Engine) | 5 | 2,548 | 3.8% |
| `crates/oo-html` (Email Sanitizer & Compose HTML) | 3 | 2,513 | 3.8% |
| `crates/oo-graph` (Microsoft Graph Client) | 4 | 2,437 | 3.7% |
| `crates/oo-mirror` (PST + SQLite WAL Mirror) | 5 | 2,057 | 3.1% |
| `crates/oo-auth` (OAuth PKCE & OS Credential Store) | 6 | 1,605 | 2.4% |
| `crates/oo-gmail` (Gmail REST + MIME Builder) | 4 | 1,143 | 1.7% |
| `crates/openpst-text` (Unicode Folding & HTML5 Entities) | 1 | 123 | 0.2% |
| **Total Production Rust** | **104** | **66,372** | **100%** |

### 1C. All Handwritten Code (Production + Tests + Build/Install Scripts)

| Language | Files | Lines | % Lines | Size (KB) | % Bytes |
|---|---:|---:|---:|---:|---:|
| **Rust** | **108** | **69,425** | **86.61%** | **2,726.0** | **85.72%** |
| **CSS** | 1 | 4,729 | 5.90% | 93.3 | 2.93% |
| **JavaScript** *(99.5% headless E2E tests)* | 11 | 2,689 | 3.35% | 145.0 | 4.56% |
| **HTML** | 4 | 2,515 | 3.14% | 174.4 | 5.48% |
| **Shell (Bash)** | 12 | 447 | 0.56% | 22.4 | 0.70% |
| **PowerShell** | 4 | 354 | 0.44% | 19.0 | 0.60% |
| **Total** | **140** | **80,159** | **100%** | **3,180.1** | **100%** |

### 1D. Test Code & Harness Breakdown

| Language | Files | Lines | % Lines | Scope |
|---|---:|---:|---:|---|
| **Rust** | 4 | 3,053 | 49.26% | `apps/desktop/src-tauri/tests/daily_driver_e2e.rs` (1,899) + `crates/pstlab` (1,154) |
| **JavaScript** | 7 | 2,676 | 43.18% | `scripts/headless-tests/{mock-tauri,suite-*}.js` |
| **PowerShell** | 3 | 339 | 5.47% | `scripts/test-{daily-driver,frontend-headless}.ps1` + `crates/pstlab/scripts/run_scanpst.ps1` |
| **Shell (Bash)** | 7 | 130 | 2.10% | `crates/pstlab/scripts/*.sh` |
| **Total** | **21** | **6,198** | **100%** | |

### 1E. Tracked Generated Artifacts (Excluded from Splits Above)

- `apps/desktop/frontend/wasm/oo_ui_wasm.js`: 1,983 lines (92.8 KB, `wasm-bindgen` glue)
- `apps/desktop/frontend/wasm/oo_ui_wasm_bg.wasm`: 2.08 MB binary
- `apps/desktop/src-tauri/gen/schemas/*.json`: 5,400 lines (Tauri ACL & schema JSON)
- `Cargo.lock` + `apps/desktop/ui-wasm/Cargo.lock`: 8,967 lines

---

## 2. Live Verification Matrix (2026-12-10)

All automated checks were executed locally during this review:

| Check | Command | Result |
|---|---|---|
| Native Workspace Clippy | `cargo clippy --workspace --all-targets -- -D warnings` | **PASS** (0 warnings across all 11 crates) |
| WASM UI Clippy | `cargo clippy --manifest-path apps/desktop/ui-wasm/Cargo.toml --target wasm32-unknown-unknown -- -D warnings` | **PASS** (0 warnings; note future-incompat warning from upstream `proc-macro-error2 v2.0.1`) |
| Workspace Rust Tests | `cargo test --workspace` | **PASS** (`101 passed, 0 failed, 3 ignored`; includes `daily_driver_e2e` 6/6 in 0.31s) |
| Headless Edge WASM E2E | `scripts/test-frontend-headless.ps1` | **PASS** (`41 passed, 0 failed` across 6 suites in 31s) |

---

## 3. Architectural Strengths

- **Memory safety discipline:** Only **9 `unsafe` blocks** exist in the entire 69,425-line Rust codebase — 8 Win32 CredMan calls in `crates/oo-auth/src/secret_store.rs` (`L426–L505`) and 1 Win32 process-liveness check in `crates/oo-mirror/src/lock.rs` (`L128–L157`). Every block has a `// SAFETY:` comment, null checks, and proper `CredFree`/`CloseHandle` cleanup. Zero `unsafe` in `openpst-rs`, `oo-html`, `src-tauri`, or `ui-wasm`.
- **Strong security boundaries:**
  - Strict CSP in `apps/desktop/src-tauri/tauri.conf.json` (`script-src 'self' 'wasm-unsafe-eval'`, `base-uri 'none'`, `form-action 'none'`, `object-src 'none'`).
  - Reading pane isolated in `sandbox="allow-same-origin"` (no scripts).
  - Compose editor HTML (`load_draft_for_compose` and `load_reply_forward_data` in `apps/desktop/src-tauri/src/commands/compose.rs:540–741`) is sanitized via `sanitize_compose_html_for_editor` before insertion into `contenteditable`.
  - SSRF-safe DNS resolver (`PublicOnlyDnsResolver`) in `apps/desktop/src-tauri/src/remote_img.rs:51–102` and Rust-side URL scheme allowlist in `open_external_url` (`commands/settings.rs:210–217`).
- **Clean crate separation:** Pure-Rust domain/PST/HTML/junk/mirror/client crates stay independent of Tauri types.
- **Lean WASM footprint:** All 4 windows compile into one shared `oo_ui_wasm_bg.wasm` binary with only ~539 KB (+2.2%) net impact on the brotli-embedded native executable.

---

## 4. Findings & Recommended Fixes

### High Severity

- [x] **H0 (Added 2026-12-10). Windows `AppHangB1` tray/main-thread deadlock & offline resilience**
  - **Root cause found in Windows Event Viewer (`AppHangB1` on `OpenOutlook.exe v0.1.35.0`):** `reconcile_tray_indicator` held `state.tray_indicator` across `tray::apply_tray_visuals` (which invoked `win.set_overlay_icon`, `tray.set_icon`, `tray.set_tooltip`, `tray.set_menu` synchronously onto the Windows UI thread), deadlocking whenever a background Tokio task (`scheduler.rs`, `set_message_state`, `sync_account`) overlapped with a main-thread call touching `state.tray_indicator`.
  - **Fixed:** Split into lock-only `tray::compute_tray_visual_update` + lock-free `tray::apply_tray_visual_update` via `app.run_on_main_thread(...)`, eliminated `tray_indicator` → `stores` lock nesting, preserved active reminders & `popup_shown_reminder_keys` when offline (`commands/calendar.rs`), fixed offline status reporting (`commands/scheduler.rs`), added 10s `connect_timeout` to `oo-graph`/`oo-gmail`/`oo-auth`, added 4s DNS timeout in `remote_img.rs`, and installed a panic crash log hook (`openoutlook-rust-crash.log`).

- [x] **H1. Unbounded WASM memory leak via `Closure::forget()` in per-row and per-render loops (`172` calls in `ui-wasm`)**
  - *(Confirmed in Windows Event Viewer as `RADAR_PRE_LEAK_64` on `msedgewebview2.exe`.)*
  - **Fixed:** Added deferred-drop `tauri::ClosureBag` and eliminated all recurring per-row/per-render/per-email/per-modal `Closure::forget()` leaks in `mail_shell/{list,tree,reader,state,actions}.rs`, `tauri.rs` (`wire_email_frame_links_dyn`), and `main_dialogs/{mod,accounts,junk,movecopy,options}.rs`.

- [x] **H2. Lost-wakeup hang in `RemoteImageCache::get_or_fetch` (`tokio::sync::Notify`)**
  - **Fixed:** Replaced `Arc<Notify>` with `tokio::sync::watch::Sender<bool>` in `apps/desktop/src-tauri/src/remote_img.rs` so concurrent waiters subscribe under the lock and never miss completion; added regression test `concurrent_in_flight_dedup_never_loses_wakeup`.

### Medium Severity

- [x] **M1. Heavy synchronous `#[tauri::command]` handlers blocking the Tauri main thread**
  - **Fixed:** Converted `set_pst_editable_mode` (releasing `state.stores` before `std::fs::copy` + `Pst::open`), `get_arranged_messages`, `delete_messages`, `move_messages`, `save_attachment`, `open_attachment`, `export_message_eml`, `load_draft_for_compose`, and `load_reply_forward_data` (releasing `state.stores` before HTML sanitization) to `pub async fn` + `spawn_blocking`.

- [x] **M2. No shared IPC DTO crate between `src-tauri` and `ui-wasm`**
  - **Fixed:** Created `wasm32`-compatible `crates/oo-ipc` sharing `EnvInfo`, `StoreSummary`, `DataFileRow`, `ActionResult`, `CreateFolderResult`, `TransferResultDto`, `OAuthConfigStatus`, `SyncSummary`, `JunkListsSummary`, `ComposeAttachmentDto`, `DraftComposeData`, `SaveDraftResult`, and `LIST_COLUMN_KEYS` / `LIST_DEFAULT_VISIBLE` / width bounds across `oo-domain`, `openoutlook-desktop`, and `oo-ui-wasm` (with JSON round-trip unit tests).

- [x] **M3. Redundant `window.OO*` JS reflection bridges between Rust modules inside `oo-ui-wasm`** *(Complete)*
  - **Fixed:** Added typed Rust handles (`MainDialogsHandles` in `main_dialogs/mod.rs`, `CalendarHandles` in `calendar.rs`, `PeopleHandles` in `people.rs`), replaced all `call_window_method("OOMainDialogs" | "OOCalendar" | "OOPeople", ...)` reflection calls across `mail_shell/{actions,events,list,mod,state}.rs` and `tauri.rs::oo_open_new_meeting_with` with direct typed Rust calls, and deleted `call_window_method`.

- [x] **M4. Inconsistent async spawner in `ui-wasm`**
  - **Fixed:** Switched `tauri.rs`, `mail_shell/{drag,junk_keyword}.rs`, and `main_dialogs/{accounts,junk,movecopy,options}.rs` to `wasm_bindgen_futures::spawn_local`.

### Low Severity / Hygiene

- [x] **L1. Remove 8 dead legacy Tauri commands**
  - **Fixed:** Removed `arrange_message_list`, `delete_message`, `get_contact_photo`, `get_folder_orders`, `get_folders`, `move_message`, `save_calendar_event`, `search_messages`, unused `CalendarEventInputDto`, and stale `mock-tauri.js` stub (-347 lines).
- [x] **L2. Temp attachment folder cleanup & risky extension list hardening**
  - **Fixed:** Added background startup cleanup for `openoutlook-att-*` temp dirs >24h old in `main.rs` and added `.msix`, `.iso`, `.img`, `.vhd`, `.vhdx`, `.chm`, `.one`, `.url`, `.desktop`, `.svg`, `.html`, `.htm` to `RISKY_ATTACHMENT_EXTS`.
- [x] **L3. Use `Serializer::json_compatible()` in dialog wrappers**
  - **Fixed:** Updated `dialog_save`, `dialog_open_file`, and `dialog_open_files` in `apps/desktop/ui-wasm/src/tauri.rs` to use `Serializer::json_compatible()`.
- [ ] **L4. Track upstream `proc-macro-error2 v2.0.1` future-incompat warning**
  - Surfaced during `ui-wasm` clippy; revisit when upgrading `leptos`.

---

## 5. Review of the Headless "Act as a User" Test Suite

The two-layer suite (`scripts/test-daily-driver.ps1`) is fast, deterministic, and already proving its worth:
- **Strengths:** 41/41 headless Edge tests pass in 31s with zero npm/Playwright dependencies, no fixed sleeps (`waitFor`-driven), strict unmocked-command failure (`default: throw` in `scripts/headless-tests/mock-tauri.js:1426–1431`), and assertions on both fresh IPC calls (`expectIpc`) and visible DOM state. It has caught real user-facing regressions (`Ctrl+Shift+V`, `Ctrl+Shift+R`, Junk plain-click selection, arrow-key scroll, reading-pane link clicks).
- **Remaining high-value gaps (aligns with `TEST_GAP_ANALYSIS.md`):**
  - [x] **T1. Layer 1.5 `sync_engine.rs` & backend command integration tests:** Added 5 deterministic Layer 1.5 integration tests using real `AccountMirror`, real PSTs, and scripted loopback HTTP servers:
    - `sync_engine::tests::microsoft_delta_sync_nextlink_removal_410_and_offline` (Graph `@odata.nextLink` pagination, `@removed` tombstones, HTTP 410 `syncStateNotFound` full-resync recovery, and offline error preservation of prior mirror/cursor state)
    - `sync_engine::tests::microsoft_outbox_detached_push_rebinds_moved_id_and_survives_offline` (`push_pending_ops_detached` read/flag/move remote-ID rebinding + offline outbox retry preservation)
    - `sync_engine::tests::google_sync_full_pass_history_incremental_and_expired_fallback` (Gmail full sync, `users.history` incremental `messagesAdded`/`messagesDeleted`/`labelsAdded`/`labelsRemoved`, and HTTP 404 expired `historyId` fallback)
    - `store_registry_tests::layer15_rendered_cache_epoch_and_active_message_cache` (`RenderedCache` epoch invalidation + `ActiveMessageCache::arrange` + `compute_neighbor_after_removal`)
    - `store_registry_tests::layer15_pst_backup_and_writable_reopen_roundtrip` (read-only → backup → read-write PST reopen, folder creation, and `Pst::check` verification)
  - [x] **T2. Backend → UI event coverage:** Added live `window.__OO_EMIT` E2E tests covering `sync-status` (including offline banner), `reminders-updated`, `open-calendar-date`, `store-updated` (`suite-main.js`), and cross-window `ui-state-updated` dark/light theme sync (`suite-reader.js`).
  - [x] **T3. Per-test state isolation in `suite-main.js`:** Upgraded `window.__OO_RUN_SUITE` in `scripts/headless-tests/mock-tauri.js` with `{ isolate: true }` (per-test page reload via `location.replace` + `sessionStorage` inside one warm headless Edge process) and added `-TestFilter <substring>` to `scripts/test-frontend-headless.ps1`. Refactored all 19 `suite-main.js` tests to be 100% self-contained from a fresh 3-message Inbox (and switched Copy from `OOMainDialogs.openMoveCopyModal` to `Ctrl+Shift+Y`). **Immediately caught and fixed two real app startup races** where clicking **New Appointment** (`calendar.rs::open_new_editor`) or **New Contact** (`people.rs::open_new_contact`) right after switching views silently returned early before `populate_accounts()` ran. Also added popout reader link-click coverage (`https:` nested span + `mailto:`) in `suite-reader.js`.
  - [x] **T4. WASM memory-leak / re-render stability guard:** Added 30-render stress test in `suite-main.js` verifying zero WASM errors and single-fire row listeners after repeated list rebuilds.

---

## 6. Release & Verification Status (`v0.1.37 / Rev 62`)

- **Release binary:** Built `target/release/openoutlook-desktop.exe` (25,425,920 bytes, with rebuilt `oo_ui_wasm_bg.wasm` at 2,203,840 bytes) and deployed to `C:\my_programs\OpenOutlookRust\openoutlook-desktop.exe` and `C:\my_programs\OpenOutlookRust\OpenOutlook.exe`.
- **Verification:**
  - `cargo clippy --workspace --all-targets -- -D warnings`: **0 warnings**
  - `cargo clippy --manifest-path apps/desktop/ui-wasm/Cargo.toml --target wasm32-unknown-unknown -- -D warnings`: **0 warnings**
  - `cargo test --workspace`: **111 passed, 0 failed, 3 ignored**
  - `scripts/test-frontend-headless.ps1`: **44 passed, 0 failed** (+ standalone `-Only main -TestFilter "Options Cancel"`: **1 passed, 0 failed**)

---

## 7. Recommended Execution Order

1. **H1** — Fix `Closure::forget()` leaks (`mail_shell/{list,tree,reader,state}.rs`, `tauri.rs`, `main_dialogs/*`) + add **T4** regression test.
2. **H2** — Fix `RemoteImageCache` `Notify` lost-wakeup race (`remote_img.rs`).
3. **M1** — Make `set_pst_editable_mode` and heavy PST/file commands `async` + `spawn_blocking` (no `std::fs::copy` under `state.stores`).
4. **M2 + L1** — Extract `crates/oo-ipc` shared DTO crate and remove the 8 dead Tauri commands.
5. **M3 + M4 + L2 + L3** — Replace internal `window.OO*` bridges with direct Rust calls, unify `spawn_local`, clean temp attachment dirs, and harden `RISKY_ATTACHMENT_EXTS`.
6. **T1 + T2 + T3** — Add Layer 1.5 command/sync-engine tests, backend-event tests via `__OO_EMIT`, and isolate `suite-main.js` tests.
