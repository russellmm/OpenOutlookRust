# OpenOutlookRust — Test Suite Gap Analysis

Reviewed: commit `e3ab7d0` (daily-driver E2E suite), 2026-12-09.
Scope: `scripts/test-daily-driver.ps1` → Layer 1 (`apps/desktop/src-tauri/tests/daily_driver_e2e.rs`, 6 scenarios), Layer 1.5 (`sync_engine.rs` & `main.rs`, 5 integration tests), and Layer 2 (`scripts/headless-tests/*`, 18 headless Edge tests across 5 suites at review time; 48 across 6 suites as of v0.1.43, see sections 5a–5b).

## TL;DR

The suite covers the **library crates** well (PST engine, mirror, Graph/Gmail clients, HTML sanitizer, junk engine) and gives the **WASM UI** a broad smoke test. But it has one structural blind spot that matters more than any missing feature test:

> **Nothing tests the real path a human click takes: UI → `invoke` → Tauri command → crates → disk/cloud → event back to the UI.**
> Layer 1 calls the crates directly; Layer 2 replaces every Tauri command with a JS mock. The ~8,200 lines in `src-tauri/src/commands/*.rs` and the 1,874-line `sync_engine.rs` have **zero tests**, and the mock returns `null` (success) for any command it doesn't know.

Beyond that, about **60% of the clickable controls and most keyboard, drag-and-drop, and context-menu interactions are never exercised**, and many tests stop at "the IPC was called" instead of checking what the user would see.

---

## 1. What the suite covers today

| Layer | What's tested | How |
|---|---|---|
| L1 S1 | PST create, nested folder CRUD, rename/move, soft and hard delete, read-only refusal, `opst_check`/`verify` | `openpst_rs` directly |
| L1 S2 | Graph/Gmail folder and label sync, ingest, forward with remote-image preservation, self-send dedup regression, Gmail MIME reply and draft | `oo_graph`/`oo_gmail`/`oo_mirror` against an in-process mock server |
| L1 S3 | Cross-PST copy, copy from a read-only PST, optimistic state/move + `$batch` outbox drain, permanent-delete guard, tombstones | mirror + Graph mock |
| L1 S4 | Sanitizer: script/handler stripping, tracking pixels, dark-mode CSS, phishing warning, link scheme allowlist | `oo_html` |
| L1 S5 | Junk lists (mutual exclusion, .txt round-trip), 4 of the 20 rules | `oo_junk` |
| L1 S6 | Accent-folded search, arrange/neighbour, Graph calendar and contacts CRUD, reminders snooze/dismiss, recipient autocomplete, 5 persistence stores | domain + Graph mock |
| L2 main | Boot, Backstage (Info/Office/Save As/Attachments/Security), Account Settings 4 tabs, Options + 3 sub-dialogs, Junk Options, Clean Junk, Move/Copy modal, People→Meeting, filter/density/search/plain-text/zoom/theme/About/Verify, new PST, new folder, copy to PST, Junk infobar delete, F9, Reply/Forward/Popout, new appointment, new contact + photo | headless Edge + `mock-tauri.js` |
| L2 compose | Account list, ribbon tab switch, To autocomplete, partial-word font-resize regression, Select Names (cancel only), Save Draft, Send | ″ |
| L2 compose-forward | Fwd prefill, attachment chip, remote image proxy, Send | ″ |
| L2 reader | Render, plain text, Download Pictures, Reply/Reply All/Forward/Export/Delete | ″ |
| L2 reminders | Render 2, Open Item, Snooze, Dismiss | ″ |

---

## 2. Structural gaps (fix these first)

### P0-1. The UI↔backend seam is untested
- `commands/{mail,compose,accounts,junk,calendar,people,scheduler,settings,ui}.rs` (8,236 lines) and `sync_engine.rs` (1,874) have no tests at all.
- Consequence: a renamed command, a camelCase/snake_case argument mismatch, a changed return shape, or a bug in command glue (store lookup, locking, event emission) passes **both** layers.
- **Add:** a "Layer 1.5" command-level integration test. Build the app state (`AppState`/managed state) pointing at a temp config dir and at `spawn_mock_cloud_server()`, then call the `#[tauri::command]` functions (or use `tauri::test::mock_builder()` + `get_ipc_response`) with the **same JSON arguments the WASM UI sends**.
- **Add:** a contract check. Record every `{cmd, args}` from the Layer 2 IPC log to a JSON file, then replay it in Layer 1.5 against the real commands and assert that each one deserializes and returns the shape the mock returned.

