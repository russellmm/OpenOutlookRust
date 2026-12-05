//! pstdiff [scenario-name-filter]: for every scenario, copies its base file twice into the work folder, runs the script with the C
//! engine and with the Rust engine (separate processes, OPST_TEST_RANDOM=1, fixed OPST_TEST_NOW) and compares the logs and the
//! resulting files byte for byte. The originals in PST_Test are never opened for writing.
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

const WORK: &str = "F:/PSTWork/diff";
const H1: &str = "F:/PSTWork/h1_orig.pst";
const H2: &str = "F:/PSTWork/h2_orig.pst";

struct Sc {
    name: &'static str,
    base: Option<&'static str>,
    script: String,
}

fn scenarios() -> Vec<Sc> {
    let new = |name, s: &str| Sc { name, base: None, script: format!("create,PST Lab;{s}") };
    let h2 = |name, s: &str| Sc { name, base: Some(H2), script: s.to_string() };
    let h1 = |name, s: &str| Sc { name, base: Some(H1), script: s.to_string() };
    vec![
        new("new_empty", "dump;check"),
        new("new_folders", "fcreate,ipm,Projects;fcreate,last,Sub A;fcreate,p:Projects,Sub B,IPF.Note;frename,p:Projects/Sub B,Sub B2;fmove,p:Projects/Sub A,ipm;fcreate,ipm,projects;fprot,ipm;fprot,p:Projects;dump;check"),
        new("new_import", "fcreate,ipm,Box;import,last,7;dump;check"),
        new("new_msgops", "fcreate,ipm,Box;import,last,9;fcreate,ipm,Other;move,p:Other,m:p:Box:0:3;copy,p:Other,m:p:Box:0:2;state,1,2,m:p:Other:0:4;state,0,-1,m:p:Box:1:2;delete,m:p:Box:0:2;delete,m:deleted:0:1;purge,m:p:Other:0:1;dump;check"),
        new("new_folder_delete", "fcreate,ipm,Gone;import,last,4;fcreate,p:Gone,Child;import,last,2;fdelete,p:Gone;dump;fdelete,p:Deleted Items/Gone;fcreate,ipm,Purge me;import,last,3;fpurge,p:Purge me;dump;check"),
        new("new_fix", "fcreate,ipm,Box;import,last,5;fix,0;fix,1;fix,0;check"),
        new("new_xcopy_h2", &format!("fcreate,ipm,Copied;xcopy,{H2},last,m:p:Amex:0:25;dump;check;fix,0")),
        h2("h2_check", "fix,0;check;dump"),
        h2("h2_fix", "fix,1;fix,0;check"),
        h2("h2_msgops", "fcreate,ipm,Lab;copy,p:Lab,m:p:Amex:0:10;move,p:Lab,m:p:Sent:10:5;state,0,2,m:p:Lab:0:6;delete,m:p:Lab:0:3;purge,m:p:Lab:0:2;import,p:Lab,4;dump;check"),
        h2("h2_folders", "fcreate,ipm,Lab F;fcreate,last,Inner;frename,p:Lab F,Lab G;fmove,p:Lab G/Inner,ipm;frename,p:Deleted Items,Nope;fdelete,p:Amex;fprot,p:Amex;fprot,p:Deleted Items;fdelete,p:Lab G;fpurge,p:Inner;dump;check"),
        h1("h1_check", "fix,0;check"),
        h1("h1_fix", "fix,1;fix,0;check"),
    ]
}

