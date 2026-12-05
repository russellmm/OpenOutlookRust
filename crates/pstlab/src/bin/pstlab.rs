//! PST Lab: a small test GUI for the PST engines. Pick the engine (C or Rust), open a WORKING COPY of a PST (never the originals),
//! browse folders and messages, and run folder / message operations, imports, cross-file copies, the checker and the fixer. Every action
//! is an operation script (the same as `pstop` runs), shown in the log with its result. "Run differential suite" runs `pstdiff`.

use std::sync::mpsc::{channel, Receiver};

use eframe::egui;
use pstlab::{FolderLine, MsgLine};

const WORK: &str = "F:/PSTWork";

struct App {
    engine: String,
    /// Where "Work copy of h1/h2" puts its copy (the bases always come from WORK).
    work_dir: String,
    path: String,
    other_path: String,
    folders: Vec<FolderLine>,
    ipm: u32,
    deleted: u32,
    sel_folder: Option<u32>,
    target: Option<u32>,
    msgs: Vec<MsgLine>,
    checked: Vec<bool>,
    name: String,
    import_n: String,
    log: String,
    bg: Option<Receiver<String>>,
}

impl Default for App {
    fn default() -> Self {
        App {
            engine: "rs".into(),
            work_dir: WORK.into(),
            path: format!("{WORK}/lab.pst"),
            other_path: format!("{WORK}/lab_other.pst"),
            folders: Vec::new(),
            ipm: 0,
            deleted: 0,
            sel_folder: None,
            target: None,
            msgs: Vec::new(),
            checked: Vec::new(),
            name: "New Folder".into(),
            import_n: "5".into(),
            log: String::new(),
            bg: None,
        }
    }
}

impl App {
    fn say(&mut self, s: &str) {
        self.log.push_str(s);
        if !s.ends_with('\n') {
            self.log.push('\n');
        }
    }

    fn run_on(&mut self, path: String, script: &str) {
        let eng = if self.engine == "c" { "C" } else { "Rust" };
        self.say(&format!("[{eng}] {path}: {script}"));
        for l in pstlab::run(&self.engine.clone(), &path, script) {
            self.say(&format!("    {l}"));
        }
        self.refresh();
    }

    fn run(&mut self, script: &str) {
        self.run_on(self.path.clone(), script);
    }

    fn refresh(&mut self) {
        match pstlab::tree(&self.engine, &self.path) {
            Ok((f, ipm, del)) => {
                self.folders = f;
                self.ipm = ipm;
                self.deleted = del;
            }
            Err(e) => {
                self.folders.clear();
                self.say(&format!("open failed: {e}"));
            }
        }
        if self.sel_folder.is_some_and(|s| !self.folders.iter().any(|f| f.nid == s)) {
            self.sel_folder = None;
        }
        self.load_msgs();
    }

    fn load_msgs(&mut self) {
        self.msgs = match self.sel_folder {
            Some(f) => pstlab::rows(&self.engine, &self.path, f).unwrap_or_else(|e| {
                self.log.push_str(&format!("messages: {e}\n"));
                Vec::new()
            }),
            None => Vec::new(),
        };
        self.checked = vec![false; self.msgs.len()];
    }

    fn selected(&self) -> String {
        self.msgs.iter().zip(&self.checked).filter(|(_, c)| **c).map(|(m, _)| format!("0x{:x}", m.nid)).collect::<Vec<_>>().join("+")
    }

    fn folder_name(&self, nid: Option<u32>) -> String {
        match nid {
            None => "(none)".into(),
            Some(n) => self.folders.iter().find(|f| f.nid == n).map_or(format!("0x{n:x}"), |f| format!("{} (0x{n:x})", f.name)),
        }
    }

    fn work_copy(&mut self, src: &str, dst: String) {
        let _ = std::fs::remove_file(&dst);
        match std::fs::copy(src, &dst) {
            Ok(_) => {
                if let Ok(m) = std::fs::metadata(&dst) {
                    let mut p = m.permissions();
                    #[allow(clippy::permissions_set_readonly_false)]
                    p.set_readonly(false);
                    let _ = std::fs::set_permissions(&dst, p);
                }
                self.say(&format!("copied {src} -> {dst}"));
                self.path = dst;
                self.sel_folder = None;
                self.refresh();
            }
            Err(e) => self.say(&format!("copy failed: {e}")),
        }
    }