### P0-2. The mock hides missing coverage
- `mock-tauri.js` ends with `default: return null`, so unmocked commands look like they succeeded.
- **26 commands the UI invokes are not mocked:** `create_sample_pst detach_store exit_app export_junk_list_txt get_folder_properties get_messages import_junk_list_txt import_legacy_cleaner_config import_original_openoutlook_junk import_ost_junk_lists iso_to_calendar_date_key load_draft_for_compose load_more_folder_messages open_account_mirror open_junk_keywords_file open_pst_by_path open_pst_readonly open_reminders_window record_spam_check_exception remove_account remove_recent_recipient reorder_child_folders reorder_stores save_oauth_config set_active_store start_oauth_signin`
- **Fix:** make `default:` throw (`unmocked command: X`) so the run fails, then add mocks for the 26.
- 8 registered commands are not referenced from the UI at all (`arrange_message_list delete_message get_contact_photo get_folder_orders get_folders move_message save_calendar_event search_messages`). Either they're dead code (delete them) or they're legacy paths. Note that `suite-main` accepts `move_message` as a pass condition for Move even though the UI never calls it.

### P0-3. Backend → UI events are never fired
The UI subscribes to 8 events in `mail_shell/events.rs`, `reminders.rs`, and `tauri.rs`, and no test emits any of them:
`sync-status`, `store-updated`, `compose-sent`, `accounts-updated`, `reminders-updated`, `open-calendar-date`, `calendar-updated`, `ui-state-updated` (plus tray-side `tray-open-inbox` and `tray-sync-now`).
This is how new mail appears, how the list refreshes after a send from another window, and how the sync spinner and status bar update. **Add** a `window.__OO_EMIT(name, payload)` helper in the mock and a test per event that asserts the visible change: a new row appears, the status text changes, the reminder count badge updates, the calendar jumps to the date, and so on.

### P0-4. Interactions aren't driven the way a human drives them
- Dialogs are often opened by calling `window.OOMainDialogs.openAccountSettingsModal(...)`, `openMoveCopyModal(...)`, `openJunkOptionsModal(...)`, or `openCleanJunkModal(...)` directly instead of through the ribbon, menu, or shortcut that a user would use. The button wiring for those entry points is untested.
- Fields are set with `el.value = ...`, often without `input`/`change` events (for example `rp-wait-secs`, `sig-textarea`, `f-subject`, `jk-new-phrase`), and clicks are synthetic `.click()` calls. That skips focus, keydown/keyup, IME, `pointerdown`, and hit-testing (a button covered by an overlay still "clicks").
- **Fix:** drive Edge over CDP (`--remote-debugging-port`, then `Input.dispatchMouseEvent`/`Input.dispatchKeyEvent`/`Input.insertText`), or use Playwright for Layer 2. Long-term, add a thin real-app smoke test with `tauri-driver` (WebDriver against WebView2) on the actual exe.

### P0-5. Assertions stop at "the IPC was sent"
Many steps only check `lastIpc(...)` and never check the visible result. Examples:
- Junk infobar **Delete**: the row isn't checked to be gone, and the infobar isn't checked to have hidden.
- **Reader Delete**: the window isn't checked to have closed or moved to the next message.
- Clean Junk **Run**: list counts aren't re-checked.
- Inbox Cleaner **Save rules**: nothing is asserted.
- People→Meeting **Escape**: the editor isn't checked to have closed.
- **Reminders** auto-close on empty: `__window_close__` is logged but never asserted.

