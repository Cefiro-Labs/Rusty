//! The VM daemon: keeps the gateway VM running in the background, apart from
//! the app, so closing Rusty does not cut the tunnels.
//!
//! Rusty starts it on demand (`rusty --vmd`, see `crate::spawn`) and talks to
//! it through `control.sock` in the daemon directory (mode 0700; peers must be
//! the same user). Each connection carries the agent's protocol unchanged,
//! except these requests, answered by the daemon itself:
//!
//! - `{"op":"vmd_status"}`: version, image, CPUs, memory, uptime.
//! - `{"op":"vmd_stop"}`: powers the VM off and exits.
//!
//! With no gateway up and no connection for [`DaemonConfig::idle_exit`], it
//! powers off and exits on its own. Only one daemon runs per user (a lock).

use crate::bridge::{self, Dial};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
#[cfg(target_os = "macos")]
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct DaemonConfig {
    /// Directory for sockets, logs and downloaded images.
    pub base: PathBuf,
    pub image: crate::image::ImageSpec,
    pub cpus: usize,
    pub memory_mib: u64,
    pub idle_exit: Duration,
}

/// `~/Library/Application Support/Rusty/vm`.
pub fn default_base() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    home.join("Library/Application Support/Rusty/vm")
}

pub fn control_path(base: &Path) -> PathBuf {
    base.join("control.sock")
}

fn now_secs() -> u64 {
    std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs())
}

/// Last time a client connected, in seconds since the epoch.
static LAST_USE: AtomicU64 = AtomicU64::new(0);
static STOP: AtomicBool = AtomicBool::new(false);

/// Serves the control socket: daemon requests here, everything else is piped
/// to the agent.
pub fn serve(
    listener: std::os::unix::net::UnixListener,
    dial: Dial,
    status: Arc<dyn Fn() -> serde_json::Value + Send + Sync>,
) {
    use std::io::Write;
    for client in listener.incoming().flatten() {
        if !same_user(&client) {
            continue;
        }
        let (dial, status) = (dial.clone(), status.clone());
        std::thread::spawn(move || {
            let mut client = client;
            let Ok(line) = bridge::read_line_unbuffered(&mut client) else {
                return;
            };
            let op = serde_json::from_str::<serde_json::Value>(&line)
                .ok()
                .and_then(|v| v["op"].as_str().map(String::from));
            // Status polling must not keep an idle VM alive.
            if !matches!(op.as_deref(), Some("vmd_status" | "gw_list" | "gw_log" | "ping")) {
                LAST_USE.store(now_secs(), Ordering::Relaxed);
            }
            match op.as_deref() {
                Some("vmd_status") => {
                    let mut v = status();
                    v["ok"] = true.into();
                    let _ = writeln!(client, "{v}");
                }
                Some("vmd_stop") => {
                    let _ = writeln!(client, r#"{{"ok":true}}"#);
                    STOP.store(true, Ordering::Relaxed);
                }
                _ => match dial() {
                    Ok(mut agent) => {
                        if writeln!(agent, "{line}").is_ok() {
                            bridge::pipe(agent, client);
                        }
                    }
                    Err(e) => {
                        let _ = writeln!(
                            client,
                            "{}",
                            serde_json::json!({"ok": false, "error": format!("la VM no responde: {e}")})
                        );
                    }
                },
            }
        });
    }
}

/// Whether the peer of a Unix socket runs as this user.
#[cfg(target_os = "macos")]
pub fn same_user(s: &std::os::unix::net::UnixStream) -> bool {
    let (mut uid, mut gid) = (0, 0);
    let fd = std::os::fd::AsRawFd::as_raw_fd(s);
    unsafe { libc::getpeereid(fd, &mut uid, &mut gid) == 0 && uid == libc::getuid() }
}

#[cfg(not(target_os = "macos"))]
pub fn same_user(s: &std::os::unix::net::UnixStream) -> bool {
    let mut cred = libc::ucred {
        pid: 0,
        uid: u32::MAX,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let fd = std::os::fd::AsRawFd::as_raw_fd(s);
    let r = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    r == 0 && cred.uid == unsafe { libc::getuid() }
}

/// Takes the per-user daemon lock; `None` if another daemon holds it.
fn lock(base: &Path) -> Result<Option<std::fs::File>, String> {
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(base.join("vmd.lock"))
        .map_err(|e| format!("vmd.lock: {e}"))?;
    let r = unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&f), libc::LOCK_EX | libc::LOCK_NB) };
    Ok((r == 0).then_some(f))
}

fn log(msg: &str) {
    let t = now_secs();
    eprintln!("[{:02}:{:02}:{:02}] {msg}", (t / 3600) % 24, (t / 60) % 60, t % 60);
}

