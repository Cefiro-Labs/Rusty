//! The files the VM needs on the Mac: kernel, root filesystem and gvproxy.
//!
//! The image comes from a GitHub release of the Rusty repository (built by
//! `.github/workflows/vm-image.yml`). Its SHA-256 sums are compiled into the
//! program ([`ImageSpec`]), so a download is only used if it is exactly the
//! image this version of Rusty was built for. While the repository is
//! private the download needs a token: `GITHUB_TOKEN` or the one of the
//! `gh` command line tool.

use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A VM image release and the hashes of its files.
#[derive(Debug, Clone)]
pub struct ImageSpec {
    /// `owner/name` of the GitHub repository with the release.
    pub repo: &'static str,
    /// Release tag, e.g. `vm-v0.2.0`.
    pub tag: &'static str,
    pub kernel_sha256: &'static str,
    pub rootfs_sha256: &'static str,
}

/// gvproxy release used when none is installed (podman ships one).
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

/// A GitHub token, if one is available.
fn github_token() -> Option<String> {
    if let Some(t) = std::env::var("GITHUB_TOKEN").ok().filter(|t| !t.is_empty()) {
        return Some(t);
    }
    for gh in [
        "/opt/homebrew/bin/gh",
        "/usr/local/bin/gh",
        "/opt/local/bin/gh",
        "/usr/bin/gh",
    ] {
        if Path::new(gh).is_file()
            && let Ok(out) = Command::new(gh).args(["auth", "token"]).output()
            && out.status.success()
        {
            let t = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !t.is_empty() {
                return Some(t);
            }
        }
    }
    None
}

/// `curl` with the token in a header read from stdin, so it never shows up
/// in the process list.
fn curl(args: &[&str], url: &str, token: Option<&str>) -> Result<Vec<u8>, String> {
    let curl_bin = if Path::new("/usr/bin/curl").is_file() {
        "/usr/bin/curl"
    } else {
        "curl"
    };
    let mut cmd = Command::new(curl_bin);
    cmd.args([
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
    ]);
    if token.is_some() {
        cmd.args(["-H", "@-"]);
    }
    cmd.args(args);
    cmd.arg("--").arg(url);
    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("curl: {e}"))?;
    {
        use std::io::Write;
        let mut stdin = child.stdin.take().expect("piped");
        if let Some(t) = token {
            let _ = writeln!(stdin, "Authorization: Bearer {t}");
        }
    }
    let out = child.wait_with_output().map_err(|e| format!("curl: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Downloads `name` from the release into `dest`, checking `expected_sha` on
/// the temporary file BEFORE renaming into place.
fn download_asset(
    spec: &ImageSpec,
    name: &str,
    dest: &Path,
    expected_sha: &str,
    token: Option<&str>,
) -> Result<(), String> {
    let api = format!("https://api.github.com/repos/{}/releases/tags/{}", spec.repo, spec.tag);
    let release = curl(&["-H", "Accept: application/vnd.github+json"], &api, token).map_err(|e| {
        if token.is_none() {
            format!("no se puede leer la versión {} de la imagen ({e}); si el repositorio es privado, inicia sesión con `gh auth login` o define GITHUB_TOKEN", spec.tag)
        } else {
            format!("no se puede leer la versión {} de la imagen: {e}", spec.tag)
        }
    })?;
    let release: serde_json::Value = serde_json::from_slice(&release).map_err(|e| e.to_string())?;
    let url = release["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| a["name"] == name)
        .and_then(|a| a["url"].as_str())
        .ok_or_else(|| format!("la versión {} no tiene {name}", spec.tag))?
        .to_string();
    if !url.starts_with("https://api.github.com/") && !url.starts_with("https://github.com/") {
        return Err(format!("URL inesperada para {name}: {url}"));
    }
    let part = dest.with_extension(format!("part.{}", std::process::id()));
    let part_s = part.to_string_lossy().to_string();
    let dl = curl(&["-H", "Accept: application/octet-stream", "-o", &part_s], &url, token)
        .map_err(|e| format!("descargando {name}: {e}"));
    if let Err(e) = dl {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    let got = sha256_file(&part).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        e.to_string()
    })?;
    if !got.eq_ignore_ascii_case(expected_sha) {
        let _ = std::fs::remove_file(&part);
        return Err(format!(
            "{name} descargado no coincide con el esperado (sha256 {got}); no se usará"
        ));
    }
    std::fs::rename(&part, dest).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        e.to_string()
    })
}