There are also a few misleading or no-op checks:
- `daily_driver_e2e.rs:1228`: `assert!(mentions_missing_attachment(...) || true)` can never fail.
- The "Daily Driver Mail" test comments promise "Download Pictures", "Ctrl+Q/U", "Flag", and "Properties", but none of those are performed.
- Move/Copy passes on any of three IPC names.

### P1-6. Flakiness and isolation
- 40+ fixed `sleep(30–80ms)` calls. Replace them with `waitFor(condition)`.
- `suite-main`'s 11 tests share one page and one mock state, and each depends on the previous one (for example the 4th data file only exists because of the earlier "New PST"). One failure cascades, and a single test can't run on its own. Reload the page between tests, or give each test its own seeded state.
- The runner gives each suite a 35s deadline. If a suite throws before `__OO_RUN_SUITE` runs, the only signal is "timed out". Post partial results on error.
- One viewport (1440×900), light theme by default, and no DPI or scale variation.

---

## 3. Feature coverage gaps (human interactions never exercised)

213 buttons in `index.html`; **~150 are never touched** by any suite. Grouped by what a user does:

### Mail list and reading pane
| Interaction | Status |
|---|---|
| Keyboard: **Delete**, **Ctrl+R** reply, **Ctrl+Shift+R**, **Ctrl+F** forward, **Ctrl+N** new, **Ctrl+Q / Ctrl+U** read/unread, **Ctrl+A** select all, **↑/↓**, **Shift+↑/↓** range, **Home/End**, **Ctrl+Shift+V** (only the API path is tested), **Enter** to open | ❌ only F9 and Escape tested → ✅ all now tested (`suite-shortcuts.js`, `suite-main.js`), except `Ctrl+A`, `↑/↓` and Shift range (see 5b) |
| Multi-select: Ctrl+click, Shift+click, Shift+drag range (`begin_shift_range_drag`) | ❌ |
| **Drag messages onto a folder** to move, **Ctrl+drag** to copy, drag across stores (`begin_message_pointer_drag`) | ❌ |
| Message context menu: Open in New Window, Reply, Reply All, Forward | ❌ |
| Flag / Clear Flag / Mark Unread-Read / Mark All Read (`rib-flag`, `rib-clear-flag`, `rib-unread-read`, `rib-mark-all-read`) | ❌ |
| Delete / Archive / Move via ribbon (`rib-delete`, `rib-archive`, `rib-move`, `qat-delete`) and **selection moving to the neighbour** after removal | ❌ |
| Sort menu, reverse sort, column-header sort, group by date (`btn-sort-menu`, `rib-reverse-sort`, `rib-group-date`, `col-hdr-folder`) | ❌ |
| **Load more** for large folders (`btn-load-more`, unmocked `load_more_folder_messages`) | ❌ |
| Reading pane: Download Pictures in the main pane (`btn-load-external`), Trust Sender/Domain, Safe/Block Sender, Reply All, Zoom out, More menu, phishing banner shown in the UI, open/save attachment (`open_attachment`, `save_attachment`), Properties + Copy Headers, Print | ❌ |
| Edit Draft from Drafts (`btn-edit-draft`, unmocked `load_draft_for_compose`) | ❌ |
| Toggle folder pane or reading pane, compact folder pane (`rib-toggle-folders`, `rib-toggle-reader`, `btn-folders-collapse`) | ⚠️ Folder Pane Normal / Condensed / Off now tested (`v0.1.40`); Reading Pane menu still open |

### Folder tree
| Interaction | Status |
|---|---|
| Right-click root: Expand/Collapse All, Sync Account Now, Verify PST | ❌ |
| Right-click folder: Delete Folder, Mark All as Read, Rename (`rename_folder`, `delete_folder`) | ❌ |
| **Drag folders to reorder** (`begin_folder_reorder_drag` → unmocked `reorder_child_folders`), **drag stores to reorder** (`reorder_stores`) | ❌ |
| Expand/collapse chevrons, unread counts updating after read/delete | ❌ |
| Empty Deleted Items (`empty_deleted_items`), the permanent-delete confirm dialog (accept **and** cancel) | ❌ |
| Mouse-click navigation into a protected folder: rename/delete must be disabled in the UI | ❌ |

