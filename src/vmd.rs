//! Gateways that run inside the gateway micro-VM (WireGuard, OpenVPN).
//!
//! The VM is owned by a separate background process, `rusty --vmd` (the
//! daemon of `vm/vmm`), so closing Rusty does not cut the tunnels. This module
//! is the app's side:
//!
//! - [`connect`]: what `gateway::connect` calls for a VM gateway. Starts the
//!   daemon if needed, brings the gateway up with its configuration from the
//!   Keychain, waits for the tunnel and returns a stream opened inside it.
//! - [`states`]: tunnel states for the sidebar, polled in the background
//!   while the daemon runs (never starts it).
//! - [`run_daemon`]: entry point of `rusty --vmd`.
//!
//! Configurations and passwords never touch `profiles.toml`: they are in the
//! Keychain under `gateway:<id>` and `gateway:<id>:password`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rusty_vmm::image::ImageSpec;
use rusty_vmm::{daemon, vpn};
use serde_json::{Value, json};

use crate::gateway::{Gateway, GatewayKind};
use crate::proxy::Stream;
use crate::ssh::Tty;

/// The VM image this version of Rusty runs (a release of the repository,
/// built by `.github/workflows/vm-image.yml`).
pub const IMAGE: ImageSpec = ImageSpec {
    repo: "Termibg22/rusty",
    tag: "vm-v0.2.0",
    kernel_sha256: "f77f562fd3082c81320774028306c7f455bfb400a2a75507e58e10611841122c",
    rootfs_sha256: "931d4866237b32ab9503f2218a87aa9f12bacff245c162d9544ab829b5defe6f",
};

/// How long the first start may take (it may download the image).
const START_TIMEOUT: Duration = Duration::from_secs(300);
/// How long a tunnel gets to come up.
const TUNNEL_TIMEOUT: Duration = Duration::from_secs(60);

pub fn base() -> PathBuf {
    daemon::default_base()
}

fn control() -> PathBuf {
    daemon::control_path(&base())
}

/// Keychain accounts of a VM gateway.
pub fn config_account(id: &str) -> String {
    format!("gateway:{id}")
}

pub fn password_account(id: &str) -> String {
    format!("gateway:{id}:password")
}

/// Entry point of `rusty --vmd`: runs the daemon and exits.
pub fn run_daemon() -> ! {
    let s = crate::settings::get();
    let cfg = daemon::DaemonConfig {
        base: base(),
        image: IMAGE,
        cpus: s.vm_cpus.clamp(1, 8),
        memory_mib: s.vm_memory_mib.clamp(256, 4096),
        idle_exit: Duration::from_secs(600),
    };
    match daemon::run(cfg) {
        Ok(()) => std::process::exit(0),
        Err(e) => {
            eprintln!("rusty --vmd: {e}");
            std::process::exit(1)
        }
    }
}

/// One request on a fresh control connection; `{"ok":false}` is an error.
pub fn request(req: &Value) -> Result<Value, String> {
    let mut s = UnixStream::connect(control()).map_err(|e| format!("la VM de gateways no está en marcha ({e})"))?;
    s.set_read_timeout(Some(Duration::from_secs(90))).ok();
    writeln!(s, "{req}").map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&line).map_err(|_| "respuesta no válida de la VM".to_string())?;
    if v["ok"] == true {
        Ok(v)
    } else {
        Err(v["error"].as_str().unwrap_or("error desconocido").to_string())
    }
}

fn running() -> bool {
    request(&json!({ "op": "ping" })).is_ok()
}

fn log_path() -> PathBuf {
    base().join("vmd.log")
}

fn last_log_line() -> Option<String> {
    let text = std::fs::read_to_string(log_path()).ok()?;
    text.lines().rev().find(|l| !l.trim().is_empty()).map(str::to_string)
}

