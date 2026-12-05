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
/// The >8 GB file (about 10.4 GB): h1 three times, h2, then h1 a fourth time, built by both engines (byte-identical) with
/// crates/pstlab/scripts/big_build.sh and big_grow.sh (run from F:/PSTWork/big). Only the `big_`
/// scenarios use it, and only when asked for by name (`pstdiff big`): each copies 10.4 GB twice.
/// A small file with duplicate IDs, made by `dup_base()`: two separate processes with the same fixed random stream both import
/// messages, so the second process hands out the first one's IDs again.
const DUP: &str = "F:/PSTWork/diff/dup_base.pst";
const BIG: &str = "F:/PSTWork/big/big_rs.pst";

struct Sc {
    name: &'static str,
    base: Option<&'static str>,
    script: String,
}

fn scenarios() -> Vec<Sc> {
    let new = |name, s: &str| Sc { name, base: None, script: format!("create,PST Lab;{s}") };
    let h2 = |name, s: &str| Sc { name, base: Some(H2), script: s.to_string() };
    let h1 = |name, s: &str| Sc { name, base: Some(H1), script: s.to_string() };
    let big = |name, s: &str| Sc { name, base: Some(BIG), script: s.to_string() };
    let dup = |name, s: &str| Sc { name, base: Some(DUP), script: s.to_string() };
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
        // R14: the fixer gives duplicate IDs new ones (check before: "ID ... maps to"; after: clean)
        dup("dup_ids", "check;fix,0;fix,1;fix,0;check;dump"),
        big("big_check", "ro;dump;fix,0;check"),
        // messages from the start (h1 copy 1), the middle (h1 copy 3, h2 copy) and the end (h1 copy 4, past 8 GB) of the file.
        // Its final check shows 116 idmap problems in BOTH engines, expected: OPST_TEST_RANDOM restarts the same ID stream in every
        // process, and the big file was built in two earlier processes, so new IDs repeat old ones. With real random IDs the same
        // script checks clean in both engines (scripts/big_realrand.sh).
        big(
            "big_ops",
            concat!(
                "fcreate,ipm,Lab;copy,p:Lab,m:p:h2 copy/Amex:0:20;copy,p:Lab,m:p:h1 copy 1/Amazon:0:20;",
                "move,p:Lab,m:p:h1 copy 3/Amazon/Vine:0:10;copy,p:Lab,m:p:h1 copy 4/Amazon/Vine:0:20;",
                "move,p:h1 copy 4,m:p:h1 copy 4/Read:0:30;delete,m:p:h1 copy 4/Banks:0:10;",
                "state,0,2,m:p:Lab:0:15;delete,m:p:Lab:0:5;purge,m:p:Lab:0:3;import,p:Lab,5;",
                "fdelete,p:h1 copy 2/Banks;fpurge,p:h1 copy 2/Comcast;frename,p:h2 copy,h2 renamed;fdelete,p:h1 copy 4/Hobbies;",
                "fmove,p:h1 copy 2/Read,p:Lab;xcopy,F:/PSTWork/h2_orig.pst,p:Lab,m:p:Sent:0:50;fix,1;reopen;dump;check",
            ),
        ),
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

/// Builds DUP (see there) with the C engine: one process creates the file, then two processes each add a folder and import, so the
/// second one repeats the first one's IDs.
fn dup_base() {
    let p = Path::new(DUP);
    if p.exists() {
        return;
    }
    let tmp = PathBuf::from(format!("{DUP}.tmp"));
    let _ = std::fs::remove_file(&tmp);
    for script in ["create,Dup", "reopen;fcreate,ipm,A;import,last,4", "reopen;fcreate,ipm,B;import,last,4"] {
        let log = run("c", &tmp, script);
        assert!(!log.contains("Err") && !log.contains("EXIT"), "building {DUP}: {log}");
    }
    std::fs::rename(&tmp, p).unwrap();
    let mut perm = std::fs::metadata(p).unwrap().permissions();
    perm.set_readonly(true);
    std::fs::set_permissions(p, perm).unwrap();
}

fn main() {
    let filter = std::env::args().nth(1).unwrap_or_default();
    std::fs::create_dir_all(WORK).unwrap();
    dup_base();
    let mut fails = 0;
    // the big_ scenarios run only when the filter asks for them
    let wanted = |s: &Sc| s.name.contains(filter.as_str()) && (!s.name.starts_with("big_") || filter.starts_with("big"));
    for sc in scenarios().into_iter().filter(wanted) {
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
