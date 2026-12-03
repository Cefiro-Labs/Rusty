//! Virtualization.framework refuses to run unless the process carries the
//! `com.apple.security.virtualization` entitlement. A `cargo build` binary
//! doesn't, so the first time the program copies itself to
//! `~/Library/Application Support/Rusty/bin/<name>`, signs the copy ad hoc
//! with the entitlement and re-executes it. Rusty.app (scripts/bundle.sh)
//! carries the entitlement itself and runs directly.

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const ENTITLEMENT: &str = "com.apple.security.virtualization";

const PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>com.apple.security.virtualization</key>
    <true/>
</dict>
</plist>
"#;

fn has_entitlement(exe: &Path) -> bool {
    Command::new("codesign")
        .args(["-d", "--entitlements", "-", "--xml"])
        .arg(exe)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains(ENTITLEMENT))
        .unwrap_or(false)
}

fn signed_copy_dir() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME").ok_or("HOME no está definido")?;
    Ok(PathBuf::from(home).join("Library/Application Support/Rusty/bin"))
}

/// Returns if this process may use Virtualization.framework; otherwise
/// replaces it with a signed copy (never returns in that case).
pub fn ensure_entitled(name: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if has_entitlement(&exe) {
        return Ok(());
    }
    if std::env::var_os("RUSTY_VM_RESIGNED").is_some() {
        return Err("la copia firmada sigue sin el permiso de virtualización".into());
    }
    let dir = signed_copy_dir()?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let copy = dir.join(name);
    let plist = dir.join("virtualization.entitlements");
    std::fs::write(&plist, PLIST).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!("{name}.new"));
    std::fs::copy(&exe, &tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let out = Command::new("codesign")
        .args(["--force", "--sign", "-", "--entitlements"])
        .arg(&plist)
        .arg(&tmp)
        .output()
        .map_err(|e| format!("codesign: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "codesign falló: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    std::fs::rename(&tmp, &copy).map_err(|e| e.to_string())?;
    eprintln!(
        "rusty-vmm: firmado con el permiso de virtualización en {}",
        copy.display()
    );
    let err = Command::new(&copy)
        .args(std::env::args_os().skip(1))
        .env("RUSTY_VM_RESIGNED", "1")
        .exec();
    Err(format!("no se puede ejecutar {}: {err}", copy.display()))
}