### Accounts and data files
- Add Microsoft or Google account (`rib-add-ms`, `rib-add-google`, `btn-signin-*` → unmocked `start_oauth_signin`, `save_oauth_config`), remove account, Change, Repair, move down. ❌
- Open PST via Backstage, the ribbon, or the folder pane (`open_pst_by_path`, `open_pst_readonly`), Add by path, Remove/detach store, Set default data file, Open file location, sample PST. ❌
- Data File Settings → **Repair** (only Scan is tested), sync window change (`set_account_sync_window`). ❌

### Junk / security
- Import/export list `.txt` (`btn-jo-import`, `btn-jo-export`), remove an entry, OST junk import, legacy/original OpenOutlook import, keywords file open/reload. ❌
- Rules: All On, Restore Defaults, Junk tab switch back, Save Rules in Backstage. ❌
- Spam infobar's other actions: Not Junk (`btn-spam-primary`), Dismiss, Block + Delete, menu. ❌
- Folder "Scan for Junk", Inbox spam check end-to-end (`run_inbox_spam_check` → row moves) and `record_spam_check_exception`. ❌
- Layer 1: only 4 of the 20 junk rules are asserted, and none of the inbox-cleaner rules. Add a table-driven test with one positive and one negative case per rule.

### Compose window
- **Attach file** (button, drag-and-drop onto the window with Tauri `onDragDropEvent`, **paste image** from the clipboard), remove an attachment chip. ❌
- Insert table, horizontal line, date/time, signature, hyperlink. ❌
- Importance High/Low, HTML↔Plain toggle (`convert_compose_body`), show Bcc, Cc/Bcc pickers. ❌
- Select Names **OK** with a selection (only Cancel is tested), the Check Names dialog with ambiguous or unresolved names. ❌
- **Reply / Reply All** prefill suites (only Forward has one): quoted body, recipients, `Re:` subject, In-Reply-To. ❌
- Discard and close with unsaved changes (prompt accept and cancel), Edit-Draft mode. ❌
- `preflight_compose_send`: missing-attachment warning, empty To, invalid address. Send **failure** shows an error and keeps the window open. ❌
- Switching From account swaps the signature. Typing real text and formatting (bold/italic/lists) with the keyboard. ❌

### Calendar
- Day / Work Week / Week / Month / Next 7 views, Today, previous/next arrows, mini-month navigation and clicking a date. ❌
- Open an **existing** event, edit it, delete it (`delete_calendar_event`). All-day toggle, attendees, **New Meeting** ribbon, Show As, reminder dropdown. ❌
- Validation (end before start → `cal-ed-error`), calendar visibility checkboxes, account switch, refresh, overlapping events rendering side by side, now-line, "+N more" in Month view. ❌

### People
- Search box, A–Z jump bar, list vs card view, **edit** and **delete** contact, Email action opens compose with the address, folder/account switch, validation error, refresh. ❌
- Phone-only contact Meeting and new contact are covered ✅.

### Reminders window
- Dismiss All, choosing a snooze duration, auto-close when empty (assert it), a new reminder arriving through `reminders-updated`, the status-bar reminders button opening the window. ❌

### Options and persistence (as a user sees it)
- **Cancel** discards changes. **Reopen** Options and see the saved values. Theme, zoom, and density survive an app restart (reload with persisted `ui_state`). ❌
- Spelling, Stationery, Diagnostics, Import Original, Check Archive buttons. ❌

### App shell
- Tray menu (Open Inbox, Sync Now, Exit), `exit_app`, Quick Access Toolbar (`qat-new`, `qat-sync`), Backstage tiles and Exit, Print/Print popout, About Copy, the avatar account switcher, the Secret-store probe. ❌

---

## 4. Backend scenario gaps (Layer 1 / 1.5)

