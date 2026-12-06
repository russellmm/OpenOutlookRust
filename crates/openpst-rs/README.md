# openpst-rs — the PST engine in Rust

`openpst-rs` reads and edits Outlook **Unicode PST** files (MS-PST, wVer 23) in place. It is a full port of the C11
engine of the original OpenOutlook project, with the same behaviour and the same file layout decisions. During the port
the two engines were compared byte for byte (see "Verified results").

- **Pure Rust:** `#![forbid(unsafe_code)]`, no C, no FFI. Dependencies: `openpst-text` (Unicode search folding, HTML5
  entities), `encoding_rs` + `codepage` (ANSI code pages), `miniz_oxide` (zlib for compressed RTF), `getrandom`, `serde`.
- **Used by the app since `v0.1.9` (`Rev 32`).** `apps/desktop/src-tauri`, `oo-mirror` and `oo-junk` depend on it;
  `cargo tree -p openoutlook-desktop` shows only `openpst-rs` and `openpst-text` for PST work.
- **No C engine in this repo (since `v0.1.16`).** The C engine lives with the original OpenOutlook project
  (`native/openpst` there). This repo kept a copy, its FFI crates and the C-vs-Rust tools (`pstdiff`, `tests/diff_read.rs`)
  until commit `2c9cea6` (v0.1.15); check that commit out to re-run a differential test.
- **Size:** about 11,800 lines in 23 modules.

Files are edited in place and never rewritten. **Close Outlook first, and work on copies of anything you care about.**

## Public API

The public types have the same names and fields as the C-backed `openpst` crate, so callers could switch engines
without code changes (`types.rs`, re-exported from the crate root).

