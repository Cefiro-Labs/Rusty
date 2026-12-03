//! Gateways: one network namespace per VPN.
//!
//! Gateway `i` is the namespace `rgw<i>` (bind-mounted by `ip netns` under
//! `/run/netns`). A veth pair links it to the VM: `rgw<i>` (198.18.0.0 + 4i + 1)
//! in the root namespace and `eth0` (+2) inside. The root namespace NATs that
//! traffic out of the uplink, so the VPN client reaches its server, while
//! everything the user asked for is created by this agent inside the namespace
//! with the socket mark [`MARK`]. A kill-switch rule rejects marked packets
//! leaving through `eth0`: user traffic can only go out through the tunnel,
//! and when the VPN drops it fails instead of leaking through the uplink.

use crate::proto::{GatewayInfo, Vpn};
use crate::util::{self, run};
use crate::{clients, dns, wg};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::os::unix::process::CommandExt;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// Socket mark of the traffic made on behalf of the user.
pub const MARK: u32 = 0x1;
const MAX_GATEWAYS: u32 = 32768; // 198.18.0.0/15 in /30 blocks
const LOG_LINES: usize = 300;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

static UPLINK: OnceLock<String> = OnceLock::new();
static GATEWAYS: OnceLock<Mutex<HashMap<String, Gateway>>> = OnceLock::new();

pub fn set_uplink(name: &str) {
    let _ = UPLINK.set(name.to_string());
}

fn uplink() -> &'static str {
    UPLINK.get().map_or("eth0", String::as_str)
}

fn gateways() -> std::sync::MutexGuard<'static, HashMap<String, Gateway>> {
    GATEWAYS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

type Log = Arc<Mutex<VecDeque<String>>>;

struct Gateway {
    index: u32,
    vpn: &'static str,
    /// DNS servers known when the gateway came up (WireGuard, `none`).
    dns: Vec<IpAddr>,
    /// The VPN client (`rusty-agent nsrun`), whose private /etc holds the
    /// resolv.conf the client wrote.
    client: Option<u32>,
    running: Arc<Mutex<bool>>,
    up: bool,
    log: Log,
    /// The client's stdin, to answer its prompts.
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    /// A line the client printed without ending it, and then waited: a
    /// question for the user (password, OTP, "push"…).
    prompt: Arc<Mutex<Option<String>>>,
}

impl Gateway {
    fn dns(&self) -> Vec<IpAddr> {
        match self.client {
            Some(pid) => std::fs::read_to_string(format!("/proc/{pid}/root/etc/resolv.conf"))
                .map(|s| dns::nameservers(&s))
                .unwrap_or_default(),
            None => self.dns.clone(),
        }
    }

    fn state(&self) -> String {
        match self.client {
            _ if !self.up => "starting".into(),
            Some(pid) if !*self.running.lock().unwrap() => format!("down (pid {pid} terminó)"),
            Some(pid)
                if self.vpn != "command"
                    && !std::path::Path::new(&format!("/proc/{pid}/root/etc/rusty-vpn-up")).exists() =>
            {
                "starting".into()
            }
            None if self.vpn == "wireguard" => wireguard_state(self.index),
            _ => "up".into(),
        }
    }
}

/// WireGuard has no connection: the tunnel counts as up while the last
/// handshake with every peer is recent (they renew every 2 minutes).
fn wireguard_state(index: u32) -> String {
    let Ok(out) = run_in(index, &["wg", "show", "wg0", "latest-handshakes"], None) else {
        return "down (no hay wg0)".into();
    };
    let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs());
    handshake_state(&out, now)
}

fn handshake_state(latest_handshakes: &str, now: u64) -> String {
    let times: Vec<u64> = latest_handshakes
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1)?.parse().ok())
        .collect();
    match times.iter().min() {
        None | Some(0) => "connecting (sin handshake)".into(),
        Some(&t) if now.saturating_sub(t) > 180 => format!("down (último handshake hace {} s)", now - t),
        Some(_) => "up".into(),
    }
}

/// Address `host` (1 = root side, 2 = gateway side) of gateway `index`'s /30.
pub fn link_addr(index: u32, host: u32) -> Ipv4Addr {
    Ipv4Addr::from(u32::from(Ipv4Addr::new(198, 18, 0, 0)) + 4 * index + host)
}

fn ns_name(index: u32) -> String {
    format!("rgw{index}")
}

