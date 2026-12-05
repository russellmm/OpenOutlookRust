//! PST Lab: a small test GUI for the PST engines. Pick the engine (C or Rust), open a WORKING COPY of a PST (never the originals),
//! browse folders and messages, and run folder / message operations, imports, cross-file copies, the checker and the fixer. Every action
//! is an operation script (the same as `pstop` runs), shown in the log with its result. "Run differential suite" runs `pstdiff`.

use std::sync::mpsc::{channel, Receiver};

use eframe::egui;
use pstlab::{FolderLine, MsgLine};

const WORK: &str = "F:/PSTWork";

struct App {
    engine: String,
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
                ui.label("File:");
                ui.add(egui::TextEdit::singleline(&mut self.path).desired_width(360.0));
                if ui.button("Open / Reload").clicked() {
                    self.refresh();
                }
                if ui.button("New PST").clicked() {
                    self.sel_folder = None;
                    self.run("create,PST Lab");
                }
                if ui.button("Work copy of h1").on_hover_text("copies F:/PSTWork/h1_orig.pst (2.8 GB)").clicked() {
                    self.work_copy(&format!("{WORK}/h1_orig.pst"), format!("{WORK}/lab_h1.pst"));
                }
                if ui.button("Work copy of h2").on_hover_text("copies F:/PSTWork/h2_orig.pst (930 MB)").clicked() {
                    self.work_copy(&format!("{WORK}/h2_orig.pst"), format!("{WORK}/lab_h2.pst"));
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
                    let txt = format!("{}{}  ({}/{})", "    ".repeat(f.depth), f.name, f.unread, f.count);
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
                    ui.label("Name:");
                    ui.text_edit_singleline(&mut self.name);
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
                        if ui.button("Import test messages:").clicked() {
                            let n: usize = self.import_n.trim().parse().unwrap_or(1).clamp(1, 500);
                            self.run(&format!("import,0x{f:x},{n}"));
                        }
                        ui.add(egui::TextEdit::singleline(&mut self.import_n).desired_width(40.0));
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
                ui.add(egui::TextEdit::singleline(&mut self.other_path).desired_width(260.0));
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
                        ui.checkbox(&mut self.checked[i], "");
                        let flag = match m.flag {
                            2 => "F",
                            1 => "C",
                            _ => " ",
                        };
                        let txt = format!(
                            "{} {} 0x{:<8x} {:<20} {:>9}  {:<28.28}  {}",
                            if m.read { " " } else { "●" },
                            flag,
                            m.nid,
                            m.received,
                            m.size,
                            m.sender,
                            m.subject
                        );
                        ui.label(egui::RichText::new(txt).monospace());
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
