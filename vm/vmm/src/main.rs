//! `cefiro-terminal-vmm`: runs the gateway micro-VM on macOS (Apple silicon) with
//! Virtualization.framework and exposes its agent to the host.
//!
//! ```text
//! cefiro-terminal-vmm run [--image-dir out] [--socks GW=127.0.0.1:PORT]… [--up GW=wireguard:FILE|openvpn:FILE|none]…
//! cefiro-terminal-vmm ctl '{"op":"gw_list"}'
//! ```
//!
//! `run` boots the VM (kernel `Image` and `rootfs.erofs` from the image
//! directory, network through gvproxy), creates the gateways given with
//! `--up`, opens a SOCKS5 server per `--socks` and keeps running until
//! Ctrl-C. `ctl` sends one request to the running agent through the control
//! socket. Phase 0 prototype: Cefiro Terminal will drive this itself later.

// Off macOS only `ctl` and the tests are built.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use cefiro_terminal_vmm::bridge;
#[cfg(target_os = "macos")]
use cefiro_terminal_vmm::{sign, vm};

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "uso:
  cefiro-terminal-vmm run [--image-dir DIR] [--gvproxy RUTA] [--cpus N] [--memory MiB] [--console ARCHIVO]
                [--socks GW=127.0.0.1:PUERTO]… [--up GW=wireguard:ARCHIVO|openvpn:ARCHIVO|none]…
  cefiro-terminal-vmm ctl [--dir DIR] 'JSON'";

/// Where the sockets and logs of the running VM live. Unix socket paths are
/// limited to 104 bytes on macOS, so this stays short.
fn default_dir() -> PathBuf {
    PathBuf::from(format!("/tmp/cefiro-terminal-vm-{}", unsafe { libc::getuid() }))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("run") => run(&args[1..]),
        Some("ctl") => ctl(&args[1..]),
        _ => Err(USAGE.to_string()),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("cefiro-terminal-vmm: {e}");
            ExitCode::FAILURE
        }
    }
}

fn ctl(args: &[String]) -> Result<(), String> {
    let (dir, line) = match args {
        [flag, dir, line] if flag == "--dir" => (PathBuf::from(dir), line),
        [line] => (default_dir(), line),
        _ => return Err(USAGE.into()),
    };
    let path = dir.join("control.sock");
    let reply = bridge::ctl(&path.to_string_lossy(), line).map_err(|e| e.to_string())?;
    print!("{reply}");
    Ok(())
}

/// A gateway to create at startup.
#[derive(Debug)]
struct Up {
    id: String,
    vpn: serde_json::Value,
}

fn parse_up(spec: &str) -> Result<Up, String> {
    let (id, what) = spec.split_once('=').ok_or_else(|| format!("--up {spec}: falta GW="))?;
    let read = |p: &str| std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"));
    let vpn = match what.split_once(':') {
        Some(("wireguard", file)) => serde_json::json!({ "type": "wireguard", "config": read(file)? }),
        Some(("openvpn", file)) => serde_json::json!({ "type": "openvpn", "config": read(file)? }),
        None if what == "none" => serde_json::json!({ "type": "none" }),
        _ => {
            return Err(format!(
                "--up {spec}: tipo desconocido (wireguard:ARCHIVO, openvpn:ARCHIVO o none)"
            ));
        }
    };
    Ok(Up {
        id: id.to_string(),
        vpn,
    })
}

#[cfg(not(target_os = "macos"))]
fn run(_args: &[String]) -> Result<(), String> {
    Err("`run` solo funciona en macOS con Apple silicon; en Linux usa vm/image/run-qemu.sh".into())
}

