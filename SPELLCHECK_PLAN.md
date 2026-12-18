# OpenOutlookRust — Spell Checking Architecture & Implementation Plan

**Date:** 2026-12-12  
**Implemented In:** `v0.1.41 (Rev 66)`  
**Status:** Phase 1 Implemented & Verified (`117` cargo tests, `46/46` headless Edge E2E, `0` clippy warnings)

---

## 1. Background & Pre-Implementation Gaps *(Resolved in v0.1.41)*

Prior to `v0.1.41 (Rev 66)`, the Classic Outlook proofing checkboxes existed in **File → Options → Mail** and **Editor Options → Proofing** and persisted cleanly in `openoutlook-rust-settings.json` (`OutlookOptions` in `crates/oo-domain/src/settings.rs`), **but Compose did not yet wire or execute them**:

- `apps/desktop/frontend/compose.html`:
  - `#editor` (`contenteditable="true"`) and `#plain-editor` (`<textarea>`) hardcode `spellcheck="true"` regardless of `options.spell_check_as_you_type`.
  - `#f-subject` has no `spellcheck` attribute at all.
  - There is no **Spelling (F7)** button on the Compose ribbon and no Spelling review dialog.
- `apps/desktop/ui-wasm/src/compose.rs`:
  - `preflight_compose_send` only checks for missing attachments and message size warnings; it never checks `options.check_spelling_before_sending` or runs a spell check before sending.
- No custom dictionary file (`openoutlook-rust-custom-dict.txt`) or backend spell-check engine exists yet.

---

## 2. Design Goals & Non-Negotiable Constraints

1. **Zero C/C++ build dependencies & zero OpenSSL:** Keep the pure-Rust build and tiny native binary footprint intact (no linking `libhunspell` or bundling multi-megabyte dictionaries into the Windows binary).
2. **Offline-first & private:** Never send email text to any cloud service; all checking runs strictly locally.
3. **Strict config isolation:** Custom user dictionary lives in `openoutlook-rust-custom-dict.txt` (atomic `0600` write-rename in the OpenOutlook config directory), never touching original OpenOutlook files.
4. **Preserve rich HTML formatting:** Replacing a misspelled word in `#editor` (`contenteditable`) must mutate only the targeted DOM `Text` node range so inline bold/italics/fonts, links, tables, signatures, and inline `cid:`/`oo-img://` images remain completely untouched.
5. **Non-blocking & WebView2-STA safe:** Backend spell-check commands run `pub async fn` via `tokio::task::spawn_blocking` (using a dedicated COM MTA/STA worker on Windows — never blocking the Tauri/WebView2 UI thread).

---

## 3. Options Mapping (What Each Existing Checkbox Controls)

| Setting (`OutlookOptions`) | UI Location | Phase 1 Behavior |
|---|---|---|
| `spell_check_as_you_type` | Editor Options → Proofing | Dynamically toggles `spellcheck="true"\|"false"` on `#f-subject`, `#editor`, and `#plain-editor` on Compose load and on options save (controls WebView2/WebKitGTK native red underlines & right-click suggestions). |
| `check_spelling_before_sending` | Mail → Compose messages | When enabled, clicking **Send** (`Alt+S` / `Ctrl+Enter`) runs a spell check across Subject + Body before sending. If issues are found, opens the Spelling dialog with **Send Anyway** / **Cancel** / **Change** / **Ignore**; if 0 issues, sends immediately with zero interruption. |
| `ignore_original_in_reply` | Mail → Compose messages | Skips the quoted reply/forward region (everything at and after the `<hr>` / `<blockquote>` divider emitted by `load_reply_forward_data`, or `>`-prefixed quote blocks in Plain Text mode). |
| `spell_ignore_uppercase` | Editor Options → Proofing | Skips all-uppercase words of 2+ letters (e.g. `NASA`, `HTTP`, `PST`, `FYI`). |
| `spell_ignore_numbers` | Editor Options → Proofing | Skips tokens containing any digit (e.g. `Q4`, `v0.1.40`, `2026`, `B2B`). |
| `spell_ignore_internet_addresses` | Editor Options → Proofing | Skips URLs (`http://`, `https://`, `mailto:`, `www.`), email addresses (`a@b.com`), and file paths (`C:\...`, `/usr/...`). |
| `spell_flag_repeated_words` | Editor Options → Proofing | Detects consecutive identical words separated only by whitespace (e.g. `"the the"`, case-insensitive) and offers one-click **Delete** in the Spelling dialog. |
| `spell_main_dictionary_only` | Editor Options → Proofing | When enabled, skips `openoutlook-rust-custom-dict.txt` during checking and suggestions. |
| `spell_mark_grammar_errors`, `spell_frequently_confused_words`, `spell_grammar_with_spelling` | Editor Options → Proofing | **Phase 2 (Optional):** Requires a grammar engine (e.g. pure-Rust `harper-core`). In Phase 1, keep persisted and add a subtle note in Editor Options noting grammar checking is planned for Phase 2. |
| `spell_french_accented_uppercase`, `french_mode`, `spanish_mode` | Editor Options → Proofing | Persisted for schema parity; OS spell checker applies the active system language pack rules. |

