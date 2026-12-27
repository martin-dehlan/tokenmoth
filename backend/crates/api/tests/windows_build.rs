//! The API builds on Windows without NASM installed (#382): `aws-lc-sys` then
//! needs its `prebuilt-nasm` feature. Asks cargo for the Windows feature set, so
//! the test also catches a lost feature when it runs on Linux or a Mac.
use std::process::Command;

fn aws_lc_sys_features(target: &str) -> String {
    let out = Command::new(env!("CARGO"))
        .args(["tree", "--locked", "-p", "tokenmoth-api", "-e", "normal"])
        .args(["--prefix", "none", "-f", "{p} [{f}]", "--target", target])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("cargo tree starts");
    assert!(
        out.status.success(),
        "cargo tree failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .expect("cargo tree prints UTF-8")
        .lines()
        .find(|l| l.starts_with("aws-lc-sys "))
        .expect("aws-lc-sys is in the tree; if it is gone, delete this test")
        .to_owned()
}

/// Whole names only: `disable-prebuilt-nasm` is the opposite feature.
fn has_prebuilt_nasm(line: &str) -> bool {
    line.split(['[', ',', ']'])
        .any(|f| f.trim() == "prebuilt-nasm")
}

#[test]
fn windows_build_needs_no_nasm() {
    let line = aws_lc_sys_features("x86_64-pc-windows-msvc");
    assert!(has_prebuilt_nasm(&line), "{line}");
    assert!(!line.contains("disable-prebuilt-nasm"), "{line}");
}

#[test]
fn prebuilt_objects_stay_on_windows() {
    let line = aws_lc_sys_features("x86_64-unknown-linux-gnu");
    assert!(!has_prebuilt_nasm(&line), "{line}");
}