#[cfg(target_os = "macos")]
fn run(args: &[String]) -> Result<(), String> {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    let mut image_dir = PathBuf::from("out");
    let mut gvproxy = None;
    let mut cpus = 2;
    let mut memory = 512;
    let mut console = None;
    let mut socks = Vec::new();
    let mut ups = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().cloned().ok_or_else(|| format!("falta el valor de {a}"));
        match a.as_str() {
            "--image-dir" => image_dir = PathBuf::from(val()?),
            "--gvproxy" => gvproxy = Some(PathBuf::from(val()?)),
            "--cpus" => cpus = val()?.parse().map_err(|_| "--cpus no válido")?,
            "--memory" => memory = val()?.parse().map_err(|_| "--memory no válido")?,
            "--console" => console = Some(PathBuf::from(val()?)),
            "--socks" => {
                let v = val()?;
                let (gw, addr) = v
                    .split_once('=')
                    .ok_or_else(|| format!("--socks {v}: usa GW=127.0.0.1:PUERTO"))?;
                socks.push((gw.to_string(), addr.to_string()));
            }
            "--up" => ups.push(parse_up(&val()?)?),
            _ => return Err(format!("argumento desconocido: {a}\n{USAGE}")),
        }
    }
    sign::ensure_entitled("cefiro-terminal-vmm")?;

    let image_dir = std::fs::canonicalize(&image_dir).map_err(|e| format!("{}: {e}", image_dir.display()))?;
    let gvproxy = gvproxy
        .or_else(|| find_gvproxy(&image_dir))
        .ok_or("no encuentro gvproxy: ejecuta vm/image/fetch-gvproxy.sh, instala podman o usa --gvproxy RUTA")?;
    let dir = default_dir();
    cefiro_terminal_vmm::daemon::ensure_private_dir(&dir)?;
    let opts = vm::Options {
        kernel: image_dir.join("Image"),
        rootfs: image_dir.join("rootfs.erofs"),
        dir: dir.clone(),
        gvproxy,
        cpus,
        memory_mib: memory,
        console,
    };
    let started = std::time::Instant::now();
    let mut machine = vm::Vm::start(&opts)?;
    let dial = machine.dialer();

    // Wait for the agent.
    let ping = serde_json::json!({ "op": "ping" });
    let mut ready = false;
    for _ in 0..300 {
        if bridge::request(&dial, &ping).is_ok() {
            ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if !ready {
        machine.stop();
        return Err("el agente de la VM no responde".into());
    }
    eprintln!(
        "cefiro-terminal-vmm: VM lista en {:.1} s",
        started.elapsed().as_secs_f32()
    );
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let _ = bridge::request(
        &dial,
        &serde_json::json!({ "op": "set_time", "unix_ms": now_ms as u64 }),
    );

    for up in &ups {
        let req = serde_json::json!({ "op": "gw_up", "id": up.id, "vpn": up.vpn });
        match bridge::request(&dial, &req) {
            Ok(_) => eprintln!("cefiro-terminal-vmm: gateway {} activo", up.id),
            Err(e) => eprintln!("cefiro-terminal-vmm: gateway {}: {e}", up.id),
        }
    }

    let control = dir.join("control.sock");
    let _ = std::fs::remove_file(&control);
    let listener =
        std::os::unix::net::UnixListener::bind(&control).map_err(|e| format!("{}: {e}", control.display()))?;
    std::fs::set_permissions(&control, std::os::unix::fs::PermissionsExt::from_mode(0o600))
        .map_err(|e| format!("{}: {e}", control.display()))?;
    let d = dial.clone();
    std::thread::spawn(move || bridge::serve_control(listener, d));
    eprintln!("cefiro-terminal-vmm: control en {}", control.display());
    for (gw, addr) in socks {
        let l = std::net::TcpListener::bind(&addr).map_err(|e| format!("SOCKS {addr}: {e}"))?;
        eprintln!("cefiro-terminal-vmm: SOCKS5 del gateway {gw} en {addr}");
        let d = dial.clone();
        std::thread::spawn(move || bridge::serve_socks(l, gw, d));
    }

    static STOP: AtomicBool = AtomicBool::new(false);
    extern "C" fn on_signal(_: libc::c_int) {
        STOP.store(true, Ordering::Relaxed);
    }
    unsafe {
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
    }
    let dial = Arc::clone(&dial);
    while !STOP.load(Ordering::Relaxed) && machine.is_running() {
        std::thread::sleep(Duration::from_millis(300));
    }
    let _ = std::fs::remove_file(dir.join("control.sock"));
    if machine.is_running() {
        eprintln!("cefiro-terminal-vmm: apagando la VM");
        let _ = bridge::request_timeout(&dial, &serde_json::json!({ "op": "poweroff" }), Duration::from_secs(2));
        for _ in 0..30 {
            if !machine.is_running() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    } else {
        eprintln!("cefiro-terminal-vmm: la VM se ha detenido");
    }
    machine.stop();
    for f in ["control.sock", "gvproxy.sock", "net.sock"] {
        let _ = std::fs::remove_file(dir.join(f));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn find_gvproxy(image_dir: &std::path::Path) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("CEFIRO_TERMINAL_GVPROXY") {
        return Some(PathBuf::from(p));
    }
    let candidates = [
        image_dir.join("gvproxy"),
        PathBuf::from("/opt/homebrew/opt/podman/libexec/podman/gvproxy"),
        PathBuf::from("/usr/local/opt/podman/libexec/podman/gvproxy"),
        PathBuf::from("/opt/podman/bin/gvproxy"),
        PathBuf::from("/Applications/Podman Desktop.app/Contents/Resources/gvproxy"),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn up_specs() {
        assert_eq!(parse_up("t=none").unwrap().vpn["type"], "none");
        assert!(parse_up("t=wireguard:/no/existe").unwrap_err().contains("/no/existe"));
        assert!(parse_up("t=ipsec:x").is_err());
        assert!(parse_up("sin-igual").is_err());
    }
}