    fn start_suite(&mut self, filter: &str) {
        let (tx, rx) = channel();
        let exe = std::env::current_exe().unwrap().with_file_name(if cfg!(windows) { "pstdiff.exe" } else { "pstdiff" });
        let filter = filter.to_string();
        std::thread::spawn(move || {
            let _ = tx.send(format!("running {} {filter} ...", exe.display()));
            match std::process::Command::new(&exe).arg(&filter).output() {
                Ok(o) => {
                    let _ = tx.send(String::from_utf8_lossy(&o.stdout).into_owned());
                    let _ = tx.send(String::from_utf8_lossy(&o.stderr).into_owned());
                }
                Err(e) => {
                    let _ = tx.send(format!("could not start pstdiff: {e} (build it: cargo build --release -p pstlab)"));
                }
            }
        });
        self.bg = Some(rx);
    }
}

fn clean(s: &str) -> String {
    s.replace([',', ';'], " ")
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

/// The folder tree's label for a folder (also used by the headless tests to find it).
fn folder_label(f: &FolderLine) -> String {
    format!("{}{}  ({}/{})", "    ".repeat(f.depth), f.name, f.unread, f.count)
}

impl App {
    fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if let Some(rx) = &self.bg {
            let mut got = Vec::new();
            while let Ok(s) = rx.try_recv() {
                got.push(s);
            }
            for s in got {
                self.say(&s);
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(300));
        }

        egui::Panel::top("top").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Engine:");
                let before = self.engine.clone();
                ui.radio_value(&mut self.engine, "c".to_string(), "C (openpst)");
                ui.radio_value(&mut self.engine, "rs".to_string(), "Rust (openpst-rs)");
                if before != self.engine {
                    self.refresh();
                }
                ui.separator();
                let l = ui.label("File:");
                ui.add(egui::TextEdit::singleline(&mut self.path).desired_width(360.0)).labelled_by(l.id);
                if ui.button("Open / Reload").clicked() {
                    self.refresh();
                }
                if ui.button("New PST").clicked() {
                    self.sel_folder = None;
                    self.run("create,PST Lab");
                }
                if ui.button("Work copy of h1").on_hover_text("copies F:/PSTWork/h1_orig.pst (2.8 GB)").clicked() {
                    self.work_copy(&format!("{WORK}/h1_orig.pst"), format!("{}/lab_h1.pst", self.work_dir));
                }
                if ui.button("Work copy of h2").on_hover_text("copies F:/PSTWork/h2_orig.pst (930 MB)").clicked() {
                    self.work_copy(&format!("{WORK}/h2_orig.pst"), format!("{}/lab_h2.pst", self.work_dir));
                }
            });
            ui.horizontal(|ui| {
                if ui.button("Check").clicked() {
                    self.run("check");
                }
                if ui.button("Fix (count only)").clicked() {
                    self.run("fix,0");
                }
                if ui.button("Fix (repair)").clicked() {
                    self.run("fix,1;fix,0;check");
                }
                ui.separator();
                if ui.button("Run differential suite (new PSTs)").clicked() {
                    self.start_suite("new_");
                }
                if ui.button("Run full suite (h1/h2 copies, slow)").clicked() {
                    self.start_suite("");
                }
                if ui.button("Clear log").clicked() {
                    self.log.clear();
                }
            });
        });

        egui::Panel::bottom("log").resizable(true).default_size(220.0).show(ui, |ui| {
            egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                ui.add(egui::TextEdit::multiline(&mut self.log.as_str()).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY));
            });
        });

        egui::Panel::left("folders").resizable(true).default_size(280.0).show(ui, |ui| {
            ui.heading("Folders");
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let mut clicked = None;
                for f in &self.folders {
                    let txt = folder_label(f);
                    if ui.selectable_label(self.sel_folder == Some(f.nid), txt).clicked() {
                        clicked = Some(f.nid);
                    }
                }
                if let Some(c) = clicked {
                    self.sel_folder = Some(c);
                    self.load_msgs();
                }
            });
        });

        egui::Panel::right("actions").resizable(true).default_size(300.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.heading("Folder");
                ui.label(format!("Selected: {}", self.folder_name(self.sel_folder)));
                ui.label(format!("Target:   {}", self.folder_name(self.target)));
                if ui.button("Use selected as target").clicked() {
                    self.target = self.sel_folder;
                }
                ui.horizontal(|ui| {
                    let l = ui.label("Name:");
                    ui.text_edit_singleline(&mut self.name).labelled_by(l.id);
                });
                let sel = self.sel_folder;
                let tgt = self.target;
                let nm = clean(&self.name);
                ui.add_enabled_ui(sel.is_some(), |ui| {
                    let f = sel.unwrap_or(0);
                    if ui.button("New subfolder").clicked() {
                        self.run(&format!("fcreate,0x{f:x},{nm}"));
                    }
                    if ui.button("Rename").clicked() {
                        self.run(&format!("frename,0x{f:x},{nm}"));
                    }
                    if ui.add_enabled(tgt.is_some(), egui::Button::new("Move folder into target")).clicked() {
                        self.run(&format!("fmove,0x{f:x},0x{:x}", tgt.unwrap_or(0)));
                    }
                    if ui.button("Delete (to Deleted Items)").clicked() {
                        self.run(&format!("fdelete,0x{f:x}"));
                    }
                    if ui.button("Purge (permanent)").clicked() {
                        self.run(&format!("fpurge,0x{f:x}"));
                    }
                    if ui.button("Is protected?").clicked() {
                        self.run(&format!("ro;fprot,0x{f:x}"));
                    }
                    ui.horizontal(|ui| {
                        let b = ui.button("Import test messages:");
                        if b.clicked() {
                            let n: usize = self.import_n.trim().parse().unwrap_or(1).clamp(1, 500);
                            self.run(&format!("import,0x{f:x},{n}"));
                        }
                        ui.add(egui::TextEdit::singleline(&mut self.import_n).desired_width(40.0)).labelled_by(b.id);
                    });
                });

                ui.separator();
                ui.heading("Messages");
                let s = self.selected();
                let n = self.checked.iter().filter(|c| **c).count();
                ui.label(format!("{n} checked"));
                ui.horizontal(|ui| {
                    if ui.button("All").clicked() {
                        self.checked.iter_mut().for_each(|c| *c = true);
                    }
                    if ui.button("None").clicked() {
                        self.checked.iter_mut().for_each(|c| *c = false);
                    }
                });
                ui.add_enabled_ui(n > 0, |ui| {
                    let t = tgt.unwrap_or(0);
                    if ui.add_enabled(tgt.is_some(), egui::Button::new("Move to target")).clicked() {
                        self.run(&format!("move,0x{t:x},{s}"));
                    }
                    if ui.add_enabled(tgt.is_some(), egui::Button::new("Copy to target")).clicked() {
                        self.run(&format!("copy,0x{t:x},{s}"));
                    }
                    if ui.button("Delete (Outlook semantics)").clicked() {
                        self.run(&format!("delete,{s}"));
                    }
                    if ui.button("Purge (permanent)").clicked() {
                        self.run(&format!("purge,{s}"));
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Mark read").clicked() {
                            self.run(&format!("state,1,-1,{s}"));
                        }
                        if ui.button("Mark unread").clicked() {
                            self.run(&format!("state,0,-1,{s}"));
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Flag").clicked() {
                            self.run(&format!("state,-1,2,{s}"));
                        }
                        if ui.button("Complete").clicked() {
                            self.run(&format!("state,-1,1,{s}"));
                        }
                        if ui.button("Clear flag").clicked() {
                            self.run(&format!("state,-1,0,{s}"));
                        }
                    });
                });

                ui.separator();
                ui.heading("Copy to another PST");
                let l = ui.label("File:");
                ui.add(egui::TextEdit::singleline(&mut self.other_path).desired_width(260.0)).labelled_by(l.id);
                ui.horizontal(|ui| {
                    if ui.button("Create it").clicked() {
                        let o = self.other_path.clone();
                        self.run_on(o, "create,PST Lab Other");
                    }
                    if ui.add_enabled(n > 0, egui::Button::new("Copy checked into its top folder")).clicked() {
                        let (o, src) = (self.other_path.clone(), self.path.clone());
                        self.run_on(o.clone(), &format!("xcopy,{src},ipm,{s};dump"));
                        self.path = src;
                        self.refresh();
                    }
                });
            });
        });

        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading(format!("Messages in {}", self.folder_name(self.sel_folder)));
            let h = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
            let nrows = self.msgs.len();
            egui::ScrollArea::both().auto_shrink([false, false]).show_rows(ui, h, nrows, |ui, range| {
                for i in range {
                    let m = &self.msgs[i];
                    ui.horizontal(|ui| {
                        let cb = ui.checkbox(&mut self.checked[i], "");
                        let flag = match m.flag {
                            2 => "F",
                            1 => "C",
                            _ => " ",
                        };
                        let txt = format!("{} {} 0x{:<8x} {:<20} {:>9} ", if m.read { " " } else { "●" }, flag, m.nid, m.received, m.size);
                        let row = ui.label(egui::RichText::new(txt).monospace());
                        cb.labelled_by(row.id); // the row text (with the NID) names the checkbox
                        // sender and subject: real mail has symbols and emoji the monospace font lacks; the proportional
                        // family falls back to the emoji fonts
                        ui.add_sized([220.0, h], egui::Label::new(&m.sender).truncate());
                        ui.add(egui::Label::new(&m.subject).truncate());
                    });
                }
            });
        });
    }
}