fn ns_path(index: u32) -> String {
    format!("/run/netns/rgw{index}")
}

fn push_log(log: &Log, line: impl Into<String>) {
    let line = line.into();
    let mut l = log.lock().unwrap();
    if l.len() == LOG_LINES {
        l.pop_front();
    }
    l.push_back(line);
}

/// Root namespace rules: NAT the gateways out of the uplink, keep them away
/// from each other and from the VM's own services.
pub fn setup_root() -> Result<(), String> {
    std::fs::write("/proc/sys/net/ipv4/ip_forward", "1").map_err(|e| format!("ip_forward: {e}"))?;
    let up = uplink();
    let rules = format!(
        "table ip rusty {{
  chain postrouting {{ type nat hook postrouting priority srcnat; policy accept;
    ip saddr 198.18.0.0/15 oifname \"{up}\" masquerade
  }}
  chain forward {{ type filter hook forward priority filter; policy drop;
    ct state established,related accept
    iifname \"rgw*\" oifname \"{up}\" accept
  }}
  chain input {{ type filter hook input priority filter; policy accept;
    iifname \"rgw*\" ct state established,related accept
    iifname \"rgw*\" drop
  }}
}}
"
    );
    util::run_input(&["nft", "-f", "-"], Some(&rules)).map(drop)
}

