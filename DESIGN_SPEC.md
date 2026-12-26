# OpenOutlookRust — Comprehensive Design Specification

**Version:** `v0.1.46` (`Rev 71`)  
**Stack:** Rust (2021) · Pure-Rust PST engine `openpst-rs` · Tauri v2 (`WebKitGTK` on Linux / `WebView2` on Windows) · 100% Leptos 0.7 Rust-WASM UI (`oo-ui-wasm`) + Static HTML/CSS Shell  
**License:** MIT  

---

## 1. Purpose & Design Goals

**OpenOutlookRust** is a native, cross-platform desktop email, calendar, reminders, and contacts client engineered to deliver **Classic Microsoft Outlook** ergonomics, visual fidelity, and local PST/OST ownership with a tiny footprint (~7.4 MB `.deb`, zero bundled Chromium, no C code in the app, zero OpenSSL runtime dependency).

### Core Architectural Goals
1. **Classic Microsoft Outlook Fidelity:** Ribbon tabs (`File`, `Home`, `Send / Receive`, `Folder`, `View`, `Help` + contextual Calendar and People ribbons), Backstage `File` menu, 3-pane Mail layout with Single-Line Grid & Compact 2-Line views, 4-tab Compose window, Calendar with dual mini-months & timed/month grids, standalone popout Reminders window, and 4-column People workspace with A–Z jump bar.
2. **True Offline-First Storage via Native PST:** Every cloud account (Microsoft 365 / Outlook.com / Hotmail and Google Gmail) is mirrored locally into a SCANPST-clean Unicode-512 `.pst` file paired with a SQLite WAL `.sync` sidecar (`AccountMirror`). The mirror is a replica of the online mailbox within the sync window (12 months by default, or the whole mailbox; see §3.5). It is mounted simultaneously alongside any number of user `.pst` / `.ost` archives.
3. **Defense-in-Depth Email Security:** Script-free `<iframe sandbox="allow-same-origin" referrerpolicy="no-referrer">` reading pane with app-handled link clicks and a phishing warning for hidden link destinations, HTML5 tree sanitizer (`kuchikiki` / `html5ever`), strict CSP, 128-bit random-token `oo-img` URI scheme, SSRF-hardened remote image proxy, CSS tracking-beacon & 1×1 pixel stripper, and 20-rule Junk & Inbox Cleaner engine.
4. **Zero-Leak Credential & File Hygiene:** OAuth 2.0 PKCE tokens stored strictly in OS Credential Managers (`oo7` Linux Secret Service / Windows Credential Manager), atomic `0600` JSON config files, and read-only-by-default opening of user `.pst`/`.ost` archives.
5. **Single Binary, Pure Rust:** The PST engine is the pure-Rust crate `openpst-rs` (`#![forbid(unsafe_code)]`, since `v0.1.9`). It is a port of the original OpenOutlook C11 engine, which lives in that project (removed from this repo in `v0.1.16`). All TLS uses pure-Rust `rustls` and `oo7` `native_crypto`.

---

## 2. System Architecture & Crate Topology

```text
┌────────────────────────────────────────────────────────────────────────────┐
│                   Tauri v2 Multi-Window Desktop Frontend                   │
│  Main Window (index.html — 100% WASM: Mail Shell, Dialogs, Calendar, People)│
│  Compose Window (WASM oo-ui-wasm)            │  Reader (WASM oo-ui-wasm)   │
│  Reminders Popout Window (WASM oo-ui-wasm)                                 │
└──────────────────────────────────┬─────────────────────────────────────────┘
                                   │ Tauri IPC Commands + Events + oo-img://
┌──────────────────────────────────▼─────────────────────────────────────────┐
│                     apps/desktop/src-tauri (Desktop Host)                  │
│  • AppState & StoreRegistry (simultaneous mounted accounts + PST/OSTs)     │
│  • Sync Scheduler (4s outbox push, 32s inbox poll, N-min sync, reminders)  │
│  • Cross-Store Mail Transfer Engine (PST↔PST, Graph, Gmail, RFC 2822 MIME) │
│  • Async `oo-img` Protocol Handler (128-bit tokens, progressive streaming) │
│  • Pooled DNS-Pinned Remote Image Fetcher & 64 MB LRU Cache (remote_img)   │
└────┬──────────┬──────────┬──────────┬──────────┬──────────┬───────────┬────┘
     │          │          │          │          │          │           │
     ▼          ▼          ▼          ▼          ▼          ▼           ▼
┌─────────┐┌─────────┐┌─────────┐┌─────────┐┌─────────┐┌─────────┐┌─────────┐
│oo-domain││ oo-auth ││oo-graph ││oo-gmail ││oo-mirror││ oo-html ││ oo-junk │
│ Models  ││ PKCE &  ││MS Graph ││Gmail API││PST+SQLite││Sanitizer││19 Rules │
│ Settings││OS Vault ││$batch/20││MIME 25MB││WAL Mirror││Trust Ctr││Keywords │
│ Options ││oo7/Win32││Cal/Rem/ ││Labels & ││Tombstone││Dark-Mode││Safe/Blk │
│ Recips  ││Chunking ││Contacts ││Drafts   ││Outbox   ││CSS Strip││OST Imp. │
└─────────┘└─────────┘└─────────┘└─────────┘└────┬────┘└─────────┘└─────────┘
                                                 │
                                                 ▼
                                         ┌───────────────┐
                                         │  openpst-rs   │ (pure-Rust PST engine;
                                         └───────┬───────┘  also used directly by
                                                 ▼          the host and oo-junk)
                                         ┌───────────────┐
                                         │ openpst-text  │ (Unicode folding,
                                         └───────────────┘  HTML5 entities)

  Test bench, not part of the app: crates/pstlab (pstop / PST Lab GUI / scripts) ──► openpst-rs
```

### Workspace Crates

