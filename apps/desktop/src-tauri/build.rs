use std::env;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const BUILD_REVISION: u32 = 39;

fn format_utc_timestamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let hh = sod / 3600;
    let mm = (sod % 3600) / 60;

    // Civil-from-days (Howard Hinnant algorithm)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02} {hh:02}:{mm:02} UTC")
}

fn main() {
    // Emit build revision & UTC build timestamp for Help -> About OpenOutlook.
    let rev = env::var("OO_BUILD_REVISION").unwrap_or_else(|_| BUILD_REVISION.to_string());
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    println!("cargo:rustc-env=OO_BUILD_REVISION={rev}");
    println!(
        "cargo:rustc-env=OO_BUILD_TIMESTAMP={}",
        format_utc_timestamp(now_secs)
    );
    println!("cargo:rerun-if-env-changed=OO_BUILD_REVISION");

    // Optionally embed local gitignored `openoutlook-oauth.json` from the workspace root
    // so Microsoft & Google OAuth credentials work out-of-the-box without being committed.
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let oauth_path = manifest_dir
        .join("..")
        .join("..")
        .join("..")
        .join("openoutlook-oauth.json");
    println!("cargo:rerun-if-changed={}", oauth_path.display());

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR set by Cargo"));
    let embedded_dst = out_dir.join("embedded_oauth.json");
    let contents = match fs::read_to_string(&oauth_path) {
        Ok(text) if !text.trim().is_empty() => text,
        _ => "{}".to_string(),
    };
    fs::write(&embedded_dst, contents).expect("write embedded_oauth.json to OUT_DIR");

    tauri_build::build()
}