---

## 4. Architecture & Crate Layout

### 4.1 New Crate: `crates/oo-spell/` (Pure-Rust Core + OS Backends)

```text
crates/oo-spell/
├── Cargo.toml
└── src/
    ├── lib.rs            # Public API: SpellChecker, SpellCheckOptions, check_segments()
    ├── tokenizer.rs      # Unicode word/URL/email/path/number/UPPERCASE/repeated-word scanner
    ├── custom_dict.rs    # Atomic 0600 `openoutlook-rust-custom-dict.txt` store (add/contains/list)
    ├── backend_win.rs    # #[cfg(target_os = "windows")] Win32 ISpellChecker (COM)
    ├── backend_linux.rs  # #[cfg(target_os = "linux")] Pure-Rust Hunspell (spellbook) on /usr/share/hunspell
    └── backend_noop.rs   # Fallback + deterministic HashSet test backend for unit/CI tests
```

#### Platform Backend Strategy
- **Windows (`backend_win.rs`):**
  - Uses Microsoft's built-in **Windows Spell Checking API** (`Win32::Globalization::ISpellCheckerFactory` / `ISpellChecker`), available natively on Windows 8/10/11 — the same engine Edge/WebView2 uses.
  - Reuses `windows = "0.62"` **already present in `Cargo.lock`** (just enabling `Win32_Globalization` and `Win32_System_Com` features), adding **~0 KB** of dictionary data to `openoutlook-desktop.exe`.
  - Runs COM initialization (`CoInitializeEx(COINIT_MULTITHREADED)`) inside a dedicated background worker / `spawn_blocking` call (never touching WebView2's STA thread).
  - Selects the user's preferred Windows UI language via `IsSupported` (falling back to `"en-US"`), uses `ISpellChecker::Check` + `ISpellChecker::Suggest` (capped at top 8 suggestions).
- **Linux (`backend_linux.rs`):**
  - Uses a pure-Rust Hunspell reader (`spellbook`, zero C/FFI) loading standard system dictionaries from `/usr/share/hunspell/` (and `$DICPATH` / `/usr/share/myspell/dicts/`) based on `LANG`/`LC_ALL` (falling back to `en_US`).
  - If no system dictionary is installed, degrades gracefully (`dictionary_available: false`): repeated-word detection still works, Send is never blocked by a missing dictionary, and `F7` displays a clear status hint (`"Install hunspell-en-us for offline spell checking"`).
- **macOS / Other / Unit Tests (`backend_noop.rs`):**
  - Provides a deterministic `MemorySpellBackend` backed by a `HashSet<String>` + Levenshtein edit-distance suggestions for reproducible unit tests across all OSes.

#### Tokenization & Rule Pipeline (`tokenizer.rs`)
Instead of checking raw HTML (which would misspell tag names, attributes, CSS, or base64 data), the Compose frontend extracts an ordered list of **plain-text segments** (`segment_id`, `field`: `"subject"` | `"body"`, `text`):
- Segment `0`: Subject input value (`#f-subject`).
- Segments `1..N`: Each visible DOM `Text` node inside `#editor` (stopping before the quoted reply divider `<hr>` / `<blockquote>` when `ignore_original_in_reply` is true, and skipping `<pre>`/`<code>` elements), OR each non-quoted line in `#plain-editor` (stopping before the `--- Original Message ---` / `>` quote block).

For each segment, `oo-spell` scans Unicode word tokens (preserving apostrophes like `don't` and hyphenated compounds like `well-known`):
1. If `spell_ignore_internet_addresses`: skip URLs, `mailto:`, emails, Windows/POSIX file paths.
2. If `spell_ignore_numbers`: skip tokens containing any ASCII/Unicode digit.
3. If `spell_ignore_uppercase`: skip tokens with ≥2 letters where all letters are uppercase.
4. If `spell_flag_repeated_words`: compare normalized token against the previous word in the same segment separated only by whitespace; if equal, emit `SpellIssueKind::RepeatedWord`.
5. Otherwise check `custom_dict` (unless `spell_main_dictionary_only`) → then `SpellBackend::is_correct(word)`. If misspelled, fetch up to 8 ranked suggestions and emit `SpellIssueKind::Misspelling` with exact UTF-16 code-unit `start`/`end` offsets (matching JS/DOM `Range::set_start` / `Range::set_end` directly!).

### 4.2 Shared IPC DTOs (`crates/oo-ipc/src/lib.rs`)

Add `wasm32`-compatible DTOs shared across `openoutlook-desktop` and `oo-ui-wasm`:

```rust
pub struct SpellTextSegment {
    pub segment_id: u32,
    pub field: String,        // "subject" | "body"
    pub text: String,
}

pub enum SpellIssueKind {
    Misspelling,
    RepeatedWord,
}

pub struct SpellIssue {
    pub segment_id: u32,
    pub field: String,
    pub kind: SpellIssueKind,
    pub word: String,
    pub start_utf16: u32,     // exact DOM Text / HTMLInputElement selectionStart offset
    pub end_utf16: u32,       // exact DOM Text / HTMLInputElement selectionEnd offset
    pub context: String,      // ~40 chars surrounding snippet for preview in Spelling modal
    pub suggestions: Vec<String>,
}

pub struct SpellCheckResult {
    pub issues: Vec<SpellIssue>,
    pub dictionary_available: bool,
    pub language: String,
}
```

### 4.3 Config Path & Backend Commands (`apps/desktop/src-tauri/`)

1. **`RustConfigFiles` (`main.rs`):** Add `custom_dict: config_dir.join("openoutlook-rust-custom-dict.txt")`, loaded once into `AppState::custom_dict: Mutex<CustomDictionary>` and `AppState::spell_checker: Arc<SpellChecker>`.
2. **New Tauri Commands (`commands/compose.rs`):**
   - `check_compose_spelling(segments: Vec<SpellTextSegment>) -> Result<SpellCheckResult, String>` (`pub async fn` + `spawn_blocking`): reads current `OutlookOptions` proofing flags + `custom_dict` snapshot, runs `oo_spell::check_segments`, returns `SpellCheckResult`.
   - `add_word_to_custom_dictionary(word: String) -> Result<(), String>`: validates non-empty word, inserts into `AppState::custom_dict`, atomically saves `openoutlook-rust-custom-dict.txt` (`0600`), and optionally registers with Windows `ISpellChecker::Add` if desired.
   - `get_compose_proofing_options() -> ComposeProofingOptions` (or include `spell_check_as_you_type`, `check_spelling_before_sending`, `ignore_original_in_reply` directly in `get_outlook_options`, which Compose already calls on boot!).

---

## 5. Compose UI & User Experience (`compose.html` + `ui-wasm/src/compose.rs`)

### 5.1 Live "Check Spelling as You Type"
- Add `spellcheck="true"` to `#f-subject` in `apps/desktop/frontend/compose.html`.
- On Compose startup (right after loading `OutlookOptions`) and whenever `ui-state-updated` / options change:
  - Set `spellcheck` attribute on `#f-subject`, `#editor`, and `#plain-editor` to `"true"` if `options.spell_check_as_you_type` else `"false"`.

### 5.2 Ribbon Button & Keyboard Shortcut
- Add a **Spelling** button (`id="btn-spelling"`, tooltip `"Check Spelling (F7)"`) in the Compose **Message** ribbon tab (next to **Check Names** in a *Proofing* group).
- Bind **`F7`** in Compose's `keydown` handler to invoke interactive spell checking immediately.

### 5.3 Classic Outlook Spelling Modal (`#spelling-modal` in `compose.html`)
Draggable modal matching the existing Check Names / Select Names dialogs:
- **Header:** `Spelling: English (United States)` (uses `result.language`).
- **Not in Dictionary / Repeated Word preview box:** Shows the surrounding sentence with the flagged word highlighted in bold red.
- **Suggestions list (`<select size="6">`):** Pre-selects the top suggestion (double-click applies **Change**); also supports typing a custom replacement in an editable `"Change to:"` box.
- **Action buttons:**
  - **Ignore Once** — skips this occurrence and advances to the next issue.
  - **Ignore All** — adds `word` (case-insensitive) to a per-window session ignore set and removes all remaining matches of that word from the queue.
  - **Add to Dictionary** — invokes `add_word_to_custom_dictionary`, removes remaining matches of that word from the queue (hidden for `RepeatedWord`).
  - **Change** (or **Delete** for `RepeatedWord`) — replaces the exact UTF-16 span in `#f-subject`, `#plain-editor`, or the specific DOM `Text` node in `#editor`, adjusting remaining offsets in the same segment by `(replacement.encode_utf16().count() as i32 - (end - start) as i32)` so subsequent fixes in the same paragraph stay 100% aligned!
  - **Change All** — replaces this occurrence and all later matching occurrences in the queue.
  - **Cancel** — closes the dialog (if triggered by **Send**, cancels the send so the user stays in Compose).
  - **Send Anyway** *(only shown when triggered by Send)* — closes the dialog and immediately proceeds with sending.

### 5.4 Pre-Send Flow (`do_send` in `compose.rs`)
1. Existing checks: validate `To` recipients, `Check Names` resolution, and `preflight_compose_send` (missing attachment / size warning).
2. If `options.check_spelling_before_sending` is `true` and this send wasn't already resumed from **Send Anyway** / completed spell check:
   - Extract text segments from `#f-subject` + `#editor` (or `#plain-editor`), respecting `options.ignore_original_in_reply`.
   - Call `check_compose_spelling(segments)`.
   - If `issues.is_empty()` or `!dictionary_available` (with 0 repeated words): continue sending immediately (zero friction for clean messages!).
   - Otherwise: open `#spelling-modal` in `on_complete = resume_send` mode. When the user resolves/ignores the last issue (or clicks **Send Anyway**), automatically proceed with `send_compose_message`!

### 5.5 Preserving Quoted Text (`ignore_original_in_reply`)
- In HTML mode (`#editor`), `load_reply_forward_data` emits `<hr ...>` followed by the From/Date header `<div>` and `<blockquote ...>`.
- When walking `#editor` child nodes to collect `Text` nodes:
  - If `ignore_original_in_reply` is `true`, stop walking as soon as a top-level `<hr>` or `<blockquote>` element is encountered (so only the user's newly typed reply/forward intro above the quote is checked!).
  - Each collected `Text` node is stored in a transient `Vec<web_sys::Text>` indexed by `segment_id` while `#spelling-modal` is open, so **Change** edits `node.replace_data(start_utf16, end_utf16 - start_utf16, &replacement)` directly in-place without touching any sibling HTML tags, styles, links, or images!

---

## 6. Testing & Verification Plan

1. **Pure-Rust Unit Tests (`crates/oo-spell`):**
   - Tokenizer & filter rules: uppercase, digits/versions, URLs, emails, Windows/Unix paths, contractions (`don't`), hyphenated words, Unicode accents, and repeated words (`"the the"`, `"The the"`).
   - UTF-16 offset accuracy with emoji and non-ASCII characters (ensuring JS `Text::replace_data` offsets never drift!).
   - Custom dictionary atomic save/reload (`0600`) and `spell_main_dictionary_only` bypass.
   - Windows integration test (`#[cfg(target_os = "windows")]`): verifies `ISpellChecker` catches `"checkk"` and suggests `"check"`, while accepting `"spelling"`.
2. **Layer 1.5 Backend Command Tests (`apps/desktop/src-tauri`):**
   - `check_compose_spelling` honoring `OutlookOptions` flags and `add_word_to_custom_dictionary` removing the word on a follow-up check.
3. **Layer 2 Headless Edge E2E Tests (`scripts/headless-tests/suite-compose.js` + `mock-tauri.js`):**
   - Add mock handlers for `check_compose_spelling` and `add_word_to_custom_dictionary`.
   - Test `F7` / **Spelling** button opens `#spelling-modal`, **Change** replaces `"checkk"` → `"check"` in `#editor` while preserving surrounding bold/HTML formatting, **Ignore All** skips duplicates, and **Add to Dictionary** invokes `add_word_to_custom_dictionary`.
   - Test pre-send spell check: clicking Send with a misspelled word opens `#spelling-modal` (does NOT call `send_compose_message` yet); clicking **Change** / **Send Anyway** then sends and closes the window.
   - Verify `spell_check_as_you_type = false` sets `spellcheck="false"` on `#f-subject`, `#editor`, and `#plain-editor`.
4. **Quality Gates:**
   - `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings)
   - `cargo clippy --manifest-path apps/desktop/ui-wasm/Cargo.toml --target wasm32-unknown-unknown -- -D warnings` (0 warnings)
   - `cargo test --workspace` + `scripts/test-frontend-headless.ps1` (100% pass)
   - Verify Linux build remains zero-C and zero-OpenSSL.

---

## 7. Implementation Status

- [x] **Step 1 — `crates/oo-spell` + `crates/oo-ipc` DTOs:** Tokenizer, rule filters, `CustomDictionary`, Windows `ISpellChecker` backend, pure-Rust Linux dictionary backend, and unit tests *(shipped in `v0.1.41 / Rev 66`)*.
- [x] **Step 2 — Backend Tauri commands:** Wired `AppState::custom_dict`, `check_compose_spelling`, and `add_word_to_custom_dictionary` in `apps/desktop/src-tauri` *(shipped in `v0.1.41 / Rev 66`)*.
- [x] **Step 3 — Compose UI & pre-send flow:** Wired `spell_check_as_you_type` onto `#f-subject`/`#editor`/`#plain-editor`, added **Spelling (`F7`)** ribbon button & `#spelling-modal` in `compose.html` + `compose.rs`, and hooked `check_spelling_before_sending` into `do_send` *(shipped in `v0.1.41 / Rev 66`)*.
- [x] **Step 4 — E2E tests, WASM rebuild, release build & docs:** Added `suite-compose.js` tests, verified all gates, rebuilt WASM + release executable, and updated `README.md`, `DESIGN_SPEC.md`, and `HANDOFF.md` *(shipped in `v0.1.41 / Rev 66`)*.
- [ ] **Step 5 (Optional Phase 2):** Integrate pure-Rust `harper-core` for offline grammar and frequently-confused-words checking (`spell_mark_grammar_errors`, `spell_frequently_confused_words`, `spell_grammar_with_spelling`).