fn cmp_files(a: &Path, b: &Path) -> Result<Option<(u64, u64)>, String> {
    let (mut fa, mut fb) = (File::open(a).map_err(|e| e.to_string())?, File::open(b).map_err(|e| e.to_string())?);
    let (la, lb) = (fa.metadata().unwrap().len(), fb.metadata().unwrap().len());
    let mut first: Option<u64> = None;
    let mut ndiff = 0u64;
    let (mut ba, mut bb) = (vec![0u8; 1 << 22], vec![0u8; 1 << 22]);
    let mut off = 0u64;
    loop {
        let na = read_full(&mut fa, &mut ba);
        let nb = read_full(&mut fb, &mut bb);
        let n = na.min(nb);
        for i in 0..n {
            if ba[i] != bb[i] {
                ndiff += 1;
                first.get_or_insert(off + i as u64);
            }
        }
        if na != nb {
            ndiff += (na.max(nb) - n) as u64;
            first.get_or_insert(off + n as u64);
        }
        if na == 0 || nb == 0 {
            break;
        }
        off += n as u64;
    }
    if la != lb {
        first.get_or_insert(la.min(lb));
    }
    Ok(first.map(|f| (f, ndiff)))
}

fn read_full(f: &mut File, b: &mut [u8]) -> usize {
    let mut n = 0;
    while n < b.len() {
        match f.read(&mut b[n..]) {
            Ok(0) | Err(_) => break,
            Ok(k) => n += k,
        }
    }
    n
}

fn run(engine: &str, file: &Path, script: &str) -> String {
    let exe = std::env::current_exe().unwrap().with_file_name(if cfg!(windows) { "pstop.exe" } else { "pstop" });
    let out = Command::new(exe)
        .args([engine, file.to_str().unwrap(), script])
        .env("OPST_TEST_RANDOM", "1")
        .env("OPST_TEST_NOW", "1767225600")
        .output()
        .expect("run pstop");
    let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        s.push_str(&format!("EXIT {:?}\n{}", out.status.code(), String::from_utf8_lossy(&out.stderr)));
    }
    s
}

fn main() {
    let filter = std::env::args().nth(1).unwrap_or_default();
    std::fs::create_dir_all(WORK).unwrap();
    let mut fails = 0;
    for sc in scenarios().into_iter().filter(|s| s.name.contains(filter.as_str())) {
        let fc = PathBuf::from(format!("{WORK}/{}_c.pst", sc.name));
        let fr = PathBuf::from(format!("{WORK}/{}_rs.pst", sc.name));
        for f in [&fc, &fr] {
            let _ = std::fs::remove_file(f);
            if let Some(b) = sc.base {
                std::fs::copy(b, f).expect("copy base");
                let mut perm = std::fs::metadata(f).unwrap().permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                perm.set_readonly(false); // the base copies are kept read-only
                std::fs::set_permissions(f, perm).unwrap();
            }
        }
        let t = std::time::Instant::now();
        let lc = run("c", &fc, &sc.script);
        let lr = run("rs", &fr, &sc.script);
        std::fs::write(format!("{WORK}/{}_c.log", sc.name), &lc).unwrap();
        std::fs::write(format!("{WORK}/{}_rs.log", sc.name), &lr).unwrap();
        let logs_same = lc == lr;
        let bytes = cmp_files(&fc, &fr);
        let ok = logs_same && matches!(bytes, Ok(None));
        if !ok {
            fails += 1;
        }
        println!(
            "{:<20} {}  logs {}  bytes {}  ({:.1}s)",
            sc.name,
            if ok { "PASS" } else { "FAIL" },
            if logs_same { "same" } else { "DIFFER" },
            match &bytes {
                Ok(None) => "identical".to_string(),
                Ok(Some((off, n))) => format!("differ at 0x{off:x} ({n} bytes)"),
                Err(e) => format!("error {e}"),
            },
            t.elapsed().as_secs_f64()
        );
        if !logs_same {
            for (i, (a, b)) in lc.lines().zip(lr.lines()).enumerate() {
                if a != b {
                    println!("    line {i}:\n      C : {a}\n      RS: {b}");
                    break;
                }
            }
        }
        if ok && sc.base.is_some() {
            let _ = std::fs::remove_file(&fc);
            let _ = std::fs::remove_file(&fr);
        }
    }
    println!("{fails} scenario(s) failed");
    std::process::exit(if fails == 0 { 0 } else { 1 });
}