| Crate / Path | Responsibility | Key Exports / Modules |
|---|---|---|
| `crates/openpst-rs` | **The app's PST engine** (pure Rust, `forbid(unsafe_code)`): Unicode PST reader, atomic crash-journaled in-place writer, folder and message operations, cross-PST copy, search, RTF→HTML, SCANPST-style `check`, `verify`, and the `fix` repairs R1–R14. Port of the original OpenOutlook C engine, verified byte for byte against it. See [crates/openpst-rs/README.md](crates/openpst-rs/README.md) | `ndb`, `ltp`, `msg`, `wr`, `edit`, `ops`, `folders`, `xcopy`, `check`, `fix`, `api` |
| `crates/openpst-text` | Unicode search folding (`fold_char` / `fold_str`) and HTML5 named entities (`html_entity`), used by the engine and by message-list sorting | `src/lib.rs` |
| `crates/pstlab` | Engine test bench: `pstop` (run an operation script on a PST copy), PST Lab GUI (`--features gui`) with headless GUI tests, and the >8 GB / size-boundary / ScanPST scripts. See [crates/pstlab/README.md](crates/pstlab/README.md) | `src/lib.rs`, `src/bin/*`, `scripts/*` |
| `crates/oo-ipc` | `wasm32`-compatible shared IPC DTO crate (`EnvInfo`, `StoreSummary`, `DataFileRow`, `ActionResult`, `CreateFolderResult`, `TransferResultDto`, `OAuthConfigStatus`, `SyncSummary`, `JunkListsSummary`, `ComposeAttachmentDto`, `DraftComposeData`, `SaveDraftResult`, `SpellTextSegment`/`SpellCheckResult`, `AppLogEntry`/`AppLogSnapshot`, `AccountAuthState`, `LIST_COLUMN_KEYS` / `LIST_DEFAULT_VISIBLE` / width bounds) shared across `oo-domain`, `openoutlook-desktop`, and `oo-ui-wasm` | `src/lib.rs` |
| `crates/oo-domain` | Domain models (`AccountConfig`, `CalendarEvent`, `CalendarSummary`, `ReminderItem`, `ContactItem`, `ContactFolderSummary`, `FlagStatus`, `FolderRole`), `AppSettings`, `OutlookOptions`, `TrustCenterSettings`, `UiState` (atomic UI preferences replacing `localStorage`), shared `display` formatters, `message_view` list arrangement & neighbor selection, `calendar_view` grid/overlap layout & form normalization, `contacts_view` folded sort & A–Z jump map, `RecentRecipientsStore` & field-editing helpers, `FolderOrderStore`, `RemindersStateStore`, XDG/AppData `AppPaths` | `models.rs`, `settings.rs`, `ui_state.rs`, `display.rs`, `message_view.rs`, `calendar_view.rs`, `contacts_view.rs`, `paths.rs`, `recipients.rs`, `folder_order.rs`, `reminders.rs` |
| `crates/oo-auth` | OAuth 2.0 PKCE (`S256`) + ephemeral loopback redirect server (`localhost/callback` for Microsoft, `127.0.0.1/callback` for Google), `TokenManager` with serialized refresh, `OsSecretStore` (`oo7` D-Bus Secret Service on Linux; Win32 `CredWriteW`/`CredReadW` with 2,000-byte chunking on Windows) | `src/lib.rs` |
| `crates/oo-graph` | Microsoft Graph REST client: Mail folders/delta sync, `$batch` (chunked at 20 requests with `Retry-After` backoff), server-side drafts & `createUploadSession` chunked uploads (> 3 MiB), MIME download/import, message copy, Calendar CRUD (`calendarView` with `Prefer: outlook.timezone="UTC"`), `reminderView` / `dismissReminder` / `snoozeReminder`, Contacts/Folders CRUD & Contact Photo download/upload (`GET`/`PUT /photo/$value`), `PermanentDeleteGuard` | `client.rs`, `models.rs` |
| `crates/oo-gmail` | Gmail REST API client: label mapping, message listing, history (`users.history`), `format=minimal/full/raw`, attachment parts, raw MIME import (`neverMarkSpam=true`), server-side drafts, send, RFC 2822 MIME builder with inline `cid:`, `Bcc`, header-injection guard (no size cap in the builder; uploads check 25 MB with `ensure_gmail_size`) | `client.rs`, `mime.rs`, `models.rs` |
| `crates/oo-mirror` | Local offline mailbox mirror combining `<email>.pst` + `<email>.sync` SQLite WAL database (`folders`, `messages`, `pending_ops`, `tombstones`), sync window (default 12 months, 0 = all) with per-folder Graph delta tokens and the Gmail history ID, server-removal reconcile, Gmail label copies (`set_label_copies`, `id|label` rows), optimistic local mutations, role-aware `internet_message_id` move deduplication (`find_movable_by_internet_message_id`, keeping both Sent and Inbox copies for self-sent mail), and `remote_id` rebinding | `src/lib.rs`, `sync_db.rs` |
| `crates/oo-html` | HTML5 email sanitizer (`kuchikiki`), Trust Center image/pixel/byte validator (`validate_image`, `MAXIMUM_IMAGE_BYTES`, `MAXIMUM_IMAGE_SOURCES`), CSS tracking-beacon & `@media print` filter, `@media (prefers-color-scheme: dark)` stripper + `color-scheme: light only` injection, `cid:` → `oo-img` rewriter, compose HTML sanitizer (`sanitize_compose_html_for_editor` proxying safe remote `https://` images via `oo-img://` + `data-oo-remote-src`), outgoing compose `data:`→`cid:` extraction / remote-image restoration / `<p>` normalization / HTML↔plain-text & signature/table builders (`compose.rs`), safe link parser (`http`/`https`/`mailto` only), phishing check for hidden or mismatched link destinations (`SanitizeStats.phishing_warning`) | `src/lib.rs`, `src/image.rs`, `src/compose.rs` |
| `crates/oo-junk` | 20-rule Hotmail Junk Cleaner & Inbox Cleaner engine, Safe Senders/Recipients & Blocked Senders/Domains/TLDs (with unified UI tab add/remove normalization), From-line keywords, Outlook `.txt` import/export, read-only `.ost` junk list importer, cleaner activity log | `config.rs`, `rules.rs`, `lists.rs`, `ost_import.rs` |
| `crates/oo-spell` | Offline spell-checking engine with Unicode/UTF-16 tokenizer, Outlook proofing filters (uppercase, digits, URLs/emails/paths, repeated words, main-dict-only), atomic `0600` `openoutlook-rust-custom-dict.txt`, native Windows `ISpellChecker` COM backend, pure-Rust Linux dictionary backend, and deterministic memory test backend | `lib.rs`, `tokenizer.rs`, `custom_dict.rs`, `backend_win.rs`, `backend_linux.rs`, `backend_noop.rs` |
| `apps/desktop/src-tauri` | Modular Tauri v2 backend host (`main.rs` + 9 feature modules under `commands/`), multi-store `StoreRegistry`, persistent 2 MiB rotating `app_log.rs` (`openoutlook-rust.log` with secret redaction & auth-expiry classification), Rust-side active message cache, 30s spam-check result cache, dedicated reminder poller + auto-popup/auto-close, background sync scheduler, cross-store transfer engine, async `oo-img` URI scheme, single-instance lock, multi-window capabilities | `main.rs`, `app_log.rs`, `commands/{accounts,calendar,compose,junk,mail,people,scheduler,settings,ui}.rs`, `sync_engine.rs`, `remote_img.rs`, `tray.rs`, `gpu_select.rs`, `sample_pst.rs`, `secret_probe.rs`, `build.rs` |
| `apps/desktop/ui-wasm` | Shared Leptos 0.7 (CSR) Rust-WASM UI bundle (`oo_ui_wasm_bg.wasm`) powering **100% of the UI across all 4 windows**: Core 3-Pane Mail Shell (`mail_shell/{mod,state,drag,tree,list,columns,reader,actions,events}.rs`), Main Window Dialogs & Backstage (`main_dialogs/{mod,movecopy,junk,accounts,options}.rs`), 4-tab Compose (`compose.rs` + `compose_dom.rs`), Calendar workspace (`calendar.rs`), People workspace + Photo Upload (`people.rs`), Popout Message Reader (`reader.rs`), Reminders popout (`reminders.rs`), and pure-Rust sandboxed iframe link bridge (`tauri.rs`) (`scripts/build-wasm-ui.{ps1,sh}`) | `src/{lib,tauri,reminders,reader,people,calendar,compose,compose_dom}.rs`, `src/mail_shell/*.rs`, `src/main_dialogs/*.rs` |
| `apps/desktop/frontend` | Thin zero-bundler HTML/CSS Classic Outlook shell + compiled `wasm/` bundle (zero `localStorage`, zero handwritten app JS — only 13 lines / 491 bytes of `wasm/boot-*.js` ES module loaders across all 4 windows) | `index.html`, `styles.css`, `compose.html`, `reader.html`, `reminders.html`, `wasm/boot-*.js`, `wasm/oo_ui_wasm*` |

