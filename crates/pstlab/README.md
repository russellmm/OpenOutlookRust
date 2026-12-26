# pstlab — PST engine test bench

Tools for exercising the PST engine ([`openpst-rs`](../openpst-rs/README.md)) on copies of real mailboxes: an operation
script runner, a test GUI with headless tests, and scripts for files over 8 GB and for Microsoft SCANPST. None of this is
part of the app.

Until v0.1.15 (commit `2c9cea6`) this crate also ran every operation with the C engine and compared the results byte for
byte (`pstdiff`). The C engine now lives only in the original OpenOutlook project.

Always work on **copies** of PST files. Keep scratch files in a separate work directory (`<pst_work_dir>`) so original archive files are never touched.

## Tools

Build: `cargo build --release -p pstlab --features gui` → `target/release/{pstop,pstlab}.exe`.

| Tool | What it does |
|---|---|
| `pstop <file.pst> "<script>"` | Runs an operation script and prints a log (an old leading `rs` argument is ignored). Set `OPST_TEST_RANDOM=1` and `OPST_TEST_NOW=<unix seconds>` for repeatable IDs and times |
| `pstlab` (GUI, `--features gui`) | Make work copies of h1/h2 or create a PST, then use buttons for every folder and message operation, imports, copy to another PST, and Check / Fix |

Base files: read-only copies of large test archives (e.g. `h1_orig.pst` ~2.8 GB and `h2_orig.pst` ~930 MB) placed in `<pst_work_dir>`.

## Script language

The full table is in the doc comment at the top of `src/lib.rs`. Operations are separated by `;` and arguments by `,`:
`create`, `dump`, `fcreate`, `frename`, `fmove`, `fdelete`, `fpurge`, `fprot`, `move`, `copy`, `delete`, `purge`,
`state`, `import`, `xcopy`, `xtree`, `fix`, `check`, `reopen`.

- **Folders:** `root`, `ipm`, `deleted`, `last`, `0x…` (a NID), or `p:Path/Below/IPM`.
- **Messages:** `m:<folder>:<start>:<count>`, or `new` (the NIDs returned by the last copy or import). Join several with `+`.

## Tests

- `cargo test -p pstlab --features gui --bin pstlab`: headless GUI test `gui_new_pst` (egui_kittest). It clicks every
  button and asserts the effect of each click.
- Add `-- --include-ignored` to also run `gui_h2` and `gui_h1`, which use work copies under `<pst_work_dir>/gui`.

## Scripts (`scripts/`)

| Script | Purpose |
|---|---|
| `big_build.sh`, `big_grow.sh` | Build a >8 GB PST (h1 ×4 + h2, 10.3 GB) and check it |
| `big_realrand.sh` | Runs the big-file operations with real random IDs; the result must check with 0 problems |
| `big_rescan.sh` | Rebuilds the big files with the current engine and runs SCANPST on them |
| `boundary.sh`, `boundary_scan.sh` | Grow one PST from 1.9 GB to 9.5 GB, saving snapshots around 2, 4 and 8 GiB; check each with the engine and SCANPST |
| `sdo_probe.sh` | Small files, one per operation, for SCANPST notes |
| `run_scanpst.ps1` | Drives Microsoft SCANPST.EXE headless (Win32 messages). Prints NO_ERRORS / MINOR / ERRORS / TIMEOUT with folder and item counts; `-Repair` only on a throwaway copy |

Results and history: [`HANDOFF.md`](../../HANDOFF.md), section 4.