fn main() -> eframe::Result<()> {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1400.0, 860.0]).with_title("PST Lab — C vs Rust PST engine"),
        ..Default::default()
    };
    eframe::run_native("PST Lab", opts, Box::new(|_cc| Ok(Box::new(App::default()))))
}

#[cfg(test)]
mod tests {
    //! Headless GUI tests: egui_kittest drives the real PST Lab UI (the same `draw` code, no window) by button label.
    //!
    //! Each `gui_*_c_vs_rust` test re-runs this test binary once per engine (`child_*`), so every engine runs in its own process
    //! with `OPST_TEST_RANDOM=1` and `OPST_TEST_NOW` set before start (the C runtime reads its environment only once). The child
    //! clicks through a scenario and asserts the effect of every click; the parent then compares the two logs and the resulting
    //! PST files byte for byte.
    //!
    //! Run: `cargo test -p pstlab --features gui --bin pstlab` (new PSTs, a few seconds).
    //! The h1/h2 copies (need F:/PSTWork/h1_orig.pst / h2_orig.pst, slow): add `-- --ignored`.

    use super::*;
    use egui::Role;
    use egui_kittest::kittest::{By, Queryable};
    use egui_kittest::Harness;
    use std::path::PathBuf;

    const NOW: &str = "1767225600";

