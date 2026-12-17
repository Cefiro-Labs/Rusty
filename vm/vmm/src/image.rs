//! The files the VM needs on the Mac: kernel, root filesystem and gvproxy.
//!
//! Packaged `Cefiro Terminal.app` bundles ship the Linux kernel and root filesystem in
//! `Contents/Resources/vm/` (and `gvproxy` in `Contents/MacOS/gvproxy`), so
//! gateways work offline without downloading a VM image. For local development
//! (`cargo run`), set `CEFIRO_TERMINAL_VM_IMAGE_DIR` to a directory containing `Image`
//! and `rootfs.erofs`.

use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

/// gvproxy release used when none is bundled or installed (podman ships one).
pub const GVPROXY_VERSION: &str = "v0.8.9";
/// SHA-256 of that release's `gvproxy-darwin` (podman ships its own build,
/// with another hash; installed copies are trusted as they are).
pub const GVPROXY_SHA256: &str = "c6f7b4bc7f21bf810b5cf54e04d979b014c5d96472a03a9e97fe62a00940067c";

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn matches(path: &Path, sha: &str) -> bool {
    path.is_file() && sha256_file(path).is_ok_and(|h| h.eq_ignore_ascii_case(sha))
}

fn curl(args: &[&str], url: &str) -> Result<Vec<u8>, String> {
    let curl_bin = if Path::new("/usr/bin/curl").is_file() {
        "/usr/bin/curl"
    } else {
        "curl"
    };
    let out = Command::new(curl_bin)
        .args([
            // First, or curl ignores it: no ~/.curlrc (it could turn off TLS checks).
            "-q",
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--retry",
            "2",
            "--connect-timeout",
            "15",
            "--max-time",
            "300",
        ])
        .args(args)
        .arg("--")
        .arg(url)
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Directory inside a macOS `.app` bundle where `Image` and `rootfs.erofs`
/// are shipped (`Cefiro Terminal.app/Contents/Resources/vm`), if present.
fn bundled_vm_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let contents = exe.parent()?.parent()?;
    let vm_dir = contents.join("Resources").join("vm");
    vm_dir.is_dir().then_some(vm_dir)
}

/// Bundled `gvproxy` next to the main executable (`Contents/MacOS/gvproxy`),
/// if present.
fn bundled_gvproxy() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let candidate = exe.parent()?.join("gvproxy");
    candidate.is_file().then_some(candidate)
}

fn image_pair_in(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let kernel = dir.join("Image");
    let rootfs = dir.join("rootfs.erofs");
    (kernel.is_file() && rootfs.is_file()).then_some((kernel, rootfs))
}

/// Kernel and root filesystem bundled inside `Cefiro Terminal.app/Contents/Resources/vm/`,
/// or pointed to by `CEFIRO_TERMINAL_VM_IMAGE_DIR` during development.
pub fn ensure_image(log: &dyn Fn(&str)) -> Result<(PathBuf, PathBuf), String> {
    if let Some(dir) = std::env::var_os("CEFIRO_TERMINAL_VM_IMAGE_DIR") {
        let dir = PathBuf::from(dir);
        let pair = image_pair_in(&dir).ok_or_else(|| {
            msg!(
                "CEFIRO_TERMINAL_VM_IMAGE_DIR ({}) doesn't hold Image and rootfs.erofs",
                dir.display()
            )
        })?;
        log(&msg!("using the local image in {}", dir.display()));
        return Ok(pair);
    }
    if let Some(dir) = bundled_vm_dir()
        && let Some(pair) = image_pair_in(&dir)
    {
        log(&msg!("using the image bundled in the app ({})", dir.display()));
        return Ok(pair);
    }
    Err(msg!(
        "the gateway VM's image (Image and rootfs.erofs) isn't inside Cefiro Terminal.app; run the bundled app or set \
         CEFIRO_TERMINAL_VM_IMAGE_DIR"
    ))
}

/// gvproxy: `CEFIRO_TERMINAL_GVPROXY`, the copy bundled inside `Cefiro Terminal.app`, our
/// SHA-256-verified copy in `base`, a known system installation (podman), or
/// the pinned release downloaded into `base`.
pub fn ensure_gvproxy(base: &Path, log: &dyn Fn(&str)) -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("CEFIRO_TERMINAL_GVPROXY") {
        return Ok(PathBuf::from(p));
    }
    if let Some(bundled) = bundled_gvproxy() {
        return Ok(bundled);
    }
    let ours = base.join("gvproxy");
    if !GVPROXY_SHA256.is_empty() && matches(&ours, GVPROXY_SHA256) {
        return Ok(ours);
    }
    // Check known fixed system installation paths (never arbitrary writable $PATH entries).
    let candidates = [
        "/opt/podman/bin/gvproxy",
        "/opt/homebrew/opt/podman/libexec/podman/gvproxy",
        "/usr/local/opt/podman/libexec/podman/gvproxy",
        "/opt/homebrew/bin/gvproxy",
        "/Applications/Podman Desktop.app/Contents/Resources/gvproxy",
    ]
    .map(PathBuf::from);
    if let Some(found) = candidates.into_iter().find(|p| p.is_file()) {
        return Ok(found);
    }
    if GVPROXY_SHA256.is_empty() {
        return Err(msg!(
            "gvproxy is missing: install podman (`brew install podman`) or set CEFIRO_TERMINAL_GVPROXY"
        ));
    }
    log(&msg!("downloading gvproxy {version}…", version = GVPROXY_VERSION));
    let url =
        format!("https://github.com/containers/gvisor-tap-vsock/releases/download/{GVPROXY_VERSION}/gvproxy-darwin");
    let part = base.join(format!("gvproxy.part.{}", std::process::id()));
    let part_s = part.to_string_lossy().to_string();
    if let Err(e) = curl(&["-o", &part_s], &url) {
        let _ = std::fs::remove_file(&part);
        return Err(msg!("downloading gvproxy: {e}"));
    }
    if !matches(&part, GVPROXY_SHA256) {
        let _ = std::fs::remove_file(&part);
        return Err(msg!("the downloaded gvproxy isn't the expected one; it won't be used"));
    }
    std::fs::set_permissions(&part, std::os::unix::fs::PermissionsExt::from_mode(0o755)).map_err(|e| e.to_string())?;
    std::fs::rename(&part, &ours).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        e.to_string()
    })?;
    Ok(ours)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_and_image_pair_lookup() {
        let dir = std::env::temp_dir().join(format!("cefiro-terminal-img-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(image_pair_in(&dir).is_none());
        let k = dir.join("Image");
        let r = dir.join("rootfs.erofs");
        std::fs::write(&k, b"kernel").unwrap();
        assert!(image_pair_in(&dir).is_none());
        std::fs::write(&r, b"rootfs").unwrap();
        let sha = |b: &[u8]| Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(sha256_file(&k).unwrap(), sha(b"kernel"));
        assert_eq!(image_pair_in(&dir), Some((k, r)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