- **Sync engine** (`sync_engine.rs`, untested): delta paging (`@odata.nextLink`), deltaLink resume across restarts, **410 Gone → full resync**, **429 + Retry-After** throttling, **401 → token refresh**, network drop mid-page (no duplicates or gaps), remote change vs local pending op (conflict), Gmail `historyId` expiry fallback, the sync-window cutoff, and inline attachment edge cases.
- **Auth** (`oo-auth`): a full loopback OAuth + PKCE flow against a mock IdP, a refresh-token rotation, a revoked token, and secret-store read/write failure.
- **Scheduler** (`scheduler.rs`): periodic sync cadence, the reminder poll firing `reminders-updated`, and no overlapping sync runs.
- **Failure and recovery**: corrupt PST → Scan → **Repair** (`fix.rs`) → healthy, a locked PST (`oo-mirror/lock.rs`: a second instance), a missing PST path at startup, disk full or read-only directory during a write, a crash during atomic save leaving the old config intact.
- **Import/export**: EML export round-trip (re-import and compare), saving all attachments, MSG/EML import if supported.
- **Scale**: a 10k–50k message folder (list virtualization, search latency, load-more), a 2 GB PST open time. Add simple time budgets so performance regressions fail the build.

## 5. Non-functional gaps
- Dark theme rendering of all 4 windows. Screenshot diffs (CDP `Page.captureScreenshot`) for key screens.
- Keyboard-only navigation and focus order in modals (Tab cycles inside the modal, Escape closes, focus returns to the opener), plus ARIA roles.
- Narrow window and high-DPI layouts.
- Non-ASCII content (RTL, CJK, emoji) in subject, list, compose, and search.

---

## 5a. Progress (2026-12-09): steps 1–2 done