/// Runs the daemon until it is stopped or idle. Never call it from the app's
/// own process: it blocks and owns the VM.
#[cfg(target_os = "macos")]
pub fn run(cfg: DaemonConfig) -> Result<(), String> {
    crate::sign::ensure_entitled("rusty-vmd")?;
    std::fs::create_dir_all(&cfg.base).map_err(|e| format!("{}: {e}", cfg.base.display()))?;
    std::fs::set_permissions(&cfg.base, std::os::unix::fs::PermissionsExt::from_mode(0o700)).ok();
    let Some(_lock) = lock(&cfg.base)? else {
        log("ya hay otra VM de gateways en marcha");
        return Ok(());
    };
    log(&format!(
        "arrancando la VM de gateways ({}, {} CPU, {} MiB)",
        cfg.image.tag, cfg.cpus, cfg.memory_mib
    ));
    let (kernel, rootfs) = crate::image::ensure_image(&cfg.base, &cfg.image, &|m| log(m))?;
    let gvproxy = crate::image::ensure_gvproxy(&cfg.base, &|m| log(m))?;
    let opts = crate::vm::Options {
        kernel,
        rootfs,
        dir: cfg.base.clone(),
        gvproxy,
        cpus: cfg.cpus,
        memory_mib: cfg.memory_mib,
        console: Some(cfg.base.join("console.log")),
    };
    let started = Instant::now();
    let mut machine = crate::vm::Vm::start(&opts)?;
    let dial = machine.dialer();
    let ping = serde_json::json!({ "op": "ping" });
    let agent_version = (0..300)
        .find_map(|_| {
            bridge::request(&dial, &ping).ok().or_else(|| {
                std::thread::sleep(Duration::from_millis(100));
                None
            })
        })
        .map(|r| r["version"].as_str().unwrap_or("?").to_string());
    let Some(agent_version) = agent_version else {
        machine.stop();
        return Err("el agente de la VM no responde (mira console.log)".into());
    };
    log(&format!(
        "VM lista en {:.1} s (agente {agent_version})",
        started.elapsed().as_secs_f32()
    ));
    let set_time = |dial: &Dial| {
        let ms = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis() as u64);
        let _ = bridge::request(dial, &serde_json::json!({ "op": "set_time", "unix_ms": ms }));
    };
    set_time(&dial);

    let control = control_path(&cfg.base);
    let _ = std::fs::remove_file(&control);
    let listener =
        std::os::unix::net::UnixListener::bind(&control).map_err(|e| format!("{}: {e}", control.display()))?;
    let boot = now_secs();
    let info = {
        let cfg = cfg.clone();
        let agent_version = agent_version.clone();
        Arc::new(move || {
            serde_json::json!({
                "pid": std::process::id(),
                "image": cfg.image.tag,
                "agent": agent_version,
                "cpus": cfg.cpus,
                "memory_mib": cfg.memory_mib,
                "uptime_s": now_secs().saturating_sub(boot),
                "base": cfg.base.display().to_string(),
            })
        })
    };
    {
        let dial = dial.clone();
        std::thread::spawn(move || serve(listener, dial, info));
    }
    LAST_USE.store(now_secs(), Ordering::Relaxed);

    extern "C" fn on_signal(_: libc::c_int) {
        STOP.store(true, Ordering::Relaxed);
    }
    unsafe {
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
    }

    let mut last_tick = Instant::now();
    while !STOP.load(Ordering::Relaxed) && machine.is_running() {
        std::thread::sleep(Duration::from_secs(2));
        // After the Mac sleeps the guest clock is behind: TLS and TOTP need it right.
        if last_tick.elapsed() > Duration::from_secs(60) {
            set_time(&dial);
            last_tick = Instant::now();
            let gateways = bridge::request(&dial, &serde_json::json!({ "op": "gw_list" }))
                .map(|r| r["gateways"].as_array().map_or(0, Vec::len))
                .unwrap_or(0);
            let idle = now_secs().saturating_sub(LAST_USE.load(Ordering::Relaxed));
            if gateways == 0 && idle > cfg.idle_exit.as_secs() {
                log(&format!("sin gateways ni conexiones durante {idle} s: apagando"));
                break;
            }
        }
    }
    if machine.is_running() {
        log("apagando la VM");
        let _ = bridge::request(&dial, &serde_json::json!({ "op": "poweroff" }));
        for _ in 0..30 {
            if !machine.is_running() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    } else {
        log("la VM se ha detenido");
    }
    machine.stop();
    for f in ["control.sock", "gvproxy.sock", "net.sock"] {
        let _ = std::fs::remove_file(cfg.base.join(f));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};

    #[test]
    fn daemon_requests_and_lock() {
        let dir = std::env::temp_dir().join(format!("rusty-vmd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = lock(&dir).unwrap();
        assert!(a.is_some());
        assert!(lock(&dir).unwrap().is_none(), "second daemon must not start");
        drop(a);
        assert!(lock(&dir).unwrap().is_some());

        let path = control_path(&dir);
        let _ = std::fs::remove_file(&path);
        let l = UnixListener::bind(&path).unwrap();
        let dial: Dial = Arc::new(|| {
            let (ours, theirs) = UnixStream::pair()?;
            std::thread::spawn(move || {
                let mut s = theirs;
                let line = bridge::read_line_unbuffered(&mut s).unwrap();
                writeln!(s, r#"{{"ok":true,"echo":{line}}}"#).unwrap();
            });
            Ok(ours)
        });
        std::thread::spawn(move || serve(l, dial, Arc::new(|| serde_json::json!({"cpus": 2}))));
        let ask = |line: &str| {
            let mut s = UnixStream::connect(&path).unwrap();
            writeln!(s, "{line}").unwrap();
            let mut r = String::new();
            BufReader::new(s).read_line(&mut r).unwrap();
            serde_json::from_str::<serde_json::Value>(&r).unwrap()
        };
        assert_eq!(ask(r#"{"op":"vmd_status"}"#)["cpus"], 2);
        assert_eq!(ask(r#"{"op":"gw_list"}"#)["echo"]["op"], "gw_list");
        assert_eq!(LAST_USE.load(Ordering::Relaxed), 0, "polling must not count as use");
        assert_eq!(ask(r#"{"op":"connect","gw":"a"}"#)["echo"]["op"], "connect");
        assert!(LAST_USE.load(Ordering::Relaxed) > 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