    struct Lab {
        h: Harness<'static, App>,
    }

    impl Lab {
        fn new(engine: &str, dir: &str) -> Self {
            let app = App {
                engine: engine.into(),
                work_dir: dir.into(),
                path: format!("{dir}/lab.pst"),
                other_path: format!("{dir}/lab_other.pst"),
                ..App::default()
            };
            let h = Harness::builder()
                .with_size(egui::vec2(1800.0, 1400.0))
                .allow_missing_glyphs() // as in the app: mail text has symbols the bundled fonts lack, drawn as boxes
                .build_ui_state(|ui, app: &mut App| app.draw(ui), app);
            Lab { h }
        }
        fn app(&self) -> &App {
            self.h.state()
        }
        fn app_mut(&mut self) -> &mut App {
            self.h.state_mut()
        }
        /// Clicks the control with this label. A button that also labels a text field (Import) counts: kittest leaves such
        /// label nodes out by default, so they are included here, and text fields are skipped.
        fn click(&mut self, label: &str) {
            self.h.get(By::new().label(label).include_labels().predicate(|n| n.role() != Role::TextInput)).click();
            self.h.run();
        }
        /// For a label shown twice ("Purge (permanent)" for the folder, then for the messages): n = 0 is the first.
        fn click_nth(&mut self, label: &str, n: usize) {
            self.h.get_all_by_label(label).nth(n).unwrap_or_else(|| panic!("no #{n} {label:?}")).click();
            self.h.run();
        }
        fn find(&self, name: &str) -> Option<FolderLine> {
            let v: Vec<_> = self.app().folders.iter().filter(|f| f.name == name).cloned().collect();
            assert!(v.len() < 2, "folder {name:?} is ambiguous");
            v.into_iter().next()
        }
        fn folder(&self, name: &str) -> FolderLine {
            self.find(name).unwrap_or_else(|| panic!("no folder {name:?}\n{}", self.summary()))
        }
        fn count(&self, name: &str) -> i32 {
            self.folder(name).count
        }
        /// The folder directly above `name` in the tree.
        fn parent(&self, name: &str) -> String {
            let fs = &self.app().folders;
            let i = fs.iter().position(|f| f.name == name).unwrap();
            let d = fs[i].depth;
            fs[..i].iter().rev().find(|f| f.depth + 1 == d).map_or("(root)".into(), |f| f.name.clone())
        }
        fn select(&mut self, name: &str) {
            let f = self.folder(name);
            self.click(&folder_label(&f));
            assert_eq!(self.app().sel_folder, Some(f.nid), "selecting {name:?}");
        }
        fn check_rows(&mut self, rows: &[usize]) {
            self.click("None");
            for &i in rows {
                self.app_mut().checked[i] = true;
            }
            self.h.run();
            self.h.get_by_label(&format!("{} checked", rows.len()));
        }
        fn set_name(&mut self, n: &str) {
            self.app_mut().name = n.into();
            self.h.run();
        }
        fn msg(&self, nid: u32) -> MsgLine {
            self.app().msgs.iter().find(|m| m.nid == nid).cloned().unwrap_or_else(|| panic!("no message 0x{nid:x}"))
        }
        /// The result of the last operation: the text after " -> " on the log's last result line.
        fn last(&self) -> String {
            self.app().log.lines().rev().find_map(|l| l.split_once(" -> ").map(|(_, r)| r.to_string())).unwrap_or_default()
        }
        /// Clicks a button that must run an operation (a new result line in the log).
        fn op(&mut self, label: &str) {
            let n = self.app().log.matches(" -> ").count();
            self.click(label);
            assert!(self.app().log.matches(" -> ").count() > n, "{label:?} ran nothing
--- log ---
{}", self.app().log);
        }
        fn ok(&self, what: &str) {
            let r = self.last();
            assert!(r.starts_with("Ok"), "{what}: {r}\n--- log ---\n{}", self.app().log);
        }
        fn refused(&self, what: &str) {
            let r = self.last();
            assert!(r.starts_with("Err("), "{what} should be refused: {r}");
        }
        fn clean_check(&self, what: &str) {
            let r = self.last();
            assert!(r.starts_with("Ok(CheckReport { problems: 0,"), "{what}: {r}\n--- log ---\n{}", self.app().log);
        }
        /// The folder tree with counts, and the unread count must match the list.
        fn summary(&self) -> String {
            self.app().folders.iter().map(|f| format!("{}{} {}/{}\n", "  ".repeat(f.depth), f.name, f.unread, f.count)).collect()
        }
        fn unread_matches(&self, name: &str) {
            let f = self.folder(name);
            let n = self.app().msgs.iter().filter(|m| !m.read).count() as i32;
            assert_eq!(f.unread, n, "unread count of {name:?}");
            assert_eq!(f.count, self.app().msgs.len() as i32, "content count of {name:?}");
        }
        /// Re-reads the file with the other engine (radio button) and back: same tree, and the other engine's checker is clean.
        fn cross_read(&mut self) {
            let before = self.summary();
            let (me, other) = if self.app().engine == "c" { ("C (openpst)", "Rust (openpst-rs)") } else { ("Rust (openpst-rs)", "C (openpst)") };
            self.click(other);
            assert_eq!(self.summary(), before, "the other engine reads a different tree");
            self.click("Check");
            self.clean_check("check by the other engine");
            self.click(me);
            assert_eq!(self.summary(), before);
        }
        fn finish(&self, dir: &str) {
            std::fs::write(format!("{dir}/gui.log"), &self.app().log).unwrap();
            std::fs::write(format!("{dir}/tree.txt"), self.summary()).unwrap();
        }
    }