- **Strict mock:** unmocked commands now fail the run (verified by disabling `get_env_info`). The 26 missing commands are mocked. Boot-time and late async errors are reported, and per-test results stream to the runner so a timeout still shows progress (default 120 s, `-SuiteTimeoutSec`).
- **Assertions:** every IPC check uses `__OO_T.expectIpc` (new calls only, no stale matches) and is followed by a visible-outcome check. Fixed sleeps are gone. Dialogs open through the ribbon, Backstage, or keyboard. Removed the `|| true` no-op in `daily_driver_e2e.rs`.
- **New coverage:** Options Cancel/reopen persistence, Reply All, Ctrl+Q/Ctrl+U, Flag, the Delete key + neighbour selection, Zoom out, F9 = Send/Receive All, Select Names OK, send closes the compose window, reader Delete closes the window, the reminders empty state.
- **App bug found and fixed:** `mail_shell/events.rs::open_move_copy_modal` passed a JS `Map` (from `serde_wasm_bindgen::to_value` on a `json!` value), so **Ctrl+Shift+V and ribbon Move > Move to Other Folder / Copy to Folder silently did nothing**. It now uses `tauri::to_json_js`.
- **Mock contract drifts fixed:** `get_oauth_config_status` (wrong shape), `check_recipient_names` (flat vs. nested `CheckAllNamesDto`; this made the harness send mail with an empty To), `read_message` (showed another message's content), `compute_neighbor_selection` (always `null`; now a port of the domain algorithm). These drifts show why step 3 (contract replay against the real commands) matters.
- **Still on the IPC-only path:** the Copy step in `suite-main.js` still opens the modal through `openMoveCopyModal`; `suite-shortcuts.js` now opens it with `Ctrl+Shift+Y`. Calendar save is checked by arguments only, because the mock's `compute_calendar_view` doesn't render saved events.

## 5b. Progress (2026-12-09): keyboard map

- **Outlook keyboard map added** (v0.1.28 / Rev 53) and tested key by key in the new `suite-shortcuts.js` (12 tests), plus key tests in the reader and compose suites. Layer 2: 36/36.
- **App bugs found and fixed:** `Ctrl+Shift+R` did a plain Reply; list keys (`Delete`, arrows, `Ctrl+R`…) acted on the hidden mail selection while Calendar or People was shown.
- **Fixed in v0.1.29 (Rev 54):** after a Junk folder scan, the flagged messages stay checked when you click another message, so any action (ribbon or key: Not Junk, Delete, Move) also applies to those flagged messages. Example: clicking a legitimate message in Junk Email and choosing Not Junk also moved the two flagged spam messages to the Inbox. This comes from `list.rs` plain-click keeping `spam_hit_nids` checked, together with `get_effective_target_nids` preferring the checked set. A plain click now clears the ticks; the spam bar buttons fall back to the flagged set, and both suites assert it.
- Keys are still synthetic `KeyboardEvent`s dispatched on `document` (step 5 below, real CDP input, is still open).
- **Still untested keys:** `Ctrl+A`, `↑` (only `↓` is checked), `Shift+↑` / `Shift+↓` range, `Space` paging. Multi-select by mouse (Ctrl/Shift+click) is also still untested.
- **v0.1.30 (Rev 55):** the mock's `get_env_info` sent a string where the backend sends `null`, so a broken About dialog passed. This is the step-3 contract-drift risk in practice; the mock now matches for `get_env_info`, `get_message_properties` and `preview_clean_junk`, but other commands are still unchecked until the contract replay (step 3) exists.
- **v0.1.31 (Rev 56):** Field Chooser covered by `suite-main.js` (open, choose, cells, sort, header-menu remove, Esc, reset); the mock's list rows and arranger gained the new fields.
- **v0.1.32 (Rev 57):** the Backstage junk test checks 20 rules, the Microsoft spam score rule on by default, and the 1–9 bulk cutoff picker saving `bulk_level`; a new test covers message right-click → Add Junk Keyword (prefill, edit, Add, Esc, empty input). `oo-junk` unit tests cover `SpamScore` (both headers, below threshold, `-1`, switched off, old configs), the bulk cutoff at 4, and `add_new_phrases`.
- **v0.1.33 (Rev 58):** `suite-shortcuts.js` now checks that `↓` scrolls the message list only when the next row would leave view, and then only far enough to show it at the bottom (it fails on the v0.1.32 build). `↑` / `↓` selection itself is now exercised.
- **v0.1.34 (Rev 59):** reading-pane link clicks had been broken since the v0.1.26 move to Rust, and no test clicked a link: the mock only stubbed `open_external_url`, and no mock message contained one. The Rust 1.90 mock message now has an `https:` link (with nested text) and a `mailto:` link under the backend's real CSP head, and `suite-main.js` clicks both (it fails on the v0.1.33 build). Still open: the same check in the popout reader suite, and links in the Compose window.
- **v0.1.35 (Rev 60):** `oo-html` unit test `links_wrapped_across_lines_are_kept` (an href broken across lines, as bulk mailers send it, stays a link; other control characters and `javascript:` are still refused).
- **v0.1.36 (Rev 61):**
  - Removed the 8 dead legacy Tauri commands (`P0-2` dead-code list) and extracted shared `crates/oo-ipc` DTO crate so core IPC reply/request shapes are compile-time verified between `src-tauri` and `ui-wasm`.
  - **Step 4 done (Backend → UI events via `window.__OO_EMIT`):** `suite-main.js` now fires `sync-status` (including offline banner), `reminders-updated`, `open-calendar-date`, and `store-updated`; `suite-reader.js` fires cross-window `ui-state-updated` dark/light theme sync. Added a 30-render closure-leak/single-fire listener guard in `suite-main.js`. Layer 2: **43/43**.
  - **Layer 1.5 started (Step 3 / Step 7):** Added 5 deterministic integration tests in `sync_engine.rs` (Graph `@odata.nextLink`/tombstones/HTTP 410 full-resync/offline preservation, detached outbox push with Graph move remote-ID rebinding & offline retry, Gmail full sync/incremental `users.history`/HTTP 404 expired `historyId` fallback) and `main.rs` (`RenderedCache` + `ActiveMessageCache` + neighbor selection, read-only→backup→writable PST reopen & `Pst::check`), plus `remote_img.rs` concurrent dedup wakeup test and `tray.rs` lock-free diff test. `cargo test --workspace`: **111 passed / 0 failed / 3 ignored**.
- **v0.1.37 (Rev 62):**
  - **Per-test state isolation in `suite-main.js` (`P1-6` / `T3` done):** `window.__OO_RUN_SUITE` now supports `{ isolate: true }` (per-test page reload via `location.replace` + `sessionStorage` in the same headless Edge instance) and `-TestFilter <substring>` in `scripts/test-frontend-headless.ps1`. Every test in `suite-main.js` starts from a fresh DOM, fresh WASM heap, and fresh 3-message mock Inbox; Copy now opens via `Ctrl+Shift+Y` instead of `OOMainDialogs.openMoveCopyModal`.
  - **Real app bugs caught immediately by `T3` isolation:** switching to Calendar or People and clicking **New Appointment** (`rib-cal-new-appt`) or **New Contact** (`rib-ppl-new`) before `get_ui_state` resolved silently did nothing because `populate_accounts()` had not run yet; fixed synchronously in both `calendar.rs` and `people.rs`.
  - **Popout reader link clicks covered:** `suite-reader.js` now clicks both an `https:` link (nested `<span>`) and a `mailto:` link inside `#r-frame`. Layer 2: **44/44**.
- **v0.1.38 – v0.1.43 (Rev 63 – Rev 68, 2026-12-10 – 2026-12-13):**
  - **v0.1.38 / v0.1.39:** Added `window_geometry_validates_multi_monitor_and_rejects_minimized`, `close_to_tray_requires_option_and_tray_and_not_exiting`, and `opt-close-to-tray` persistence assertion in `suite-main.js`.
  - **v0.1.40:** Added Folder Pane Normal / Condensed / Off test (header `«`/`»` + View ribbon dropdown + folder click while condensed) in `suite-main.js`. Layer 2: **45/45**.
  - **v0.1.41:** Added 4 `oo-spell` tests (incl. live Windows `ISpellChecker`) + Compose Spelling `F7` & pre-send interception E2E test in `suite-compose.js`. Layer 2: **46/46**.
  - **v0.1.42:** Added 5 `app_log` unit tests (redaction, 2 MiB rotation, auth-expired vs. offline classification, status summaries, `ErrorCooldown`) + Sync & Activity Log E2E test (clickable `#status-sync`, live `app-log` / `sync-status` events, Open Log Folder, Clear Log, Send/Receive Sync Log) in `suite-main.js`. Layer 2: **47/47**.
  - **v0.1.43:** Added `account_auth_tracker_marks_redacts_and_clears` + Expired Sign-In & One-Click Sign In Again E2E test (`account-auth-changed` event, Backstage auto-open drawer, expired badges in Account Info / Office Account / Account Settings, one-click `start_oauth_signin` with `emailHint` clearing expired state) in `suite-main.js`. `cargo test --workspace`: **123 passed / 0 failed / 3 ignored**; Layer 2: **48/48**.
- **Status of section 6:** steps 1, 2, 4, and `P1-6` (`suite-main.js` per-test isolation) done; step 3 & step 7 partially done (`crates/oo-ipc` + Layer 1.5 `sync_engine`/cache/PST/logger/auth-tracker tests; full recorded-IPC contract replay still open); the keyboard part of step 5 is done with synthetic events. Steps 5 (CDP input), 6, and 8 remain open.

## 6. Suggested order of work

1. **Make the mock strict** (throw on unknown commands) and add the 26 missing mocks. About 1 day, and it immediately exposes hidden failures.
2. **Fix the no-op and IPC-only assertions** (§2 P0-5) and replace `sleep`s with `waitFor`.
3. **Add Layer 1.5 command tests** plus the recorded-IPC contract replay. This closes the biggest blind spot.
4. **Add an event-emission helper** and one test per backend event.
5. **Switch Layer 2 input to CDP or Playwright** real mouse and keyboard, then add the keyboard-shortcut, multi-select, drag-and-drop, and context-menu suites.
6. Fill feature gaps by area: Mail list → Folder tree → Compose → Calendar → People → Accounts/Junk → Reminders/Options.
7. Sync engine resilience scenarios, OAuth, PST repair, and scale tests.
8. A `tauri-driver` smoke test against the real built exe: launch, open sample PST, read, compose and send to the mock cloud, exit.