/// Kernel and root filesystem for `spec`, downloading them into `base` if
/// needed. `RUSTY_VM_IMAGE_DIR` points at a locally built image instead
/// (development: it is not checked against the hashes).
pub fn ensure_image(base: &Path, spec: &ImageSpec, log: &dyn Fn(&str)) -> Result<(PathBuf, PathBuf), String> {
    if let Some(dir) = std::env::var_os("RUSTY_VM_IMAGE_DIR") {
        let dir = PathBuf::from(dir);
        log(&format!("usando la imagen local de {} (sin verificar SHA-256)", dir.display()));
        return Ok((dir.join("Image"), dir.join("rootfs.erofs")));
    }
    let dir = base.join("images").join(spec.tag);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let kernel = dir.join("Image");
    let rootfs = dir.join("rootfs.erofs");
    let wanted = [
        (&kernel, "Image", spec.kernel_sha256),
        (&rootfs, "rootfs.erofs", spec.rootfs_sha256),
    ];
    if wanted.iter().all(|(p, _, sha)| matches(p, sha)) {
        return Ok((kernel, rootfs));
    }
    let token = github_token();
    for (path, name, sha) in wanted {
        if matches(path, sha) {
            continue;
        }
        log(&format!("descargando {name} ({})…", spec.tag));
        download_asset(spec, name, path, sha, token.as_deref())?;
    }
    // Older images are no longer needed.
    if let Ok(entries) = std::fs::read_dir(base.join("images")) {
        for e in entries.flatten() {
            if e.file_name() != spec.tag {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    Ok((kernel, rootfs))
}

/// gvproxy: `RUSTY_GVPROXY`, our SHA-256-verified copy in `base`, a known
/// system installation (podman), or the pinned release downloaded into `base`.
pub fn ensure_gvproxy(base: &Path, log: &dyn Fn(&str)) -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("RUSTY_GVPROXY") {
        return Ok(PathBuf::from(p));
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
        return Err("falta gvproxy: instala podman (`brew install podman`) o define RUSTY_GVPROXY".into());
    }
    log(&format!("descargando gvproxy {GVPROXY_VERSION}…"));
    let url =
        format!("https://github.com/containers/gvisor-tap-vsock/releases/download/{GVPROXY_VERSION}/gvproxy-darwin");
    let part = base.join(format!("gvproxy.part.{}", std::process::id()));
    let part_s = part.to_string_lossy().to_string();
    if let Err(e) = curl(&["-o", &part_s], &url, None) {
        let _ = std::fs::remove_file(&part);
        return Err(format!("descargando gvproxy: {e}"));
    }
    if !matches(&part, GVPROXY_SHA256) {
        let _ = std::fs::remove_file(&part);
        return Err("el gvproxy descargado no coincide con el esperado; no se usará".into());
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
    fn hashes_and_local_matches() {
        let dir = std::env::temp_dir().join(format!("rusty-img-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("images/vm-test")).unwrap();
        let k = dir.join("images/vm-test/Image");
        let r = dir.join("images/vm-test/rootfs.erofs");
        std::fs::write(&k, b"kernel").unwrap();
        std::fs::write(&r, b"rootfs").unwrap();
        let sha = |b: &[u8]| Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(sha256_file(&k).unwrap(), sha(b"kernel"));
        let ks = Box::leak(sha(b"kernel").into_boxed_str());
        let rs = Box::leak(sha(b"rootfs").into_boxed_str());
        // An old image next to the right one is removed only after a download;
        // when everything is in place nothing is fetched.
        std::fs::create_dir_all(dir.join("images/vm-old")).unwrap();
        let spec = ImageSpec {
            repo: "x/y",
            tag: "vm-test",
            kernel_sha256: ks,
            rootfs_sha256: rs,
        };
        let (kk, rr) = ensure_image(&dir, &spec, &|_| {}).unwrap();
        assert_eq!((kk, rr), (k, r));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