| Area | Methods (on `Pst` unless noted) |
|---|---|
| Open / create | `Pst::open(path, writable)`, `Pst::create(path, display_name)`, `Pst::create_ex(path, display_name, top_folder_name)`. Paths take `impl AsRef<Path>` and must be valid UTF-8 (else `Kind::Arg`). |
| Store info | `display_name`, `root_folder`, `ipm_root`, `deleted_items`, `is_writable`, `path`, `recovered` (a leftover journal was rolled back on open), `journal_pending` |
| Folders (read) | `folder_children`, `folder_info`, `folder_find(start, "A/B/C")`, `messages(folder)` → `Vec<MsgRow>`, `assoc_messages` (FAI) |
| Messages (read) | `open_message(nid)` → `Message`: `subject`, `sender_name`/`sender_email`, `to`/`cc`/`bcc`, `sent`/`received` (FILETIME), `message_class`, `topic`, `transport_headers`, `text_body`, `html_body` (falls back to RTF → HTML), `raw_body(BodyKind)`, `recipients`, `attachments`, `attachment_data(i)`, `str_prop`/`i64_prop`/`raw_prop` |
| Search | `search(query, &SearchOptions)`. Every term must match; case- and accent-insensitive. Syntax: `word "exact phrase" -word from:x to:x cc:x subject:x body:x has:attachment is:unread\|is:read` |
| Folder writes | `folder_create(parent, name, class)`, `folder_rename`, `folder_move`, `folder_delete` (to Deleted Items, then for good), `folder_purge`, `folder_is_protected` (Deleted Items, the IPM root and the store's special folders refuse rename / move / delete with `-8`) |
| Message writes | `move_messages`, `copy_messages` (returns the new NIDs), `delete_messages` (to Deleted Items; from Deleted Items for good), `purge_messages`, `set_message_state(nids, read, flag)`, `import_message(s)(folder, &ImportMessage)` (builds a message from fields: recipients incl. Bcc, text + HTML bodies, attachments) |
| Between files | `copy_messages_to(nids, &mut dst, dest_folder)`: clones each message with its recipient and attachment subnodes into another PST; named properties (0x8000+) are translated through both files' name-to-ID maps, including table columns |
| Integrity | `check()` → `(CheckReport, text)`: read-only, SCANPST-style. `verify()` → `VerifyReport`: block CRCs and signatures. `fix(apply)` → `FixReport`: `apply=false` counts, `apply=true` repairs |
| Text helpers | `rtf_to_html`, `rtf_to_text`, `html_to_text`, `filetime_to_iso`, `filetime_to_unix`, `version()` |

Errors are `openpst_rs::Error` with a `Kind`. `code()` returns the C engine's `OPST_E_*` value so results can be compared.

## How writes work (`wr.rs`)

Every public write method is **one atomic transaction** (`api.rs`):

1. All changes are buffered in memory: an overlay of 64-byte slots over the file.
2. Before the first byte of the file changes, the **original bytes** of every region about to be overwritten are written
   to `<file>.journal` and flushed.
3. Commit order: journal → header with `fAMapValid = 0` → data blocks, pages and allocation maps → final header → flush →
   delete the journal.
4. If anything fails before commit, the transaction is dropped and the file is unchanged. A leftover journal (a crash
   mid-commit) is rolled back the next time the file is opened for writing (`recovered()` reports it).

The writer keeps the allocation maps (AMap / FMap) and the node and block B-trees exact. It also keeps Outlook's ID map
(node `0xC01`), message index (`0xE01`), folder counters and row versions consistent, so SCANPST finds nothing to repair
after the engine's own edits.

**Size limits.** There is no message or attachment cap in the engine. A single property value can be up to 4 GiB
(the data tree's 32-bit size, at most 1021 × 1021 blocks). Anything larger is refused with `Kind::Arg` ("too large for
a PST") before anything is written. Upload limits (25 MB for Gmail and Outlook.com) are enforced by the mail clients, not
here. Files larger than 8 GB are tested, see below.

## Modules

| Module | Layer / job | C original (OpenOutlook `native/openpst/src`) |
|---|---|---|
| `ndb.rs` | NDB: header, node and block B-trees, data blocks, subnodes, block encryption, open/close, `verify` | `op_ndb.c`, `op_inflate.c` |
| `ltp.rs` | LTP: heap-on-node, BTH, property contexts (PC), table contexts (TC) | `op_ltp.c` |
| `msg.rs` | Messaging: folders, message lists, messages, recipients, attachments | `op_msg.c` |
| `search.rs` | Search across folders | `op_search.c` |
| `rtf.rs` | Compressed RTF → HTML / text, HTML → text | `op_rtf.c` |
| `mpbb.rs` | Code page helpers for ANSI bodies | — |
| `util.rs` | CRC, text conversion, case folding, compressed RTF, time | `op_util.c` |
| `platform.rs` | File access, random numbers (`OPST_TEST_RANDOM`) | `op_platform.c` |
| `wr.rs` | Writer core: transactions + journal, AMap/FMap, blocks, B-trees | `op_wr.c` |
| `edit.rs` | Heap / BTH / PC / TC builders, node-level editing | `op_edit.c`, `op_edit2.c` |
| `ops.rs` | Message move / copy / delete / purge / state, folder counters, ID map, message index | `op_ops.c` |
| `folders.rs` | Folder create / rename / move / delete / purge, protected folders, repair of incomplete folders | `op_folders.c` |
| `npm.rs` | Name-to-ID map (node `0x61`) | `op_npm.c` |
| `import.rs` | Build a new message from fields | `op_import.c` |
| `create.rs`, `tmpl.rs` | New empty PST (512-byte pages, permutation encryption) and Outlook's table templates | `op_create.c`, `op_create_tmpl.h` |
| `xcopy.rs` | Copy messages between PST files | `op_xcopy.c` |
| `check.rs` | Read-only SCANPST-style checks | `op_check.c` |
| `fix.rs` | In-place repairs, rules R1–R14 | `op_fix.c` |
| `api.rs` | Public write methods (one transaction each), test helpers `test_rebuild` / `test_validate` | `op_api_w.c`, `op_test.c` |
| `types.rs`, `error.rs` | Public types and errors | `openpst.h` |

## Repairs (`fix.rs`)

Each rule was found by repairing a **copy** with SCANPST and diffing it against the original. The rules run in a fixed
order, repeated until nothing changes. `FixReport` counts each category.

| Rule | What it fixes |
|---|---|
| R1 ids | Message and folder rows without ID cells (`0x0E30`/`0x0E33`/`0x0E34`) get them plus an ID-map record |
| R2 idmap | ID-map records whose node is gone get NID 0 (SCANPST's convention) |
| R3 index | Messages missing from Outlook's message index (`0xE01`) are added |
| R4 rowver | Duplicate row versions (`0x67F3`) get new unique values |
| R5 hwm | Header NID high-water marks are raised to cover every node |
| R6 rowcells | Contents rows missing `0x0E17` / `0x3013` get them |
| R7 amap | Blocks not marked in the allocation maps are marked; `cbAMapFree` and stale FMap bytes are corrected |
| R8 folders | Folders missing tables or their parent row get them; hierarchy rows mirror the folder |
| R9 refs | Orphan blocks are freed; wrong block reference counts are corrected |
| R10 rowsync | Contents rows whose size / flags / delivery time differ from the message take the message's |
| R11 tables | Rows pointing at nothing or at another folder's message, messages missing from their folder's table, wrong folder counts |
| R12, R13 | Empty display-To / display-Cc, missing display-Bcc |
| R14 dup IDs | A row whose ID doesn't map back to it: a duplicate gets a new ID; a missing record is added (`id_conflicts`) |

"No known issues" does not guarantee that SCANPST will find nothing. Always check a repaired copy with SCANPST.

## Testing

| Test | What it proves | How to run |
|---|---|---|
| Unit tests | Engine internals, e.g. `edit::tests::oversize_value_is_refused`, `msg::tests::attachment_table` | `cargo test -p openpst-rs` |
| `pstop` scripts | Any sequence of folder / message / import / copy / check / fix operations on a copy of a PST, with a log | `pstop <file.pst> "<script>"` (see [`crates/pstlab`](../pstlab/README.md)) |
| PST Lab GUI tests | Every button of the test GUI, with the effect of each click asserted; the h1/h2 variants run on work copies of real mailboxes | `cargo test -p pstlab --features gui --bin pstlab [-- --include-ignored]` |
| App path test | The app's folder tree, message list, body extraction, EML export, check and verify over every message of a real PST | `OO_TEST_PST=<copy> cargo test -p openoutlook-desktop real_pst -- --ignored` |
| ScanPST | Files written by the engine scan clean in Microsoft's SCANPST | `crates/pstlab/scripts/run_scanpst.ps1` (headless) |

Test hooks (environment variables, the same names as in the C engine):
- `OPST_TEST_RANDOM=1`: a fixed random stream, so IDs repeat between runs.
- `OPST_TEST_NOW=<unix seconds>`: a fixed "now" for imports.
- `OPST_TEST_FOLDER_COUNTER_GAP`, `OPST_TEST_INCOMPLETE_FOLDER`, `OPST_TEST_BAD_NIDCOUNTER`: write deliberately broken
  files so the checker and fixer can be tested.

**Verified results (2026-12-05; the C-vs-Rust results are from before the C engine left this repo):**
- **Read:** the differential read matches on two real mailboxes (2,793 and 13,713 messages).
- **Writes:** `pstdiff` 14/14 byte-identical and the GUI tests 3/3 byte-identical.
- **SCANPST problems in Outlook-edited files:** both engines find the same issues in the test mailboxes (rows without IDs, stale FMap
  bytes, AMap issues), fix them identically, and the result re-checks clean.
- **Files over 8 GB:** a 10.3 GB file built and edited by both engines is byte-identical. Its operations past the 8 GB
  mark succeed, and every result checks with 0 problems in both engines and scans with "No errors were found" in SCANPST.
- **No size boundary:** a boundary test grew a file from 1.9 GB to 9.5 GB, snapshotting around 2, 4 and 8 GiB. Every snapshot
  checks clean in both engines and in SCANPST.
- **Speed:** the same as the C engine (h1, 2.8 GB: dump 0.17 s, check 3.5 s, fix count 2.7 s).

## Notes for maintainers

- **`openpst-rs` is the engine of record here.** The engine fixes made during the port (flag-status read fallback, cross-PST
  copy column remap, shared-block `add_ref`, R7 FMap repair, R14 duplicate IDs, the 4 GiB guard, no empty node `0x261` in
  new files) were made in the C engine too and carried over to the original OpenOutlook project. A later fix that also
  applies to the C engine should be reported there.
- **After an engine change:** unit tests, the PST Lab GUI tests (`--include-ignored`), the app path test on h1 and h2, and
  ScanPST on a file written by the change.
- **Lints:** the workspace lints apply (`[lints] workspace = true`), and clippy must report 0 warnings.
- **History:** the full development and verification log of the port is in [`HANDOFF.md`](../../HANDOFF.md), section 4,
  "C `openpst` engine → pure Rust crate".