/// Runs `argv` with the network namespace of gateway `index`.
fn run_in(index: u32, argv: &[&str], stdin: Option<&str>) -> Result<String, String> {
    let path = ns_path(index);
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..]).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() });
    unsafe {
        cmd.pre_exec(move || {
            util::enter_netns(&path).map_err(std::io::Error::other)?;
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(|e| format!("{}: {e}", argv[0]))?;
    if let Some(input) = stdin {
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!(
            "`{}` falló: {}",
            argv.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// Creates the namespace and its veth link, with a default route through the
/// root namespace (used by the VPN client to reach its server).
fn create_ns(index: u32) -> Result<(), String> {
    let (ns, outer) = (ns_name(index), ns_name(index));
    let (a1, a2) = (link_addr(index, 1), link_addr(index, 2));
    run(&["ip", "netns", "add", &ns])?;
    run(&[
        "ip", "link", "add", &outer, "type", "veth", "peer", "name", "eth0", "netns", &ns,
    ])?;
    run(&["ip", "addr", "add", &format!("{a1}/30"), "dev", &outer])?;
    run(&["ip", "link", "set", &outer, "up"])?;
    run(&["ip", "-n", &ns, "link", "set", "lo", "up"])?;
    run(&["ip", "-n", &ns, "addr", "add", &format!("{a2}/30"), "dev", "eth0"])?;
    run(&["ip", "-n", &ns, "link", "set", "eth0", "up"])?;
    run(&["ip", "-n", &ns, "route", "add", "default", "via", &a1.to_string()])?;
    Ok(())
}

fn kill_switch(index: u32) -> Result<(), String> {
    let rules = format!(
        "table inet rusty {{
  chain output {{ type filter hook output priority filter; policy accept;
    meta mark {MARK:#x} oifname \"eth0\" counter reject with icmpx type admin-prohibited
  }}
}}
"
    );
    run_in(index, &["nft", "-f", "-"], Some(&rules)).map(drop)
}

fn delete_ns(index: u32) {
    let ns = ns_name(index);
    let _ = run(&["ip", "netns", "del", &ns]);
    let _ = run(&["ip", "link", "del", &ns]);
}

fn wireguard_up(index: u32, config: &str, log: &Log) -> Result<Vec<IpAddr>, String> {
    let cfg = wg::parse(config, wg::resolve_endpoint)?;
    let ns = ns_name(index);
    let a1 = link_addr(index, 1).to_string();
    let ip = |args: &[&str]| -> Result<String, String> {
        let mut argv = vec!["ip", "-n", &ns];
        argv.extend_from_slice(args);
        run(&argv)
    };
    ip(&["link", "add", "wg0", "type", "wireguard"])?;
    run_in(index, &["wg", "setconf", "wg0", "/dev/stdin"], Some(&cfg.setconf))?;
    let mut v6 = false;
    for a in &cfg.addresses {
        v6 |= a.contains(':');
        ip(&["addr", "add", a, "dev", "wg0"])?;
    }
    ip(&["link", "set", "wg0", "mtu", &cfg.mtu.unwrap_or(1420).to_string(), "up"])?;
    for ep in &cfg.endpoints {
        match ep {
            IpAddr::V4(v4) => ip(&["route", "replace", &format!("{v4}/32"), "via", &a1, "dev", "eth0"])?,
            IpAddr::V6(_) => return Err(format!("endpoint IPv6 {ep}: la VM aún no tiene salida IPv6")),
        };
    }
    for net in &cfg.allowed {
        let is_v6 = net.contains(':');
        if is_v6 && !v6 {
            continue; // no IPv6 address on the tunnel: nothing would use the route
        }
        let dest = match net.as_str() {
            "0.0.0.0/0" | "::/0" => "default",
            other => other,
        };
        let fam = if is_v6 { "-6" } else { "-4" };
        ip(&[fam, "route", "replace", dest, "dev", "wg0"])?;
    }
    push_log(
        log,
        format!("WireGuard activo: {} vía {:?}", cfg.addresses.join(", "), cfg.endpoints),
    );
    Ok(cfg.dns)
}

/// What a client shares with its gateway: log, running flag, stdin, prompt.
type ClientIo<'a> = (
    &'a Log,
    &'a Arc<Mutex<bool>>,
    &'a Arc<Mutex<Option<ChildStdin>>>,
    &'a Arc<Mutex<Option<String>>>,
);

/// How long a line may stay unfinished before it counts as a prompt.
const PROMPT_IDLE: Duration = Duration::from_millis(400);

/// What a VPN client's output reader keeps between chunks.
#[derive(Default)]
struct Output {
    partial: [Vec<u8>; 2],
}

impl Output {
    /// Adds a chunk of stream `i`; returns the complete lines.
    fn feed(&mut self, i: usize, chunk: &[u8]) -> Vec<String> {
        let buf = &mut self.partial[i];
        buf.extend_from_slice(chunk);
        let mut lines = vec![];
        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=pos).collect();
            let text = String::from_utf8_lossy(&line);
            let text = text.trim_end_matches(['\r', '\n']);
            // openconnect redraws some lines with \r: keep the last version
            lines.push(text.rsplit('\r').next().unwrap_or("").to_string());
        }
        lines
    }

    /// The unfinished line the client is waiting on, if any. Prompts end in
    /// `:` or `?` ("Password:", "Response:"); anything else is a log line
    /// that is still being written.
    fn pending(&self) -> Option<String> {
        self.partial
            .iter()
            .rev()
            .map(|b| String::from_utf8_lossy(b).trim().to_string())
            .find(|t| t.ends_with([':', '?']))
    }
}

/// Starts `argv` inside the gateway through `rusty-agent nsrun`, collecting
/// its output in the gateway's log and noticing when it waits for input.
/// `first_input` is written to its stdin right away (a password).
fn spawn_client(index: u32, id: &str, argv: &[String], first_input: Option<&str>, gw: ClientIo) -> Result<u32, String> {
    let (log, running, stdin_slot, prompt) = gw;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut child = Command::new(exe)
        .arg("nsrun")
        .arg(ns_path(index))
        .arg("--")
        .args(argv)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("no se puede lanzar {}: {e}", argv[0]))?;
    let pid = child.id();
    *running.lock().unwrap() = true;
    let mut stdin = child.stdin.take();
    if let (Some(input), Some(pipe)) = (first_input, stdin.as_mut()) {
        let _ = writeln!(pipe, "{input}");
    }
    *stdin_slot.lock().unwrap() = stdin;

    let (tx, rx) = std::sync::mpsc::channel::<(usize, Vec<u8>)>();
    let streams: [Option<Box<dyn Read + Send>>; 2] = [
        child.stdout.take().map(|o| Box::new(o) as Box<dyn Read + Send>),
        child.stderr.take().map(|e| Box::new(e) as Box<dyn Read + Send>),
    ];
    for (i, out) in streams.into_iter().enumerate() {
        let Some(mut out) = out else { continue };
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n @ 1..) = out.read(&mut buf) {
                if tx.send((i, buf[..n].to_vec())).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);
    let (log2, prompt2, id2) = (log.clone(), prompt.clone(), id.to_string());
    std::thread::spawn(move || {
        let mut out = Output::default();
        loop {
            match rx.recv_timeout(PROMPT_IDLE) {
                Ok((i, chunk)) => {
                    *prompt2.lock().unwrap() = None;
                    for line in out.feed(i, &chunk) {
                        println!("[{id2}] {line}");
                        push_log(&log2, line);
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    let pending = out.pending();
                    let mut p = prompt2.lock().unwrap();
                    if pending.is_some() && *p != pending {
                        println!("[{id2}] (esperando respuesta) {}", pending.as_deref().unwrap_or(""));
                    }
                    *p = pending;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        *prompt2.lock().unwrap() = None;
    });

    let (log, running, stdin_slot, id) = (log.clone(), running.clone(), stdin_slot.clone(), id.to_string());
    std::thread::spawn(move || {
        let status = child.wait();
        *running.lock().unwrap() = false;
        *stdin_slot.lock().unwrap() = None;
        let msg = format!(
            "el cliente VPN terminó: {}",
            status.map_or_else(|e| e.to_string(), |s| s.to_string())
        );
        println!("[{id}] {msg}");
        push_log(&log, msg);
    });
    Ok(pid)
}

/// A fresh private directory for gateway `index`'s client files.
fn client_dir(index: u32) -> Result<String, String> {
    let dir = format!("/var/lib/rusty/gw{index}");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{dir}: {e}"))?;
    std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700)).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn openvpn_argv(
    index: u32,
    config: &str,
    files: &std::collections::BTreeMap<String, String>,
) -> Result<Vec<String>, String> {
    let dir = client_dir(index)?;
    let write = |name: &str, body: &str| -> Result<(), String> {
        if name.is_empty() || name.contains('/') || name.starts_with('.') {
            return Err(format!("nombre de archivo no válido: {name}"));
        }
        let path = format!("{dir}/{name}");
        std::fs::write(&path, body).map_err(|e| format!("{path}: {e}"))?;
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).map_err(|e| e.to_string())
    };
    write("client.conf", config)?;
    for (name, body) in files {
        write(name, body)?;
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok([
        "openvpn",
        "--cd",
        &dir,
        "--config",
        "client.conf",
        "--script-security",
        "2",
        "--up",
    ]
    .iter()
    .map(|s| s.to_string())
    .chain([format!("{} ovpn-up", exe.display()), "--up-restart".into()])
    .collect())
}

pub fn up(id: &str, vpn: Vpn) -> Result<(), String> {
    if id.is_empty() || id.len() > 64 {
        return Err("id de gateway no válido".into());
    }
    let log: Log = Default::default();
    let running = Arc::new(Mutex::new(false));
    let stdin: Arc<Mutex<Option<ChildStdin>>> = Default::default();
    let prompt: Arc<Mutex<Option<String>>> = Default::default();
    let client = (&log, &running, &stdin, &prompt);
    let index = {
        let mut gws = gateways();
        if gws.contains_key(id) {
            return Err(format!("el gateway {id} ya está activo"));
        }
        let index = (0..MAX_GATEWAYS)
            .find(|i| gws.values().all(|g| g.index != *i))
            .ok_or("no quedan direcciones para más gateways")?;
        let placeholder = Gateway {
            index,
            vpn: vpn.kind(),
            dns: vec![],
            client: None,
            running: running.clone(),
            up: false,
            log: log.clone(),
            stdin: stdin.clone(),
            prompt: prompt.clone(),
        };
        gws.insert(id.to_string(), placeholder);
        index
    };
    push_log(
        &log,
        format!("creando el gateway {id} ({}) en {}", vpn.kind(), ns_name(index)),
    );
    let result = (|| -> Result<(Vec<IpAddr>, Option<u32>), String> {
        delete_ns(index); // leftovers of a crashed agent
        create_ns(index)?;
        if !matches!(vpn, Vpn::None) {
            kill_switch(index)?;
        }
        match &vpn {
            Vpn::Wireguard { config } => Ok((wireguard_up(index, config, &log)?, None)),
            Vpn::Openvpn { config, files } => {
                let argv = openvpn_argv(index, config, files)?;
                Ok((vec![], Some(spawn_client(index, id, &argv, None, client)?)))
            }
            Vpn::Openconnect {
                protocol,
                server,
                user,
                password,
                authgroup,
                usergroup,
                servercert,
                cookie,
            } => {
                let opts = clients::Openconnect {
                    protocol,
                    server,
                    user,
                    password,
                    authgroup,
                    usergroup,
                    servercert,
                    cookie,
                };
                let (argv, first) = clients::openconnect_argv(&opts)?;
                Ok((vec![], Some(spawn_client(index, id, &argv, first.as_deref(), client)?)))
            }
            Vpn::Openfortivpn {
                server,
                user,
                password,
                trusted_cert,
            } => {
                let argv = clients::openfortivpn_argv(&client_dir(index)?, server, user, password, trusted_cert)?;
                Ok((vec![], Some(spawn_client(index, id, &argv, None, client)?)))
            }
            Vpn::Ipsec { config, files } => {
                let argv = clients::ipsec_argv(&client_dir(index)?, config, files)?;
                Ok((vec![], Some(spawn_client(index, id, &argv, None, client)?)))
            }
            Vpn::Command { argv } if argv.is_empty() => Err("la orden de la VPN está vacía".into()),
            Vpn::Command { argv } => Ok((vec![], Some(spawn_client(index, id, argv, None, client)?))),
            Vpn::None => {
                let resolv = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
                Ok((dns::nameservers(&resolv), None))
            }
        }
    })();
    let mut gws = gateways();
    match result {
        Ok((dns, client)) => {
            if let Some(g) = gws.get_mut(id) {
                g.dns = dns;
                g.client = client;
                g.up = true;
            }
            Ok(())
        }
        Err(e) => {
            gws.remove(id);
            drop(gws);
            delete_ns(index);
            println!("[{id}] {e}");
            Err(e)
        }
    }
}

pub fn down(id: &str) -> Result<(), String> {
    let gw = gateways()
        .remove(id)
        .ok_or_else(|| format!("el gateway {id} no existe"))?;
    if let Some(pid) = gw.client {
        stop_client(pid as i32, &gw.running);
    }
    delete_ns(gw.index);
    println!("[{id}] gateway eliminado");
    Ok(())
}

fn stop_client(pid: i32, running: &Arc<Mutex<bool>>) {
    unsafe { libc::kill(pid, libc::SIGTERM) };
    for _ in 0..50 {
        if !*running.lock().unwrap() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    unsafe { libc::kill(pid, libc::SIGKILL) };
}

pub fn list() -> Vec<GatewayInfo> {
    let mut v: Vec<GatewayInfo> = gateways()
        .iter()
        .map(|(id, g)| GatewayInfo {
            id: id.clone(),
            index: g.index,
            vpn: g.vpn,
            state: g.state(),
            dns: g.dns().iter().map(IpAddr::to_string).collect(),
            prompt: g.prompt.lock().unwrap().clone(),
        })
        .collect();
    v.sort_by_key(|g| g.index);
    v
}

pub fn log(id: &str) -> Result<Vec<String>, String> {
    let gws = gateways();
    let gw = gws.get(id).ok_or_else(|| format!("el gateway {id} no existe"))?;
    Ok(gw.log.lock().unwrap().iter().cloned().collect())
}

/// After the Mac sleeps or changes networks, NAT mappings and TCP sessions
/// of the tunnels may be dead without the clients knowing yet:
/// - WireGuard moves to a new UDP port, a fresh mapping in gvproxy's NAT
///   (and the next packet handshakes again);
/// - openconnect reconnects (SIGUSR2) and OpenVPN restarts (SIGUSR1);
/// - IPsec relies on its short DPD and MOBIKE; openfortivpn exits when its
///   tunnel dies, and is started again on the next connection.
///
/// Returns the gateways it touched.
pub fn kick() -> Vec<String> {
    let gws: Vec<(String, u32, &'static str, Option<u32>)> = gateways()
        .iter()
        .filter(|(_, g)| g.up)
        .map(|(id, g)| (id.clone(), g.index, g.vpn, g.client))
        .collect();
    let mut done = vec![];
    for (id, index, vpn, client) in gws {
        let ok = match (vpn, client) {
            ("wireguard", _) => run_in(index, &["wg", "set", "wg0", "listen-port", "0"], None).is_ok(),
            ("openconnect", Some(pid)) => unsafe { libc::kill(pid as i32, libc::SIGUSR2) == 0 },
            ("openvpn", Some(pid)) => unsafe { libc::kill(pid as i32, libc::SIGUSR1) == 0 },
            _ => false,
        };
        if ok {
            println!("[{id}] red del Mac cambiada o tras el reposo: túnel renovado");
            if let Some(g) = gateways().get(&id) {
                push_log(&g.log, "red del Mac cambiada o tras el reposo: túnel renovado");
            }
            done.push(id);
        }
    }
    done
}

/// Answers the pending prompt of gateway `id`'s VPN client.
pub fn input(id: &str, text: &str) -> Result<(), String> {
    let (stdin, prompt, log) = {
        let gws = gateways();
        let gw = gws.get(id).ok_or_else(|| format!("el gateway {id} no existe"))?;
        (gw.stdin.clone(), gw.prompt.clone(), gw.log.clone())
    };
    if text.contains(['\n', '\r']) {
        return Err("la respuesta no puede tener saltos de línea".into());
    }
    let mut stdin = stdin.lock().unwrap();
    let pipe = stdin.as_mut().ok_or("el cliente VPN no espera nada")?;
    writeln!(pipe, "{text}").map_err(|e| format!("no se pudo responder al cliente VPN: {e}"))?;
    let asked = prompt.lock().unwrap().take();
    push_log(&log, format!("{} (respondido)", asked.unwrap_or_default()));
    Ok(())
}

/// Opens a TCP connection to `host:port` from inside gateway `id`.
pub fn connect(id: &str, host: &str, port: u16) -> Result<TcpStream, String> {
    let (index, servers, log) = {
        let gws = gateways();
        let gw = gws.get(id).ok_or_else(|| format!("el gateway {id} no existe"))?;
        if !gw.up {
            return Err(format!("el gateway {id} aún se está creando"));
        }
        (gw.index, gw.dns(), gw.log.clone())
    };
    let host = host.to_string();
    let path = ns_path(index);
    // setns only affects the calling thread: do the work on a fresh one.
    let result = std::thread::spawn(move || -> Result<TcpStream, String> {
        util::enter_netns(&path)?;
        let addrs = dns::resolve(&host, &servers, MARK)?;
        let mut last = String::new();
        for ip in addrs {
            let addr = SocketAddr::new(ip, port);
            match connect_marked(addr) {
                Ok(s) => return Ok(s),
                Err(e) => last = format!("{addr}: {e}"),
            }
        }
        Err(format!("no se puede conectar con {host}:{port}: {last}"))
    })
    .join()
    .map_err(|_| "error interno al conectar".to_string())?;
    if let Err(e) = &result {
        push_log(&log, e.clone());
    }
    result
}

fn connect_marked(addr: SocketAddr) -> std::io::Result<TcpStream> {
    use socket2::{Domain, Protocol, Socket, Type};
    let sock = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))?;
    sock.set_mark(MARK)?;
    sock.connect_timeout(&addr.into(), CONNECT_TIMEOUT)?;
    sock.set_tcp_nodelay(true)?;
    Ok(sock.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_states() {
        assert_eq!(handshake_state("pk1\t0\n", 1000), "connecting (sin handshake)");
        assert_eq!(handshake_state("pk1\t990\npk2\t950\n", 1000), "up");
        assert!(handshake_state("pk1\t500\n", 1000).starts_with("down"));
        assert_eq!(handshake_state("", 1000), "connecting (sin handshake)");
    }

    #[test]
    fn prompts_and_lines() {
        let mut out = Output::default();
        assert_eq!(out.feed(1, b"POST https://vpn/\nPass"), ["POST https://vpn/"]);
        assert_eq!(out.pending(), None, "half a log line is not a prompt");
        assert!(out.feed(1, b"word: ").is_empty());
        assert_eq!(out.pending().as_deref(), Some("Password:"));
        assert_eq!(out.feed(1, b"\n"), ["Password: "]);
        assert_eq!(out.pending(), None);
        assert_eq!(out.feed(0, b"50%\r100%\r\n"), ["100%"]);
    }

    #[test]
    fn link_addresses() {
        assert_eq!(link_addr(0, 1), Ipv4Addr::new(198, 18, 0, 1));
        assert_eq!(link_addr(0, 2), Ipv4Addr::new(198, 18, 0, 2));
        assert_eq!(link_addr(64, 1), Ipv4Addr::new(198, 18, 1, 1));
        assert_eq!(link_addr(MAX_GATEWAYS - 1, 2), Ipv4Addr::new(198, 19, 255, 254));
    }
}