/// Starts the daemon unless it is already running, and waits for it.
pub fn ensure_running(progress: &dyn Fn(&str)) -> Result<(), String> {
    if running() {
        return Ok(());
    }
    progress("Arrancando la VM de gateways…");
    std::fs::create_dir_all(base()).map_err(|e| format!("{}: {e}", base().display()))?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path())
        .map_err(|e| format!("{}: {e}", log_path().display()))?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--vmd")
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    // Its own session: it must outlive Rusty and ignore its terminal.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut cmd, || {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(|e| format!("no se puede arrancar la VM: {e}"))?;
    let start = Instant::now();
    let mut shown = String::new();
    loop {
        if running() {
            std::thread::spawn(move || child.wait());
            return Ok(());
        }
        if let Ok(Some(status)) = child.try_wait() {
            // Another daemon won the race, or this one failed.
            if running() {
                return Ok(());
            }
            let why = last_log_line().unwrap_or_else(|| status.to_string());
            return Err(format!("la VM de gateways no arranca: {why}"));
        }
        if start.elapsed() > START_TIMEOUT {
            return Err(format!("la VM de gateways no arranca (mira {})", log_path().display()));
        }
        if let Some(line) = last_log_line()
            && line != shown
        {
            progress(&format!("VM: {line}"));
            shown = line;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// The `gw_up` request for a gateway, from its Keychain entries.
fn vpn_request(gw: &Gateway) -> Result<Value, String> {
    let config = crate::keychain::get(&config_account(&gw.id)).ok_or_else(|| {
        format!(
            "el gateway «{}» no tiene configuración: impórtala en el gateway",
            gw.name
        )
    })?;
    match &gw.kind {
        GatewayKind::Wireguard {} => Ok(vpn::wireguard_request(&config)),
        GatewayKind::Openvpn { user } => {
            let password = crate::keychain::get(&password_account(&gw.id)).unwrap_or_default();
            vpn::openvpn_request(&config, user, &password)
        }
        _ => Err("no es un gateway de la VM".into()),
    }
}

/// Name of the gateway inside the VM: its id plus a fingerprint of its
/// configuration, so an edited gateway is recreated.
fn vm_id(gw: &Gateway, req: &Value) -> String {
    format!("{}.{}", gw.id, vpn::fingerprint(req))
}

fn vm_gateways() -> Vec<Value> {
    request(&json!({ "op": "gw_list" }))
        .ok()
        .and_then(|r| r["gateways"].as_array().cloned())
        .unwrap_or_default()
}

/// Brings `gw` up in the VM (replacing an outdated copy) and waits until its
/// tunnel is up. Returns its name in the VM.
pub fn gateway_up(gw: &Gateway, progress: &dyn Fn(&str)) -> Result<String, String> {
    let req = vpn_request(gw)?;
    let id = vm_id(gw, &req);
    let prefix = format!("{}.", gw.id);
    let mut present = false;
    for g in vm_gateways() {
        let gid = g["id"].as_str().unwrap_or_default();
        let down = g["state"].as_str().is_some_and(|s| s.starts_with("down"));
        if gid == id && !down {
            present = true;
        } else if gid.starts_with(&prefix) {
            let _ = request(&json!({ "op": "gw_down", "id": gid }));
        }
    }
    if !present {
        progress(&format!("Conectando la VPN «{}»…", gw.name));
        request(&json!({ "op": "gw_up", "id": id, "vpn": req }))?;
    }
    let start = Instant::now();
    let mut last = String::new();
    loop {
        let state = vm_gateways()
            .into_iter()
            .find(|g| g["id"] == id.as_str())
            .and_then(|g| g["state"].as_str().map(str::to_string))
            .unwrap_or_else(|| "down (no existe)".into());
        if state == "up" {
            return Ok(id);
        }
        if state.starts_with("down") || start.elapsed() > TUNNEL_TIMEOUT {
            let log = request(&json!({ "op": "gw_log", "id": id }))
                .ok()
                .and_then(|r| r["lines"].as_array().cloned())
                .unwrap_or_default();
            let tail: Vec<&str> = log.iter().rev().take(4).filter_map(Value::as_str).collect();
            let why = if state.starts_with("down") {
                state
            } else {
                "sin respuesta del servidor VPN".into()
            };
            return Err(format!(
                "la VPN «{}» no conecta: {why}{}{}",
                gw.name,
                if tail.is_empty() { "" } else { "\r\n  " },
                tail.into_iter().rev().collect::<Vec<_>>().join("\r\n  ")
            ));
        }
        if state != last {
            progress(&format!("VPN «{}»: {}", gw.name, human_state(&state)));
            last = state;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Stops a gateway in the VM and forgets its secrets (it was deleted).
pub fn forget(gw: &Gateway) {
    crate::keychain::forget(&config_account(&gw.id));
    crate::keychain::forget(&password_account(&gw.id));
    forget_vm_copy(&gw.id);
}

/// Disconnects a gateway's VPN (it reconnects on the next connection).
pub fn disconnect(gw: &Gateway) {
    forget_vm_copy(&gw.id);
}

fn forget_vm_copy(id: &str) {
    let prefix = format!("{id}.");
    for g in vm_gateways() {
        if let Some(gid) = g["id"].as_str().filter(|g| g.starts_with(&prefix)) {
            let _ = request(&json!({ "op": "gw_down", "id": gid }));
        }
    }
}

/// A stream to `host:port` from inside the VM gateway `gw`.
pub async fn connect(gw: &Gateway, host: &str, port: u16, tty: &Tty) -> Result<Box<dyn Stream>, String> {
    let (gw, host, tty2) = (gw.clone(), host.to_string(), tty.clone());
    let std_stream = tokio::task::spawn_blocking(move || -> Result<UnixStream, String> {
        let progress = |m: &str| tty2.info(m);
        ensure_running(&progress)?;
        let id = gateway_up(&gw, &progress)?;
        let mut s = UnixStream::connect(control()).map_err(|e| e.to_string())?;
        writeln!(
            s,
            "{}",
            json!({ "op": "connect", "gw": id, "host": host, "port": port })
        )
        .map_err(|e| e.to_string())?;
        let line = rusty_vmm::bridge::read_line_unbuffered(&mut s).map_err(|e| e.to_string())?;
        let v: Value = serde_json::from_str(&line).map_err(|_| "respuesta no válida de la VM".to_string())?;
        if v["ok"] != true {
            return Err(format!(
                "gateway «{}»: {}",
                gw.name,
                v["error"].as_str().unwrap_or("error desconocido")
            ));
        }
        Ok(s)
    })
    .await
    .map_err(|e| e.to_string())??;
    std_stream.set_nonblocking(true).map_err(|e| e.to_string())?;
    let s = tokio::net::UnixStream::from_std(std_stream).map_err(|e| e.to_string())?;
    Ok(Box::new(s))
}

/// Short Spanish label of an agent state.
pub fn human_state(state: &str) -> &'static str {
    if state == "up" {
        "conectada"
    } else if state.starts_with("starting") || state.starts_with("connecting") {
        "conectando"
    } else {
        "caída"
    }
}

/// What the sidebar shows for a VM gateway.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TunnelState {
    /// The VM is off, or the gateway is not up in it.
    Off,
    Connecting,
    Up,
    Down(String),
}

static STATES: Mutex<Option<HashMap<String, TunnelState>>> = Mutex::new(None);
static GENERATION: AtomicU64 = AtomicU64::new(0);
static POLLER: std::sync::Once = std::sync::Once::new();

fn poll_once() -> HashMap<String, TunnelState> {
    if !control().exists() {
        return HashMap::new();
    }
    vm_gateways()
        .into_iter()
        .filter_map(|g| {
            let id = g["id"].as_str()?.rsplit_once('.')?.0.to_string();
            let state = g["state"].as_str().unwrap_or_default();
            let st = match human_state(state) {
                "conectada" => TunnelState::Up,
                "conectando" => TunnelState::Connecting,
                _ => TunnelState::Down(state.to_string()),
            };
            Some((id, st))
        })
        .collect()
}

/// Tunnel state of each VM gateway (by gateway id), refreshed every few
/// seconds in the background. [`generation`] changes when it does.
pub fn state(id: &str) -> TunnelState {
    POLLER.call_once(|| {
        std::thread::spawn(|| {
            loop {
                let next = poll_once();
                let mut cur = STATES.lock().unwrap_or_else(|e| e.into_inner());
                if cur.as_ref() != Some(&next) {
                    *cur = Some(next);
                    GENERATION.fetch_add(1, Ordering::Relaxed);
                }
                drop(cur);
                std::thread::sleep(Duration::from_secs(3));
            }
        });
    });
    STATES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(id).cloned())
        .unwrap_or(TunnelState::Off)
}

pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// Daemon status for the settings sheet, or `None` if it is not running.
pub fn status() -> Option<Value> {
    request(&json!({ "op": "vmd_status" })).ok()
}

/// Stops the VM (and every tunnel).
pub fn stop() -> Result<(), String> {
    request(&json!({ "op": "vmd_stop" })).map(drop)
}

/// Where the VM's logs are, for "show logs".
pub fn logs_dir() -> PathBuf {
    base()
}