    /// Every button of the GUI on a new PST.
    fn scenario_new(lab: &mut Lab) {
        lab.click("New PST");
        lab.ok("create");
        for f in ["PST Lab", "Deleted Items"] {
            lab.folder(f);
        }

        // folders: create (',' and ';' are script separators: the GUI turns them into spaces; ':' must survive)
        lab.select("PST Lab");
        for n in ["Src", "Dst", "A:B", "Odd, name; x"] {
            lab.set_name(n);
            lab.click("New subfolder");
            lab.ok(n);
        }
        assert_eq!(lab.parent("A:B"), "PST Lab");
        assert_eq!(lab.parent("Odd  name  x"), "PST Lab");
        lab.select("Dst");
        lab.click("Use selected as target");
        assert_eq!(lab.app().target, Some(lab.folder("Dst").nid));

        // import
        lab.select("Src");
        lab.app_mut().import_n = "6".into();
        lab.op("Import test messages:");
        lab.ok("import");
        assert_eq!(lab.count("Src"), 6);
        assert_eq!(lab.app().msgs.len(), 6);
        lab.unread_matches("Src");
        lab.click("All");
        lab.h.get_by_label("6 checked");
        lab.click("None");
        lab.h.get_by_label("0 checked");

        // messages: move, copy
        let moved = [lab.app().msgs[0].nid, lab.app().msgs[1].nid];
        lab.check_rows(&[0, 1]);
        lab.click("Move to target");
        lab.ok("move");
        assert_eq!((lab.count("Src"), lab.count("Dst")), (4, 2));
        assert!(lab.app().msgs.iter().all(|m| !moved.contains(&m.nid)), "moved messages still listed in Src");
        lab.check_rows(&[0]);
        lab.click("Copy to target");
        lab.ok("copy");
        assert_eq!((lab.count("Src"), lab.count("Dst")), (4, 3));

        // read / unread, flags
        let m0 = lab.app().msgs[0].nid;
        lab.check_rows(&[0]);
        lab.click("Mark read");
        lab.ok("read");
        assert!(lab.msg(m0).read);
        lab.unread_matches("Src");
        lab.check_rows(&[0]);
        lab.click("Mark unread");
        lab.ok("unread");
        assert!(!lab.msg(m0).read);
        lab.unread_matches("Src");
        let m1 = lab.app().msgs[1].nid;
        for (b, v) in [("Flag", 2), ("Complete", 1), ("Clear flag", 0)] {
            lab.check_rows(&[1]);
            lab.click(b);
            lab.ok(b);
            assert_eq!(lab.msg(m1).flag, v, "{b}
{}", lab.app().log);
        }

        // delete: first to Deleted Items, then (from Deleted Items) for good; purge
        lab.check_rows(&[2]);
        lab.click("Delete (Outlook semantics)");
        lab.ok("delete");
        assert_eq!((lab.count("Src"), lab.count("Deleted Items")), (3, 1));
        lab.select("Deleted Items");
        lab.check_rows(&[0]);
        lab.click("Delete (Outlook semantics)");
        lab.ok("delete from Deleted Items");
        assert_eq!(lab.count("Deleted Items"), 0);
        lab.select("Src");
        lab.check_rows(&[0]);
        lab.click_nth("Purge (permanent)", 1);
        lab.ok("purge messages");
        assert_eq!(lab.count("Src"), 2);
        lab.unread_matches("Src");

        // folders: rename, move, delete twice, purge
        lab.select("A:B");
        lab.set_name("Renamed");
        lab.click("Rename");
        lab.ok("rename");
        assert!(lab.find("A:B").is_none());
        lab.select("Odd  name  x");
        lab.click("Move folder into target");
        lab.ok("folder move");
        assert_eq!(lab.parent("Odd  name  x"), "Dst");
        lab.select("Renamed");
        lab.click("Delete (to Deleted Items)");
        lab.ok("folder delete");
        assert_eq!(lab.parent("Renamed"), "Deleted Items");
        lab.select("Renamed");
        lab.click("Delete (to Deleted Items)");
        lab.ok("folder delete from Deleted Items");
        assert!(lab.find("Renamed").is_none());
        lab.select("Odd  name  x");
        lab.click_nth("Purge (permanent)", 0);
        lab.ok("folder purge");
        assert!(lab.find("Odd  name  x").is_none());

        // special folders are refused
        lab.select("Deleted Items");
        lab.click("Is protected?");
        assert_eq!(lab.last(), "Ok(true)");
        lab.set_name("Nope");
        for b in ["Rename", "Delete (to Deleted Items)"] {
            lab.click(b);
            lab.refused(b);
        }
        lab.click_nth("Purge (permanent)", 0);
        lab.refused("purge Deleted Items");
        lab.folder("Deleted Items");
        lab.select("PST Lab");
        lab.click("Is protected?");
        assert_eq!(lab.last(), "Ok(true)");
        lab.select("Src");
        lab.click("Is protected?");
        assert_eq!(lab.last(), "Ok(false)");

        // copy into another PST
        lab.click("Create it");
        lab.ok("create other");
        lab.select("Dst");
        lab.click("All");
        lab.click("Copy checked into its top folder");
        lab.ok("xcopy");
        assert!(lab.app().log.contains("\"PST Lab Other\" count=3 unread="), "xcopy count:\n{}", lab.app().log);
        assert!(lab.app().path.ends_with("/lab.pst"));

        // checker and fixer
        lab.click("Check");
        lab.clean_check("check");
        lab.click("Fix (count only)");
        lab.ok("fix count");
        lab.click("Fix (repair)");
        lab.clean_check("fix repair");
        let before = lab.summary();
        lab.click("Open / Reload");
        assert_eq!(lab.summary(), before);
        lab.cross_read();
    }

    /// A work copy of h2 (ScanPST: 4 stale FMap bytes), edited through the GUI, then repaired.
    fn scenario_h2(lab: &mut Lab) {
        lab.click("Work copy of h2");
        assert!(lab.app().path.ends_with("/lab_h2.pst"));
        lab.click("Check");
        assert!(lab.last().contains("amap_problems: 4,"), "h2 check: {}", lab.last());
        lab.click("Fix (count only)");
        lab.ok("fix count");

        lab.select("Archive");
        lab.click("Use selected as target");
        lab.select("Amex");
        let (amex, arch, del) = (lab.count("Amex"), lab.count("Archive"), lab.count("Deleted Items"));
        lab.check_rows(&[0, 1, 2]);
        lab.click("Move to target");
        lab.ok("move");
        assert_eq!((lab.count("Amex"), lab.count("Archive")), (amex - 3, arch + 3));
        lab.check_rows(&[0, 1]);
        lab.click("Copy to target");
        lab.ok("copy");
        assert_eq!(lab.count("Archive"), arch + 5);
        let m = lab.app().msgs[3].nid;
        lab.check_rows(&[3]);
        lab.click("Flag");
        assert_eq!(lab.msg(m).flag, 2);
        lab.check_rows(&[3]);
        lab.click("Mark unread");
        assert!(!lab.msg(m).read);
        lab.unread_matches("Amex");
        lab.check_rows(&[4, 5]);
        lab.click("Delete (Outlook semantics)");
        lab.ok("delete");
        assert_eq!((lab.count("Amex"), lab.count("Deleted Items")), (amex - 5, del + 2));

        lab.select("Archive");
        lab.set_name("Lab: Test");
        lab.click("New subfolder");
        lab.ok("fcreate");
        lab.select("Lab: Test");
        lab.app_mut().import_n = "4".into();
        lab.op("Import test messages:");
        lab.ok("import");
        assert_eq!(lab.count("Lab: Test"), 4);
        lab.select("Deleted Items"); // h2's "Sent" is an ordinary folder; Deleted Items is special
        lab.click("Move folder into target");
        lab.refused("moving Deleted Items");
        lab.select("Cars");
        lab.click("Move folder into target");
        lab.ok("folder move");
        assert_eq!(lab.parent("Cars"), "Archive");
        lab.select("Lab: Test");
        lab.click("Delete (to Deleted Items)");
        lab.ok("folder delete");
        assert_eq!(lab.parent("Lab: Test"), "Deleted Items");
        lab.select("Deleted Items");
        lab.click("Rename");
        lab.refused("rename Deleted Items");

        lab.click("Fix (repair)");
        lab.clean_check("h2 after repair");
        lab.cross_read();
    }

    /// A work copy of h1 (ScanPST: 55 stale FMap bytes, 187 rows without an ID): check, repair, then edit and re-check.
    fn scenario_h1(lab: &mut Lab) {
        lab.click("Work copy of h1");
        assert!(lab.app().path.ends_with("/lab_h1.pst"));
        lab.click("Check");
        assert!(!lab.last().starts_with("Ok(CheckReport { problems: 0,"), "h1 should have problems: {}", lab.last());
        lab.click("Fix (repair)");
        lab.clean_check("h1 after repair");

        let ipm = lab.app().ipm;
        let top = lab.app().folders.iter().find(|f| f.nid == ipm).unwrap().name.clone();
        lab.select(&top);
        lab.set_name("Lab");
        lab.click("New subfolder");
        lab.ok("fcreate");
        lab.select("Lab");
        lab.app_mut().import_n = "3".into();
        lab.op("Import test messages:");
        assert_eq!(lab.count("Lab"), 3);
        let del = lab.count("Deleted Items");
        lab.check_rows(&[0]);
        lab.click("Delete (Outlook semantics)");
        assert_eq!((lab.count("Lab"), lab.count("Deleted Items")), (2, del + 1));
        lab.click("Check");
        lab.clean_check("h1 after edits");
        lab.cross_read();
    }

    // ---- child processes (one engine each) ----------------------------------------------------------------------------------------

    fn child(f: fn(&mut Lab)) {
        let (Ok(engine), Ok(dir)) = (std::env::var("PSTLAB_GUI_ENGINE"), std::env::var("PSTLAB_GUI_DIR")) else {
            return; // only does something when started by a gui_* test
        };
        let mut lab = Lab::new(&engine, &dir);
        f(&mut lab);
        lab.finish(&dir);
    }

    #[test]
    fn child_new() {
        child(scenario_new);
    }

    #[test]
    fn child_h2() {
        child(scenario_h2);
    }

    #[test]
    fn child_h1() {
        child(scenario_h1);
    }

    /// Runs `child` once per engine, then compares the logs and the files.
    fn c_vs_rust(kind: &str, child: &str, files: &[&str], base: PathBuf) {
        let mut logs = Vec::new();
        for e in ["c", "rs"] {
            let dir = base.join(kind).join(e);
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let d = dir.to_string_lossy().replace('\\', "/");
            let t = std::time::Instant::now();
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([&format!("tests::{child}"), "--exact", "--nocapture", "--test-threads=1"])
                .env("PSTLAB_GUI_ENGINE", e)
                .env("PSTLAB_GUI_DIR", &d)
                .env("OPST_TEST_RANDOM", "1")
                .env("OPST_TEST_NOW", NOW)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{kind}/{e} failed:\n{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let log = std::fs::read_to_string(dir.join("gui.log")).unwrap();
            let log = log.replace(&d, "<dir>").replace("[C]", "[engine]").replace("[Rust]", "[engine]");
            println!("{kind}/{e}: {} lines of log, {:.1}s", log.lines().count(), t.elapsed().as_secs_f64());
            logs.push((dir, log));
        }
        let (a, b) = (&logs[0].1, &logs[1].1);
        if a != b {
            let (i, (x, y)) = a.lines().zip(b.lines()).enumerate().find(|(_, (x, y))| x != y).unwrap_or((0, ("", "")));
            panic!("{kind}: logs differ at line {}:\n  C:    {x}\n  Rust: {y}", i + 1);
        }
        for f in files {
            let (x, y) = (std::fs::read(logs[0].0.join(f)).unwrap(), std::fs::read(logs[1].0.join(f)).unwrap());
            assert!(x == y, "{kind}: {f} differs between the engines ({} vs {} bytes)", x.len(), y.len());
        }
        for (dir, _) in &logs {
            for f in files {
                let _ = std::fs::remove_file(dir.join(f)); // the big work copies; the logs stay
            }
        }
    }

    #[test]
    fn gui_new_pst_c_vs_rust() {
        c_vs_rust("new", "child_new", &["lab.pst", "lab_other.pst"], std::env::temp_dir().join("pstlab_gui"));
    }

    #[test]
    #[ignore = "needs F:/PSTWork/h2_orig.pst; copies 930 MB twice"]
    fn gui_h2_c_vs_rust() {
        c_vs_rust("h2", "child_h2", &["lab_h2.pst"], PathBuf::from(WORK).join("gui"));
    }

    #[test]
    #[ignore = "needs F:/PSTWork/h1_orig.pst; copies 2.8 GB twice"]
    fn gui_h1_c_vs_rust() {
        c_vs_rust("h1", "child_h1", &["lab_h1.pst"], PathBuf::from(WORK).join("gui"));
    }
}
