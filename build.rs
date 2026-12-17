//! Downloads (with SHA-256 verification) and statically links the prebuilt
//! universal macOS `libghostty-vt` XCFramework, unless `LIBGHOSTTY_VT_DIR`
//! points at a local copy.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const VERSION: &str = "1.0.2";
const URL: &str = "https://release.files.ghostty.org/libghostty-vt/1.0.2/ghostty-vt-1.0.2.xcframework.zip";
const SHA256: &str = "15477209ce86ad1c944f217e925c84acf796ecc51aba7a935aaa1a7769890bd6";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=LIBGHOSTTY_VT_DIR");

    let lib_dir = find_or_fetch_lib();
    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    println!("cargo:rustc-link-lib=static=ghostty-vt");
}

fn find_or_fetch_lib() -> PathBuf {
    if let Ok(dir) = env::var("LIBGHOSTTY_VT_DIR") {
        let base = PathBuf::from(&dir);
        for candidate in [
            base.clone(),
            base.join("macos-arm64_x86_64"),
            base.join("ghostty-vt.xcframework/macos-arm64_x86_64"),
        ] {
            if candidate.join("libghostty-vt.a").is_file() {
                return candidate;
            }
        }
        panic!("LIBGHOSTTY_VT_DIR={dir} does not contain libghostty-vt.a");
    }

    let cache_root = cache_dir().join(format!("libghostty-vt-{VERSION}"));
    let final_dir = cache_root.join("ghostty-vt.xcframework/macos-arm64_x86_64");
    if final_dir.join("libghostty-vt.a").is_file() {
        return final_dir;
    }

    fs::create_dir_all(&cache_root).expect("create libghostty-vt cache directory");
    let pid = std::process::id();
    let zip_path = cache_root.join(format!("download-{pid}.zip"));
    let unpack_dir = cache_root.join(format!("unpack-{pid}"));

    let status = Command::new("/usr/bin/curl")
        .args(["-fsSL", "--retry", "3", "-o"])
        .arg(&zip_path)
        .arg(URL)
        .status()
        .expect("run /usr/bin/curl to download libghostty-vt");
    assert!(status.success(), "failed to download {URL}");

    verify_sha256(&zip_path, SHA256);

    let _ = fs::remove_dir_all(&unpack_dir);
    fs::create_dir_all(&unpack_dir).expect("create unpack dir");
    let status = Command::new("/usr/bin/unzip")
        .args(["-q", "-o"])
        .arg(&zip_path)
        .arg("-d")
        .arg(&unpack_dir)
        .status()
        .expect("run /usr/bin/unzip on libghostty-vt archive");
    let _ = fs::remove_file(&zip_path);
    assert!(status.success(), "failed to unzip libghostty-vt archive");

    let extracted = unpack_dir.join("ghostty-vt.xcframework");
    let target = cache_root.join("ghostty-vt.xcframework");
    if !target.join("macos-arm64_x86_64/libghostty-vt.a").is_file() {
        let _ = fs::remove_dir_all(&target);
        if fs::rename(&extracted, &target).is_err() && !target.join("macos-arm64_x86_64/libghostty-vt.a").is_file() {
            panic!(
                "failed to move extracted ghostty-vt.xcframework into {}",
                target.display()
            );
        }
    }
    let _ = fs::remove_dir_all(&unpack_dir);

    assert!(
        final_dir.join("libghostty-vt.a").is_file(),
        "libghostty-vt.a missing after extraction in {}",
        final_dir.display()
    );
    final_dir
}

fn cache_dir() -> PathBuf {
    if let Some(home) = env::var_os("HOME").filter(|h| !h.is_empty()) {
        let dir = PathBuf::from(home).join("Library/Caches/Cefiro Terminal");
        if fs::create_dir_all(&dir).is_ok() {
            return dir;
        }
    }
    PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"))
}

fn verify_sha256(path: &Path, expected: &str) {
    let out = Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .arg(path)
        .output()
        .expect("run /usr/bin/shasum");
    assert!(out.status.success(), "shasum failed");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let actual = stdout.split_whitespace().next().unwrap_or("");
    if actual != expected {
        let _ = fs::remove_file(path);
        panic!("SHA-256 mismatch for libghostty-vt: expected {expected}, got {actual}");
    }
}
