use std::path::PathBuf;

const OPST_SOURCES: &[&str] = &[
    "src/op_platform.c",
    "src/op_util.c",
    "src/op_ndb.c",
    "src/op_inflate.c",
    "src/op_ltp.c",
    "src/op_rtf.c",
    "src/op_search.c",
    "src/op_wr.c",
    "src/op_edit.c",
    "src/op_edit2.c",
    "src/op_ops.c",
    "src/op_folders.c",
    "src/op_api_w.c",
    "src/op_npm.c",
    "src/op_xcopy.c",
    "src/op_import.c",
    "src/op_fix.c",
    "src/op_check.c",
    "src/op_test.c",
    "src/op_msg.c",
    "src/op_create.c",
];

fn main() {
    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"));
    let openpst_dir = manifest_dir
        .join("..")
        .join("..")
        .join("native")
        .join("openpst");

    println!(
        "cargo:rerun-if-changed={}",
        openpst_dir.join("include").join("openpst.h").display()
    );
    for header in [
        "src/op_internal.h",
        "src/op_wr.h",
        "src/op_create_tmpl.h",
        "src/op_foldtab.inc",
        "src/op_htmlent.inc",
        "src/op_mpbb.inc",
    ] {
        println!(
            "cargo:rerun-if-changed={}",
            openpst_dir.join(header).display()
        );
    }

    let mut build = cc::Build::new();
    build
        .include(openpst_dir.join("include"))
        .include(openpst_dir.join("src"))
        .warnings(true);

    for src in OPST_SOURCES {
        let full = openpst_dir.join(src);
        assert!(
            full.exists(),
            "vendored openpst source missing: {}",
            full.display()
        );
        println!("cargo:rerun-if-changed={}", full.display());
        build.file(full);
    }

    let compiler = build.get_compiler();
    if compiler.is_like_msvc() {
        build
            .flag_if_supported("/std:c11")
            .flag("/W4")
            .flag("/utf-8")
            .define("_CRT_SECURE_NO_WARNINGS", None);
    } else {
        build
            .std("c11")
            .flag("-Wall")
            .flag("-Wextra")
            .flag("-Wno-unused-parameter")
            .pic(true);
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
            && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu")
        {
            build.define("__USE_MINGW_ANSI_STDIO", Some("1"));
        }
    }

    // Statically linked: do NOT define OPST_SHARED so OPST_API expands to empty.
    build.compile("openpst");
}