---

## 3. Storage, Synchronization & Data Integrity

### 3.1 Simultaneous Multi-Store Mounting (`StoreRegistry`)
`AppState::stores` holds a `StoreRegistry` mounting all open mailboxes and archive files concurrently:
- **Cloud Account Mirrors (`acct:<account_id>`):** Opened read-write (`AccountMirror`), stored under `<data_dir>/rust-mirrors/<sanitized_email>.pst` + `.sync`.
- **User PST / OST Archives (`pst:<path>`):** Opened **read-only by default** (`allow_editing: false`). Users may explicitly opt into editing Unicode-512 `.pst` files via **Account Settings → Data Files → Settings → Allow Editing** (with an optional automatic `.bak` backup before enabling writes). `.ost` and legacy ANSI `.pst` files remain strictly read-only.
- **Sample PST (`sample`):** Temporary synthetic PST created on demand with realistic HTML, `cid:` banners, tracking beacons, and junk test cases, cleaned up automatically on `Drop`.
- **Store & Folder Ordering:** Root stores are reorderable via pointer drag (`settings.store_order`); child folders within any parent are reorderable via pointer drag and persisted atomically to `openoutlook-rust-folder-order.json`.

### 3.2 Atomic Crash-Journaled PST Writes (`openpst-rs`)
Every write operation in `openpst-rs` is a single atomic transaction:
1. Original byte ranges about to be overwritten are flushed to `<file>.journal`.
2. Header is marked `fAMapValid = 0`, data/B-tree/allocation-map pages are written, final header is written & flushed, and the journal is deleted.
3. Interrupted writes are rolled back automatically on next writable open.
4. Exclusive `.lck` lock files prevent concurrent writers from corrupting the same store.
5. Built-in **Check & Repair** exposes `Pst::check`, `Pst::verify` and `Pst::fix` (repairs R1–R14) directly from the UI.
6. No message or attachment size cap: a single value may be up to 4 GiB (the data tree's 32-bit size); larger values are refused before anything is written. Files over 8 GB are tested (SCANPST clean; byte-identical with the C engine when it was compared). Upload limits (25 MB) apply only when sending to Gmail / Outlook.com.

Full engine documentation: [crates/openpst-rs/README.md](crates/openpst-rs/README.md).

### 3.3 Cloud Synchronization & Background Scheduler
`spawn_background_sync_scheduler` runs a 4-second ticker loop inside Tokio without blocking the UI:
1. **4-Second Detached Outbox Push (`push_pending_ops_detached`):** Reads queued optimistic local mutations (read/unread, flag/unflag, move, delete) directly from SQLite `.sync` and pushes them to Microsoft Graph (`$batch` of 20) or Gmail without unmounting mirrors or flickering the UI.
   - **Exchange Online Move ID Rebinding:** Because Microsoft Graph assigns a brand-new opaque `id` when moving a message via `POST /me/messages/{id}/move`, `push_pending_ops` captures the returned new `id` from each `$batch` response and immediately rebinds `sync_db.update_message_remote_id(...)`. As a second layer of defense, `AccountMirror::apply_remote_messages` deduplicates incoming messages by `internet_message_id` whenever a server-side move altered `remote_id`.
2. **Two-Phase Startup Sync & 32-Second Incremental Inbox Poll (`refresh_inbox_remote`):** Right after stores mount on startup, Phase 1 runs `refresh_inbox_remote` across cloud accounts using stored Graph Inbox `delta:` tokens and Gmail `historyId`s so brand-new mail, read/flag updates, **and** server-side deletions/moves apply in ~1–3s (falling back to top-20 new-mail fetch if a token is missing/expired), emitting `store-updated` immediately per account. Phase 2 immediately runs a full sync across all remaining folders, Calendar, Contacts, and any expired-token reconciliation instead of waiting for the first periodic tick. Between full syncs, the 32-second Inbox check reuses the same incremental delta/history path.
3. **Post-Send Targeted Refresh:** Sending an email immediately triggers `refresh_sent_items_remote` on the sending account plus targeted `+4s` and `+12s` Inbox polls on any other locally connected account whose email matches a recipient.
4. **Configurable Full Background Sync:** Runs every `options.new_mail_check_minutes` (default `1` min, configurable `1–60` min in **Options → Advanced**).
5. **Periodic Reminders Poll:** Runs `reminderView` across connected Microsoft accounts at startup (`~12s`) and every `options.reminder_check_minutes` when `options.show_reminders` is enabled.
6. **Background Junk Maintenance:** Runs 5-minute Safe/Blocked Senders enforcement and optional scheduled Junk Auto-Clean when opted in.

### 3.4 Cross-Store Move & Copy Engine (`transfer_messages`)
Supports moving or copying selected messages between **any** combination of Microsoft Graph, Gmail, and local editable PST stores:
- **Same-Store Move / Copy:** Native mirror move (outbox-queued), Graph `POST /me/messages/{id}/copy`, Gmail label add (the local copy is mapped as `id|label`), or `openpst-rs` `move_messages`/`copy_messages`.
- **Any Source → Local Writable PST:** Uses `Pst::copy_messages_to` for lossless MAPI property, named-property, and attachment transfer.
- **Any Source → Microsoft Graph / Gmail:** Downloads canonical RFC 2822 MIME (`GET /me/messages/{id}/$value` or Gmail `format=raw`) or synthesizes RFC 2822 MIME from the PST message + attachments, imports via Graph `POST /me/mailFolders/{id}/messages` (`text/plain` base64 MIME + `isRead` patch) or Gmail `POST /users/me/messages/import?internalDateSource=dateHeader&neverMarkSpam=true`, and mirrors the new item into the destination's local `.pst` + `.sync`.
- **Strict Commit-Before-Delete Invariant:** Destination writes must succeed before any original is removed from the source; cloud moves always route source originals to Deleted Items / Trash rather than permanent deletion.
- **Size limits only at upload:** a message over 25 MB fails only itself when imported into Gmail / Outlook.com, and stays in the source, also on a move.

### 3.5 Mirror = Replica of the Online Mailbox
- **Window:** Account Settings → Email → "Mail to keep offline" (1 / 3 / 6 / 12 / 24 months, All; default 12). `set_account_sync_window` saves it. Changing it restarts change tracking, and a shorter window removes older local copies (local only, after a confirm).
- **Microsoft (Graph delta):** each folder runs a `messages/delta` round from the window's start. The link is stored in `folders.delta_token`: `next:` while a round is in progress (resumes after every page), `delta:` when it is finished. Up to 20 pages per folder per sync. `@removed` entries delete the local copy unless a local change is pending. When a folder's first round finishes, `reconcile_folder` clears leftovers.
- **Gmail (one copy per label, like Outlook):** a message is stored once per mapped label folder (`<gmailId>|<labelId>`); Trash and Spam show it only there. The first pass lists every label within the window and reconciles. Later syncs apply `users.history` from the stored history ID (`gmail_history_id` meta); an expired history means a new full pass. Up to 500 full downloads per sync. Local moves swap labels.
- **Attachments:** both providers store every attachment and inline picture (no size cap below 4 GiB).

---

## 4. Security, Privacy & HTML Rendering Pipeline

### 4.1 Reading Pane Sandboxing & Async `oo-img` URI Scheme
1. Raw message HTML passes through single-pass `oo_html::sanitize_email_html_progressive`:
   - Strips `<script>`, `<iframe>`, `<object>`, `<embed>`, `<form>`, event handlers (`on*`), `javascript:`/`vbscript:` URLs, and meta-refresh redirects.
   - Strips `@media (prefers-color-scheme: dark)` CSS blocks and injects `<meta name="color-scheme" content="light only">` + explicit light-canvas baseline so newsletters render legibly even when the host OS is in Dark Mode.
   - Filters tracking pixels (`<= 2×8` px or CSS-sized beacons), `@media print` background beacons, and empty-element CSS URL beacons (`#_two50`, etc.).
   - Rewrites inline `cid:`/`data:` images into `ServedImageSlot::Ready` and (when approved by Trust Center) safe remote image URLs into `ServedImageSlot::PendingRemote` slots under per-message 128-bit random hex tokens — so `read_message` returns immediately from the local PST without blocking on network I/O or parsing HTML twice:
     - Linux/macOS: `oo-img://localhost/msg/<32-hex-token>/<idx>`
     - Windows (WebView2): `http://oo-img.localhost/msg/<32-hex-token>/<idx>`
2. The sanitized document renders inside `<iframe id="reader-frame" sandbox="allow-same-origin" referrerpolicy="no-referrer">` with an embedded strict CSP (`default-src 'none'; img-src <oo-img-origin>; style-src 'unsafe-inline';`). Scripts stay disabled (no `allow-scripts`, no popups, no navigation). `allow-same-origin` only lets the app's own Rust-WASM code listen to clicks inside the frame.
   - **Links:** `tauri::wire_email_frame_links_dyn` (`ui-wasm/src/tauri.rs`, used by the reading pane and the popout reader) catches clicks (and middle-clicks): `http`/`https` go to `open_external_url` (default browser; Rust re-checks the scheme), `mailto:` opens a new message. Each link gets a tooltip with its address. Nodes inside the frame belong to the frame's own window, so the handler casts them with `unchecked_ref` and checks `node_type()`; wasm-bindgen's `dyn_ref` is an `instanceof` test against the main window and is always false there (this broke every link click from `v0.1.26` to `v0.1.34`).
   - **Allowed links:** the sanitizer keeps an `<a href>` only through `oo_html::try_parse_link`: `http`, `https` and `mailto` (no `tel:`, `javascript:` or others), no user:password, at most 2,048 characters. Tabs and line breaks inside the address are dropped first, as browsers do (bulk mailers wrap long tracking links across lines); any other control character rejects the link.
   - **Phishing warning:** when a `<base>` address would complete relative links (a way to hide the destination; the sanitizer strips `<base>`, so those links stay dead) or a link's text shows a web address on another site than its target, a red bar above the message says so (`#phish-bar`, popout `#r-phish-bar`).
3. **Async `oo-img` Handler & Caches:** Registered via `register_asynchronous_uri_scheme_protocol`. `ImageCache` holds bounded per-message slots (max 24 messages / 64 MiB) plus per-message atomic byte (32 MiB) and pixel (`DecodedPixelBudget`, 64M px) budgets; `RenderedMessageCache` (16-entry LRU keyed by `(store_id, msg_nid, load_external, render_epoch)`) makes revisiting recent emails sub-millisecond and invalidates immediately on settings, Trust Center, junk-list, draft, or store mutations. Every served image carries `X-Content-Type-Options: nosniff` and `Cache-Control: private, max-age=300`.
4. **Trust Center, Pooled SSRF Guard & Remote Cache (`remote_img.rs`):** External images are blocked by default unless the sender/domain is trusted (or matches Safe Senders/Recipients when enabled) or the user clicks **Download Pictures**. Uncached remote images stream asynchronously per-image on Tokio through a single shared HTTP/2 + TLS keep-alive `reqwest::Client` backed by `PublicOnlyDnsResolver` (60s verified-public-IP DNS cache with 4s lookup timeout rejecting loopback, RFC 1918, link-local, CGNAT, and ULA IPs with no DNS rebinding), enforcing redirect/byte/pixel caps and magic-byte image validation (`validate_image`), and caching results in `RemoteImageCache` (64 MiB / 512 URLs, 60s negative cache for failed URLs, and lost-wakeup-free `tokio::sync::watch` in-flight deduplication).

### 4.2 Secrets & Config Isolation
- **OAuth Tokens:** Stored exclusively in the OS Credential Store (`OpenOutlookRust` service/target namespace). Debug implementations redact all secrets and tokens.
- **OAuth App Credentials:** Optional `openoutlook-oauth.json` (gitignored) can be compiled into `OUT_DIR/embedded_oauth.json` at local build time or supplied at runtime via `~/.config/OpenOutlook/openoutlook-rust-oauth.json`. Public repository checkouts contain **zero** client secrets.
- **Isolated Config Paths (`~/.config/OpenOutlook/` on Linux, `%APPDATA%\OpenOutlook\` on Windows):**
  All Rust config files use an explicit `openoutlook-rust-*` prefix with `0600` atomic write-rename persistence so they never overwrite a co-installed original OpenOutlook configuration:
  - `openoutlook-rust-settings.json` (accounts, store order, PST list, `OutlookOptions`, `TrustCenterSettings`)
  - `openoutlook-rust-oauth.json` (optional user OAuth client override)
  - `openoutlook-rust-junk-lists.json`, `openoutlook-rust-junk-keywords.json`, `openoutlook-rust-junk-cleaner.json`, `openoutlook-rust-inbox-spam-check.json`
  - `openoutlook-rust-recent-recipients.json` (max 500 recent recipients per account)
  - `openoutlook-rust-folder-order.json` (per-parent child folder order)
  - `openoutlook-rust-reminders-state.json` (dismissed keys & active snooze deadlines, 120-day pruning)
  - `openoutlook-rust-ui-state.json` (theme, list density, sort field/dir, date grouping, reader zoom, splitter widths, `folder_pane_mode` (`normal`/`condensed`/`off`), main window position/size/maximized geometry with multi-monitor validation, message-list column order, widths and chosen fields, collapsed stores/folders, calendar/people view modes — shared live across all windows)
  - `openoutlook-rust-custom-dict.txt` (user custom spelling dictionary, one word per line, atomic `0600`)
  - State logs: `~/.local/state/OpenOutlook/openoutlook-rust-junk-cleaner.log` and `openoutlook-rust-crash.log` (panic hook with backtraces)

---

## 5. Junk Cleaner & Inbox Cleaner Engine (`oo-junk`)

Implements a 20-rule inspection suite (the 19 OpenOutlook rules plus `SpamScore`) with separate rule configurations for **Junk Cleaner** (scanning `Junk Email` → `Deleted Items`) and **Inbox Cleaner** (scanning `Inbox` → `Junk Email` with non-destructive tick-box review):
- **Immediate Precedence:** Safe Senders, Safe Recipients, and Contacts (when `trust_contacts` is enabled) always bypass immediately; Blocked Senders, Blocked Domains, and Blocked TLDs match immediately.
- **Core 6 Rules:** `NotToMe`, `MissingTo`, `WithBcc`, `OnBehalfOf`, `HighImportance`, `Flagged`.
- **Header & Subject 14 Rules:** `Unauthenticated` (`spf`/`dkim`/`dmarc`/`compauth`), `FakeSenderAddress`, `Impersonation` (32 built-in brand profiles + custom brands), `HiddenText` (zero-width / bidi characters), `Invitations` (`text/calendar`), `Crowd`, `ForeignScript`, `UsernameInSubject`, `EmojiSubject`, `Bulk` (`BCL` ≥ the **bulk cutoff**, picked 1–9 under File → Junk & Security, default 5), `SpamScore` (Microsoft rated as spam: `X-MS-Exchange-Organization-SCL` or the `SCL:` field of `X-Forefront-Antispam-Report` ≥ 5; on by default for Junk and Inbox), `FreeMail`, `RandomCode`, `RandomMailer` (`X-Mailer` entropy/domain correlation).
- **From-Line Keyword Scoring:** Case-insensitive keyword list with configurable threshold and external text-editor support. Message list right-click → **Junk: Add Junk Keyword…** opens a dialog prefilled with the sender's display name, address and `@domain` (no `@domain` for shared webmail domains such as gmail.com); the edited lines are added by `add_junk_keywords` (duplicates skipped, default weight 35).
- **Interoperability:** Outlook `.txt` list import/export, read-only `.ost` junk-list extraction, and 1-click read-only import from original OpenOutlook config files.

---

## 6. Classic Microsoft Outlook UI / UX Specification

### 6.1 Navigation Shell & Contextual Ribbon
- **Top Bar:** Quick Access Toolbar (`Send/Receive`, `New Email`, `Delete`), centered Outlook Search bar with scope selector (`All data and mailboxes`, `Current folder`, `Include message bodies`), Light/Dark theme pill, and Account avatar button.
- **Far-Left Module Rail (`46px`):** `Mail`, `Calendar`, `People`, `Flagged / To Do`, and bottom `File / Settings` shortcut.
- **Contextual Ribbon:** Dynamically adapts to the active module while keeping `File` pinned:
  - **Mail:** `Home`, `Send / Receive`, `Folder`, `View`, `Help`.
  - **Calendar:** `Home` (*New Appointment*, *New Meeting* | *Today*, *Next 7 Days* | *Day*, *Work Week*, *Week*, *Month* | *Refresh*, *Reminders* with live count).
  - **People:** `Home` (*New Contact* | *People*, *List* | *E-mail*, *Meeting* | *Edit*, *Delete*, *Refresh*).
- **Status Bar:** Live status message, clickable `🔔 N Reminders` pill (when reminders are due), item count, sync status timestamp, and Reading Pane zoom slider (`75%–150%`).
- **Draggable Modals:** Every modal dialog across main and compose windows is draggable by its `.modal-header` with viewport clamping.

### 6.2 Mail Workspace (`#view-mail`)
- **3 Resizable Panes:** Folder Pane (`--w-folders`), Message List (`--w-list`), Reading Pane (flex).
- **Folder Pane:** Multi-store tree supporting **Normal**, **Condensed** (`120px` narrow mode with slim 6px scrollbar, compact padding/indentation, zero wasted leaf-chevron gap, and full click/drag/tooltip support), and **Off (Hide)** via **View → Folder Pane ▾** or the header `«`/`»` toggle (persisted as `folder_pane_mode` in `UiState`), with independent click-to-select root name (enabling top-level **New Folder**) and click-chevron / double-click collapse, `+ PST` quick attach, right-click folder menus, child folder drag-to-reorder, and Pointer-Event message drag (left-drag = Move, `Ctrl`+left-drag = Copy, right-drag = **Move Here / Copy Here / Cancel** popup).
- **Message List:** `All` / `Unread` tabs, Single-Line Grid & Compact 2-Line density modes, date grouping (`Today`, `Yesterday`, `This Week`, `Last Week`, `This Month`, `Last Month`, `Older`), sortable columns (`From`, `Subject`, `Received`, `Size`), bulk checkboxes, resizable and reorderable columns (drag a header divider to resize, double-click it for the default width, drag a header to move it, right-click the header to reset; saved as `list_columns` / `list_column_widths` in `UiState` and applied by `mail_shell/columns.rs` as one generated grid style, so rows are never rebuilt), a **Field Chooser** (View ribbon, or right-click the header; per-column "Remove Column") for To, Cc, Sent, Importance (red `!` high, blue `↓` low), Conversation and Message Class from the PST contents table, all sortable, saved as `list_visible_columns` (Subject always shown, In Folder automatic in search), Inbox Spam Check infobar with hover tooltips, and **"Load 100 more"** pagination footer. Keyboard moves (`↑` / `↓`, `Home` / `End`) scroll the list only when the selected row would leave view, and only as far as needed (`mail_shell/state.rs::scroll_row_into_view`, `block: nearest`). Right-click a message for Reply / Forward, read state, flag, move / copy, delete, the Junk actions (Block Sender, **Add Junk Keyword…**, Never Block…, Not Junk, Junk E-mail Options), Export as EML and Message Properties. Selection follows Outlook: a plain click selects only the clicked message (it clears every tick, including the spam scan's), `Ctrl`+click toggles, `Shift`+click extends; ribbon and keyboard actions act on the ticked messages, or on the open message when none are ticked. Spam hits stay highlighted and the infobar buttons act on them when nothing is ticked.
- **Keyboard:** the classic Outlook map (table in [README.md](README.md#keyboard-shortcuts-classic-outlook)): `Ctrl+R` / `Ctrl+Shift+R` / `Ctrl+F` respond, `Ctrl+E` / `F3` search, `Ctrl+D` / `Shift+Delete` delete, `Backspace` archive, `Insert` flag, `Ctrl+Alt+J` junk, `Ctrl+Shift+V` / `Ctrl+Shift+Y` move / copy, `Ctrl+Y` go to folder, `Ctrl+1/2/3` modules, `F9` / `Shift+F9` sync. Message-list keys work only while Mail is shown; module-creation keys (`Ctrl+Shift+M/A/Q/C`) work from any view. Every key reuses the matching ribbon handler, so a key and its button always behave the same.
- **Reading Pane & Popout Reader:** Utility bar (`Plain text`, `Open window`, `Edit draft`, `More ▾`), Respond buttons (`Reply`, `Reply All`, `Forward`), attachment chips (`Save As…`, `Open` blocking 41 risky executable/container/script extensions; temp `openoutlook-att-*` dirs >24h old auto-cleaned on startup), phishing, Trust Center & Junk infobars, and standalone `reader.html` popout window on double-click.
- **Instant selection & non-blocking pipeline:** `read_message` returns immediately from local PST / `RenderedMessageCache` while approved remote images stream progressively through async `oo-img`; `set_message_state`, `get_arranged_messages`, `delete_messages`, `move_messages`, `set_pst_editable_mode`, `save_attachment`, `open_attachment`, `export_message_eml`, `load_draft_for_compose`, and `load_reply_forward_data` run `async` + `spawn_blocking` off the UI thread; `reconcile_tray_indicator` uses `Pst::unread_nids` (zero message-node opens) and dispatches tray/taskbar UI updates lock-free via `app.run_on_main_thread(...)`; background spam/junk scans chunk `state.stores` locks (10–20 messages per slice, rule evaluation outside the lock); WASM per-render listeners use deferred-drop `tauri::ClosureBag` (preventing closure leaks); and `openMessage` uses O(1) active-row toggling plus a `readSeq` stale-response guard with no serializing queue. "Mark as read when selection changes" applies only to messages that were shown.

### 6.3 Compose Window (`compose.html`, Rust-WASM `oo-ui-wasm/src/compose.rs`)
- **4-Tab Classic Ribbon:** `Message`, `Insert` (Table, Pictures, Link, Horizontal Line, Date & Time, Signature), `Format Text` (HTML / Plain Text toggle, Font/Size/Color/Highlight, Alignment/Indent/Lists, Quick Styles, HTML Source), and `Options` (Bcc toggle, High/Low Importance).
- **Single-Spaced Default Editor:** `defaultParagraphSeparator = div` with zero default `<p>`/`<div>` margins in both editor and outgoing HTML.
- **Inline Image Handling:** Clipboard paste (`Ctrl+V` including WebKitGTK `blob:` normalization to `data:`/`cid:`), click-to-select corner resize handle + `25% / 50% / 75% / 100%` presets.
- **Attachments:** Native multi-file picker, drag-and-drop overlay, Graph `createUploadSession` automatic chunking (> 3 MiB), Gmail 25 MB MIME cap warning, and lossless attachment preservation on **Forward** and **Edit Draft**.
- **Recipient Intelligence:** Live autocomplete dropdown on `To`/`Cc`/`Bcc` (Contacts + Recent Recipients), draggable **Select Names: Contacts** modal, and **Check Names** (`Ctrl+K` + pre-Send resolution modal).

### 6.4 Calendar & Reminders (`oo-ui-wasm/src/calendar.rs`, `reminders.html` + `reminders.rs`)
- **Left Sidebar (`248px`):** Two stacked mini-month calendars (`‹`/`›` month navigation, bold event days, Today ring & active range highlight) + **My Calendars** (account picker + color-coded calendars).
- **Main Surface:** `Today`, `‹`, `›`, dynamic heading, view switcher (`Day`, `Work Week`, `Week`, `Month`), Month 7-column grid, and 24-hour timed grids with sticky day headers, All-Day strip, work-hours shading (`calendar_work_start`–`calendar_work_end`), live red current-time line, overlap side-by-side column layout, click-to-edit, and double-click-to-create.
- **Appointment / Meeting Modal (`#cal-editor-modal`):** Full Graph CRUD (`subject`, `attendees`, `location`, `start`/`end` UTC normalized, `is_all_day`, `reminder`, `show_as`, `notes`).
- **Popout Reminders Window (`reminders.html`):** Always-on-top `540×430` singleton window showing selected reminder header, Subject / Due-in table with live 1-minute overdue refresh, **Dismiss All**, **Open Item** (focuses main window & jumps Calendar to that date), **Dismiss**, and **Snooze** (`5 minutes` to `1 week`). Closing with `X` hides the popup without dismissing reminders.

### 6.5 People / Contacts (`oo-ui-wasm/src/people.rs`)
- **4-Column Classic Layout:**
  1. **My Contacts Pane (`210px`):** Microsoft account picker + Contact Folders tree (`list_contact_folders`).
  2. **A–Z Jump Bar (`26px`):** `123`, `a`–`z` vertical jump controls.
  3. **Contact List (`310px` in People mode / full width in List mode):** Live `Search People` filter, count badge, lazily loaded Graph contact photos (`get_contact_photo` with concurrency 4 & `validate_image` check, falling back to colored initials), or sortable 5-column table (`Full Name | Company | Job Title | E-mail | Phone`).
  4. **Contact Details Card (People mode):** `82px` avatar, `24px` Display Name, Job Title / Company, quick-action buttons (**Send Email** → opens Compose with `?to=`, **Meeting** → opens Calendar New Meeting modal prefilled with attendee email or `"Meeting with <Name>"` when no email is stored, **Edit**, **Delete**), clickable email addresses, phone breakdown, and Notes.
- **Contact Editor Modal (`#contact-editor-modal`):** Full Graph CRUD (`given_name`, `surname`, `display_name`, `company`, `job_title`, `emails`, `mobile_phone`, `business_phones`, `home_phones`, `notes`), automatically syncing the in-memory Compose autocomplete directory.

### 6.6 File Backstage, Account Settings & Outlook Options
- **File Backstage (`#backstage`):** Classic left blue rail (`Info`, `Open & Export`, `Save As`, `Save Attachments`, `Print` | `Office Account`, `Junk & Security`, `Options`, `Exit`) and Account Information tiles.
- **Account Settings (4 Tabs):** `Email` (New / Repair / Set Default / Remove / Reorder), `Data Files` (New empty PST / Add / Settings / Allow Editing opt-in / Check & Repair / Remove / Open File Location), `Junk Cleaner`, `Inbox Cleaner`.
- **Outlook Options:** Classic category rail (`General`, `Mail` + Reading Pane / Editor Options / Signatures sub-dialogs, `Calendar`, `Search`, `Advanced` including **Display & GPU Rendering**, `Trust Center`) with `OK / Cancel / Esc`.

### 6.7 System Tray Indicator, Taskbar/Dock Badge & Linux Multi-GPU Binding
- **System Tray & New-Mail Indicator (`apps/desktop/src-tauri/src/tray.rs`):** Persistent Tauri v2 tray icon (`libayatana-appindicator3` on Linux, native tray on Windows/macOS) with an anti-aliased top-right red notification badge whenever incremental sync imports unread Inbox mail (`PullStats.imported_unread_nids`), dynamic tooltip, and tray menu (**Open Inbox**, **Send / Receive All**, **Clear New Mail Indicator**, **Quit OpenOutlook**). Automatically clears tracked items when read, deleted, moved, or junked (locally or remotely), and toggles live with `options.taskbar_envelope_icon`.
- **Taskbar / Dock Unread Badge:** Persistent pure-Rust `zbus` session D-Bus publisher on Linux emitting `com.canonical.Unity.LauncherEntry.Update` (`application://openoutlook-rust.desktop`, `count`, `count-visible`) for live Inbox unread count across mounted accounts; native `set_badge_count` on macOS and `set_overlay_icon` on Windows.
- **Linux Multi-GPU WebKitGTK Binding (`apps/desktop/src-tauri/src/gpu_select.rs`):** Dynamically discovers `/sys/class/drm/renderD*` and `/proc/driver/nvidia/gpus/*/information` before GTK/WebKit starts — independent of PCIe slot or device numbering. Persists `webkit_gpu_preference` (`"auto"`, `"pci:vvvv:dddd"`, `"uuid:GPU-..."`, `"system"`) and `webkit_disable_dmabuf_on_nvidia_wayland` in `openoutlook-rust-settings.json`, falls back to the active display-connected GPU if a saved GPU is absent, and on multi-GPU NVIDIA hosts sets `WEBKIT_WEB_RENDER_DEVICE_FILE`, `WEBKIT_DISABLE_DMABUF_RENDERER=1`, and `GDK_BACKEND=x11` (clearing `EGL_PLATFORM=wayland`) so `WebKitWebProcess` renders cleanly via XWayland on the desktop GPU while keeping headless compute/LLM GPUs at `0 MiB`.

---

## 7. Tauri IPC Command Surface Summary

| Domain | Registered Commands (`apps/desktop/src-tauri/src/commands/`) |
|---|---|
| **Environment, UI State & Settings** (`settings.rs`, `ui.rs`) | `get_env_info`, `get_gpu_info`, `get_settings`, `save_outlook_options`, `import_original_openoutlook_options`, `get_ui_state`, `update_ui_state`, `exit_app`, `probe_secret_store` |
| **Accounts & OAuth** (`accounts.rs`) | `list_accounts`, `get_oauth_config_status`, `save_oauth_config`, `start_oauth_signin`, `set_default_account`, `reorder_accounts`, `open_account_mirror`, `remove_account`, `sync_account`, `set_account_sync_window` |
| **Stores & PST/OST** (`accounts.rs`) | `mount_all_stores`, `list_mounted_stores`, `list_data_files`, `create_new_pst`, `create_sample_pst`, `open_pst_by_path`, `open_pst_readonly`, `set_pst_editable_mode`, `open_file_location`, `repair_pst_store`, `check_pst_health`, `set_active_store`, `reorder_stores`, `detach_store` |
| **Mail, Folders & Transfer** (`mail.rs`, `ui.rs`) | `get_folders`, `get_messages`, `get_arranged_messages`, `search_messages`, `search_arranged_messages`, `arrange_message_list`, `rearrange_active_messages`, `update_cached_message_state`, `compute_neighbor_selection`, `read_message`, `set_message_state`, `delete_message`, `delete_messages`, `move_message`, `move_messages`, `transfer_messages`, `get_folder_orders`, `reorder_child_folders`, `create_folder`, `rename_folder`, `delete_folder`, `empty_deleted_items`, `load_more_folder_messages`, `save_attachment`, `open_attachment`, `export_message_eml`, `get_message_properties`, `get_folder_properties`, `open_message_window`, `open_external_url` |
| **Compose & Recipients** (`compose.rs`, `ui.rs`) | `open_compose_window`, `get_recipient_directory`, `suggest_recipient_input`, `filter_recipient_book`, `edit_recipient_field`, `check_recipient_names`, `remove_recent_recipient`, `inspect_attach_file`, `load_draft_for_compose`, `load_reply_forward_data`, `convert_compose_body`, `build_compose_signature_html`, `build_compose_table_html`, `preflight_compose_send`, `save_compose_draft`, `send_compose_message`, `close_compose_window` |
| **Calendar, Reminders & People** (`calendar.rs`, `people.rs`, `ui.rs`) | `get_calendar_events`, `list_calendars`, `fetch_calendar_events`, `save_calendar_event`, `save_calendar_event_form`, `delete_calendar_event`, `compute_calendar_view`, `step_calendar_view_dates`, `shift_calendar_mini_month`, `iso_to_calendar_date_key`, `format_calendar_event_for_editor`, `get_reminders`, `get_reminders_view`, `poll_reminders_now`, `open_reminders_window`, `focus_calendar_date`, `dismiss_reminders`, `snooze_reminders`, `get_contacts`, `list_contact_folders`, `fetch_contacts`, `arrange_contacts_view`, `save_contact`, `delete_contact`, `get_contact_photo`, `fetch_contact_photos_batch` |
| **Junk & Trust Center** (`junk.rs`, `ui.rs`) | `get_junk_summary`, `get_junk_options`, `mutate_junk_options_list`, `save_junk_options`, `save_junk_cleaner_config`, `save_junk_keywords`, `import_junk_list_txt`, `export_junk_list_txt`, `import_legacy_cleaner_config`, `import_original_openoutlook_junk`, `open_junk_keywords_file`, `get_junk_cleaner_log`, `run_inbox_spam_check`, `record_spam_check_exception`, `preview_clean_junk`, `execute_clean_junk`, `junk_action_message`, `scan_folder_junk`, `import_ost_junk_lists`, `trust_sender`, `trust_domain`, `remove_trusted_sender`, `remove_trusted_domain`, `mark_sender_safe`, `mark_sender_blocked` |

---

## 8. Build, Verification & Packaging Pipeline

### Linux Docker Build (`scripts/build-linux-docker.sh all`)
Runs hermetically inside an `ubuntu:26.04` builder container with persistent Cargo & target volumes (`openoutlook-cargo-cache`, `openoutlook-target-cache`) so host system packages are never modified:
1. `cargo test --workspace` (**117 tests passing**, 3 ignored tests that need real PST copies).
2. `cargo clippy --workspace --all-targets -- -D warnings` (**0 warnings**).
3. `cargo build --release -p openoutlook-desktop`.
4. ELF verification (`readelf -d` / `ldd`): asserts **no `libopenpst` shared library** (the app uses the pure-Rust engine) and **zero `libssl`/`libcrypto`** runtime dependencies.
5. Debian packaging (`scripts/build-linux-deb.sh`) → `dist/openoutlook-rust_<version>_amd64.deb` (with `Recommends: libayatana-appindicator3-1 | libappindicator3-1`).
6. User-space XDG installation (`scripts/install-linux-user.sh`): atomically upgrades `~/.local/bin/openoutlook-desktop`, desktop icons (`~/.local/share/icons/hicolor/*/apps/openoutlook-desktop.png` & `openoutlook-rust.png`), and Apps menu entry (`~/.local/share/applications/openoutlook-rust.desktop`).

### Windows 11 Build (Native MSVC or Linux Docker MinGW-w64 Cross-Build)
```bash
# Cross-compile standalone Windows 11 x64 folder from Linux (OpenOutlook.exe + WebView2Loader.dll + optional openoutlook-oauth.json)
bash scripts/build-windows-docker.sh [output_dir]
```
```powershell
# Native Windows 11 MSVC build
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release -p openoutlook-desktop
```
- Window-creating Tauri commands (`open_compose_window`, `open_message_window`, `open_reminders_window`) are strictly `async fn` to avoid deadlocking the WebView2 STA message loop.
- Custom `oo-img` URI scheme automatically switches to `http://oo-img.localhost` on Windows and `oo-img://localhost` on Linux/macOS.
- Side-by-side `<exe_dir>/openoutlook-oauth.json` is supported automatically for portable Windows deployments.

### Current Build Practice (this PC)
- Windows: native MSVC `cargo build --release -p openoutlook-desktop`, exe copied to `C:\StandAlone\OpenOutlookRust\OpenOutlook.exe`.
- Linux: native build inside WSL Ubuntu, then `scripts/build-linux-deb.sh` → `dist/openoutlook-rust_<version>_amd64.deb`.
- Every build bumps the version (`Cargo.toml`, `tauri.conf.json`) and `BUILD_REVISION` (`build.rs`); README, this file and HANDOFF carry the version line.

### PST Engine & Full-Stack Daily-Driver Verification
Engine changes are verified with the tests in [crates/openpst-rs/README.md](crates/openpst-rs/README.md#testing): unit tests, the PST Lab GUI tests, the app-path test on real PST copies, and headless SCANPST runs (`crates/pstlab/scripts/run_scanpst.ps1`). Full daily-driver end-to-end regression coverage runs via `scripts/test-daily-driver.ps1`, combining Layer 1 (`apps/desktop/src-tauri/tests/daily_driver_e2e.rs` — real PSTs, `AccountMirror` SQLite WAL + PST, live loopback Mock Graph & Gmail HTTP servers, `opst_check` + `opst_verify`) with Layer 2 (`scripts/test-frontend-headless.ps1` — 46 headless Microsoft Edge tests in 6 suites driving the compiled 100% Rust-WASM UI across all 4 windows, with per-test page-reload isolation & `-TestFilter` in `suite-main.js`, `suite-shortcuts.js`, Compose Spelling `F7`/pre-send coverage, popout reader link-click coverage, backend→UI event delivery via `__OO_EMIT`, and a 30-render closure-leak guard). `cargo test --workspace` (117 passing) also includes Layer 1.5 integration tests in `sync_engine.rs` (Graph `@odata.nextLink`/410/offline/detached outbox move-ID rebinding and Gmail full/incremental `users.history`/404 fallback) and `main.rs` (`RenderedCache`, `ActiveMessageCache`, and read-only→backup→writable PST reopen). The headless mock is strict: an unmocked Tauri command fails the run, and its replies match what the real backend serializes (for example `null` for `Option` fields such as `xdg_session_type` on Windows). UI DTOs read such fields with `tauri::null_as_default`, because a plain `#[serde(default)] String` rejects `null` and fails the whole reply.

---

## 9. Planned Next Phase (Phase F)

1. User-configurable keyboard shortcuts (`openoutlook-rust-shortcuts.json`).
2. Persistent 2 MB rotating `openoutlook-rust.log` + **View Log** window.
3. Responsive ribbon collapse and Windows 11 MSI/NSIS installer packaging.

---

## 10. Platform Rules (Tauri v2 / WebView2 / WebKitGTK)

These quirks were found while proving the stack on Windows 11 and bare-metal Ubuntu (Rev 1–3). The code depends on them; keep them when changing the app.

1. **Window-creating commands must be `async fn`.** Calling `WebviewWindowBuilder::build()` inside a synchronous `#[tauri::command]` deadlocks WebView2's STA message loop on Windows (blank window that cannot be closed). `open_compose_window`, `open_message_window`, `open_reminders_window` and any new dialog window must be `async`.
2. **Internal drag-and-drop uses Pointer Events, not HTML5 DnD.** `dragDropEnabled: true` (needed for OS file drops) makes `wry` intercept OLE/GTK drag-and-drop, so `draggable="true"` never fires `drop`. Message → folder drags and folder reordering use `pointerdown`/`pointermove`/`pointerup`/`pointercancel`, a floating ghost and `document.elementFromPoint`.
3. **WebKitGTK text selection during drags.** Pair `-webkit-user-select: none` with `user-select: none` on UI chrome (`.toolbar`, `.pane-title`, `.folder-item`, `.msg-row`, `body.row-dragging *`), block `selectstart` while dragging, call `window.getSelection()?.removeAllRanges()` when a drag starts, and clean up on `pointercancel`.
4. **WebKitGTK paste inserts `blob:` images.** On Wayland, pasting a screenshot into `contenteditable` can insert `<img src="blob:…">`. Compose checks both `clipboardData.items` and `.files`, converts any `img[src^="blob:"]` to a `data:` URI (via `fetch`, falling back to a canvas PNG), and repeats that in the save/send pipeline before inline images become `cid:` attachments.
5. **`oo-img` origin differs per platform.** WebView2 serves custom schemes at `http://oo-img.localhost/…`, WebKitGTK and WKWebView at `oo-img://localhost/…`. The `<img src>` prefix and the CSP `img-src` origin come from `cfg!(target_os = "windows")`. Registered asynchronously via `register_asynchronous_uri_scheme_protocol`; image responses carry `X-Content-Type-Options: nosniff` and `Cache-Control: private, max-age=300` (errors use `Cache-Control: no-store`).
6. **Inline image resizing in `contenteditable`.** Neither engine shows resize handles on `<img>`; compose uses its own click-to-select overlay with a corner handle and 25/50/75/100 % presets that write explicit `width` attributes. Reopening a draft (`load_draft_for_compose`) turns `cid:` attachments back into `data:` URIs.
7. **No OpenSSL.** `reqwest` with `rustls-tls` and `oo7` with `native_crypto` keep `libssl`/`libcrypto` out of the Linux binary (checked by `build-linux-deb.sh`). `oo7 0.4.3` needs the trailing `Option<WindowIdentifier>` argument on `create_item` / `delete`.
8. **Single-instance plugin first.** `tauri_plugin_single_instance::init(…)` must be the first plugin registered on `tauri::Builder`.
9. **Reading-pane frame.** Keep `allow-scripts`, `allow-popups` and `allow-top-navigation` out of the body iframe's `sandbox`. `allow-same-origin` is safe only because scripts stay disabled; link clicks are handled by the app (§4.1).
10. **Never hold `AppState` mutexes across Tauri tray/window UI calls.** `tray::compute_tray_visual_update` computes the diff under `state.tray_indicator`, drops all locks, and dispatches `tray::apply_tray_visual_update` onto the UI thread via `app.run_on_main_thread(...)`. Holding a lock across synchronous Win32 tray/overlay calls from a Tokio worker causes `AppHangB1` deadlocks.
