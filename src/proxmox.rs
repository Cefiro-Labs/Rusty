//! Proxmox VE integration: direct `noVNC` (RFB over WebSocket) and native
//! `termproxy` (xterm.js PTY over WebSocket) sessions for QEMU VMs, LXC
//! containers and cluster nodes, plus cluster resource discovery.
//!
//! Supports both API Tokens (`PVEAPIToken`) and username/password (with TOTP
//! 2FA), routes through Rusty gateways (VPN, SSH jump, proxy), and verifies
//! self-signed Proxmox TLS certificates via Trust-On-First-Use (TOFU) pinned
//! per gateway in `~/.config/rusty/proxmox_known_hosts`.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use rustls::DigitallySignedStruct;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use serde::{Deserialize, Serialize};
use sha1::Digest as _;
use sha2::Digest as _;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::profiles::Launch;
use crate::remote::{Input, Remote};
use crate::session::{GridSize, Resizer, Session};
use crate::ssh::{ChanReader, ChanWriter, Tty, runtime};

/// Default Proxmox VE API/web port.
pub const DEFAULT_PORT: u16 = 8006;

pub fn default_port() -> u16 {
    DEFAULT_PORT
}

/// What kind of resource on a Proxmox node to connect to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResourceKind {
    #[default]
    Qemu,
    Lxc,
    Node,
}

impl ResourceKind {
    pub const ALL: [ResourceKind; 3] = [ResourceKind::Qemu, ResourceKind::Lxc, ResourceKind::Node];

    pub fn label(self) -> &'static str {
        match self {
            ResourceKind::Qemu => "QEMU (VM)",
            ResourceKind::Lxc => "LXC",
            ResourceKind::Node => tr!("Node"),
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            ResourceKind::Qemu => "VM",
            ResourceKind::Lxc => "LXC",
            ResourceKind::Node => tr!("Node"),
        }
    }
}

/// Whether a Proxmox profile opens the Server/Cluster dashboard or connects
/// directly to one VM, LXC container, or node console.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxmoxMode {
    /// Connects to a standalone host or cluster and opens the interactive browser.
    Server,
    /// Connects directly to a single VM, LXC container, or node console.
    #[default]
    Machine,
}

impl ProxmoxMode {
    pub const ALL: [ProxmoxMode; 2] = [ProxmoxMode::Server, ProxmoxMode::Machine];

    pub fn label(self) -> &'static str {
        match self {
            ProxmoxMode::Server => tr!("Server / Cluster"),
            ProxmoxMode::Machine => tr!("Machine"),
        }
    }
}

/// Console transport preference for a Proxmox resource.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConsoleKind {
    /// Automatically inspect hardware (`vga`, `serial0`, LXC `cmode`) and adapt.
    #[default]
    Auto,
    /// Force graphical noVNC console (RFB over WebSocket).
    Novnc,
    /// Force native text terminal via Proxmox `termproxy` (LXC, Node shell, or QEMU serial0).
    Terminal,
}

impl ConsoleKind {
    pub const ALL: [ConsoleKind; 3] = [ConsoleKind::Auto, ConsoleKind::Novnc, ConsoleKind::Terminal];

    pub fn label(self) -> &'static str {
        match self {
            ConsoleKind::Auto => tr!("Auto (adaptive)"),
            ConsoleKind::Novnc => "noVNC",
            ConsoleKind::Terminal => tr!("Terminal (xterm)"),
        }
    }
}

/// Concrete console transport resolved after inspecting a machine's hardware.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedConsole {
    Novnc,
    Terminal,
}

impl ResolvedConsole {
    pub fn as_kind(self) -> ConsoleKind {
        match self {
            ResolvedConsole::Novnc => ConsoleKind::Novnc,
            ResolvedConsole::Terminal => ConsoleKind::Terminal,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ResolvedConsole::Novnc => "noVNC",
            ResolvedConsole::Terminal => tr!("Terminal"),
        }
    }
}

/// Classification badge for a Proxmox resource's detected video/console hardware.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoTag {
    Novnc,
    NovncQxl,
    NovncAndSerial,
    Serial,
    SerialHeadless,
    LxcTerminal,
    NodeShell,
    AutoUnknown,
    NoConsole,
    Template,
}

impl VideoTag {
    pub fn badge(self) -> &'static str {
        match self {
            VideoTag::Novnc => "noVNC",
            VideoTag::NovncQxl => "noVNC (QXL)",
            VideoTag::NovncAndSerial => "noVNC · Serial",
            VideoTag::Serial => "Serial",
            VideoTag::SerialHeadless => tr!("Serial (headless)"),
            VideoTag::LxcTerminal => "LXC · Terminal",
            VideoTag::NodeShell => tr!("Node shell"),
            VideoTag::AutoUnknown => "Auto",
            VideoTag::NoConsole => tr!("No display"),
            VideoTag::Template => tr!("Template"),
        }
    }
}

/// Detected video/console capability for a Proxmox resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleProbe {
    /// Whether Rusty can open a console to this resource.
    pub compatible: bool,
    /// Primary console transport when `compatible == true`.
    pub primary: Option<ResolvedConsole>,
    /// Optional secondary console transport (e.g. Serial alongside graphical VGA).
    pub secondary: Option<ResolvedConsole>,
    pub tag: VideoTag,
    /// Short hardware explanation (e.g. `vga: virtio + serial0` or `vga: none`).
    pub detail: String,
}

impl Default for ConsoleProbe {
    fn default() -> Self {
        Self {
            compatible: true,
            primary: Some(ResolvedConsole::Novnc),
            secondary: None,
            tag: VideoTag::AutoUnknown,
            detail: String::new(),
        }
    }
}

/// Power management operation on a QEMU VM or LXC container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerAction {
    Start,
    Shutdown,
    Reboot,
    Resume,
}

impl PowerAction {
    fn api_segment(self) -> &'static str {
        match self {
            PowerAction::Start => "start",
            PowerAction::Shutdown => "shutdown",
            PowerAction::Reboot => "reboot",
            PowerAction::Resume => "resume",
        }
    }
}

/// One node in a Proxmox cluster or standalone host.
#[derive(Debug, Clone, PartialEq)]
pub struct ClusterNode {
    pub name: String,
    pub ip: Option<String>,
    pub online: bool,
    pub cpu: Option<f32>,
    pub mem: Option<u64>,
    pub maxmem: Option<u64>,
}

/// Detected Proxmox server topology (standalone host vs multi-node cluster).
#[derive(Debug, Clone, PartialEq)]
pub enum ClusterTopology {
    Standalone {
        node: String,
        online: bool,
    },
    Cluster {
        name: Option<String>,
        quorate: Option<bool>,
        nodes: Vec<ClusterNode>,
    },
}

impl ClusterTopology {
    pub fn is_cluster(&self) -> bool {
        matches!(self, ClusterTopology::Cluster { .. })
    }
}

/// Full live snapshot returned by [`discover_cluster`].
#[derive(Debug, Clone)]
pub struct ClusterSnapshot {
    pub topology: ClusterTopology,
    pub resources: Vec<ProxmoxResource>,
    /// Host that answered (primary host or a cluster failover node).
    pub active_host: String,
    /// Additional node IPs discovered in a cluster (for automatic failover).
    pub fallback_hosts: Vec<String>,
}

/// Authentication method against the Proxmox VE API.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxmoxAuth {
    /// API Token (`Authorization: PVEAPIToken=user@realm!tokenid=secret`).
    #[default]
    ApiToken,
    /// Username + password (`POST /api2/json/access/ticket`, supports TOTP 2FA).
    Password,
}

impl ProxmoxAuth {
    pub const ALL: [ProxmoxAuth; 2] = [ProxmoxAuth::ApiToken, ProxmoxAuth::Password];

    pub fn label(self) -> &'static str {
        match self {
            ProxmoxAuth::ApiToken => tr!("API Token"),
            ProxmoxAuth::Password => tr!("Password"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProxmoxTarget {
    #[serde(default)]
    pub mode: ProxmoxMode,
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    /// Additional cluster node hosts/IPs tried if `host` is unreachable.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallback_hosts: Vec<String>,
    /// Saved Proxmox Server profile id this target belongs to (or represents).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_id: Option<String>,
    /// Cluster node name (e.g. `pve`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub node: String,
    #[serde(default)]
    pub resource: ResourceKind,
    /// VMID for QEMU or LXC (unused for [`ResourceKind::Node`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vmid: Option<u32>,
    #[serde(default)]
    pub console: ConsoleKind,
    /// Automatically start a stopped VM/LXC when opening a Machine profile.
    #[serde(default)]
    pub auto_start: bool,
    #[serde(default)]
    pub auth: ProxmoxAuth,
    /// User (`root@pam`) or API token id (`root@pam!rusty`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub user: String,
    /// Profile id whose password or API token secret is stored in the Keychain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keychain_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Display & input options for `noVNC` sessions.
    #[serde(default)]
    pub vnc_options: crate::vnc_client::VncOptions,
    /// Where the connection leaves from (see `gateway.rs`); `None` = from the Mac.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway: Option<crate::gateway::Gateway>,
}

impl Default for ProxmoxTarget {
    fn default() -> Self {
        Self {
            mode: ProxmoxMode::Machine,
            host: String::new(),
            port: DEFAULT_PORT,
            fallback_hosts: Vec::new(),
            server_id: None,
            node: String::new(),
            resource: ResourceKind::Qemu,
            vmid: None,
            console: ConsoleKind::Auto,
            auto_start: false,
            auth: ProxmoxAuth::ApiToken,
            user: String::new(),
            keychain_id: None,
            name: None,
            vnc_options: crate::vnc_client::VncOptions::default(),
            gateway: None,
        }
    }
}

impl ProxmoxTarget {
    pub fn label(&self) -> String {
        if let Some(n) = &self.name
            && !n.trim().is_empty()
        {
            return n.clone();
        }
        if self.mode == ProxmoxMode::Server {
            return format!("pve {}", self.host);
        }
        match (self.resource, self.vmid) {
            (ResourceKind::Qemu, Some(id)) => format!("pve {}/vm-{id}", self.node),
            (ResourceKind::Lxc, Some(id)) => format!("pve {}/ct-{id}", self.node),
            (ResourceKind::Node, _) if !self.node.is_empty() => format!("pve {}", self.node),
            _ => format!("pve {}", self.host),
        }
    }

    /// Derive a single-machine console target from this server target.
    pub fn machine_target(&self, res: &ProxmoxResource, console: ConsoleKind) -> ProxmoxTarget {
        ProxmoxTarget {
            mode: ProxmoxMode::Machine,
            host: self.host.clone(),
            port: self.port,
            fallback_hosts: self.fallback_hosts.clone(),
            server_id: self.server_id.clone(),
            node: res.node.clone(),
            resource: res.resource,
            vmid: res.vmid,
            console,
            auto_start: false,
            auth: self.auth,
            user: self.user.clone(),
            keychain_id: self.keychain_id.clone(),
            name: Some(res.name.clone()),
            vnc_options: self.vnc_options.clone(),
            gateway: self.gateway.clone(),
        }
    }
}

/// One discoverable resource returned by [`discover_cluster`].
#[derive(Debug, Clone, PartialEq)]
pub struct ProxmoxResource {
    pub node: String,
    pub resource: ResourceKind,
    pub vmid: Option<u32>,
    pub name: String,
    pub status: String,
    pub template: bool,
    pub cpu: Option<f32>,
    pub mem: Option<u64>,
    pub maxmem: Option<u64>,
    pub probe: ConsoleProbe,
}

/// Error returned by non-interactive API helpers, allowing the UI to prompt
/// cleanly for an untrusted self-signed Proxmox certificate.
#[derive(Debug, Clone)]
pub enum ListError {
    UntrustedCert {
        host: String,
        key_id: String,
        fingerprint: String,
        changed: bool,
    },
    Other(String),
}

// ---- Session entry points ---------------------------------------------------

struct TermResizer(flume::Sender<GridSize>);
impl Resizer for TermResizer {
    fn resize(&self, size: GridSize, _: u16, _: u16) {
        let _ = self.0.send(size);
    }
}

/// Open a Proxmox VE machine session (`Auto`, `noVNC`, or `termproxy` native
/// terminal), optionally restoring a saved terminal snapshot first.
///
/// The session always carries both a `TermResizer` and an inactive `Remote`
/// handle so `ConsoleKind::Auto` can inspect the VM's video/serial hardware
/// after authenticating and seamlessly enter either graphical noVNC or native
/// terminal mode.
pub fn connect_session_with_snapshot(target: ProxmoxTarget, snapshot: Option<&[u8]>) -> Session {
    if target.mode == ProxmoxMode::Server {
        let (screen_tx, screen_rx) = flume::bounded::<Vec<u8>>(1);
        let (keys_tx, keys_rx) = flume::unbounded::<Vec<u8>>();
        struct IdleResize;
        impl Resizer for IdleResize {
            fn resize(&self, _: GridSize, _: u16, _: u16) {}
        }
        let mut session = Session::from_streams(
            GridSize { cols: 80, rows: 24 },
            Box::new(ChanReader {
                rx: screen_rx,
                pending: Vec::new(),
            }),
            Box::new(ChanWriter(keys_tx)),
            Box::new(IdleResize),
        );
        session.launch = Some(Launch::Proxmox(target));
        // Keep the stream open until the dashboard pane is closed.
        runtime().spawn(async move {
            let _hold = screen_tx;
            while keys_rx.recv_async().await.is_ok() {}
        });
        return session;
    }
    let (screen_tx, screen_rx) = flume::bounded::<Vec<u8>>(256);
    let (keys_tx, keys_rx) = flume::unbounded::<Vec<u8>>();
    let (resize_tx, resize_rx) = flume::unbounded::<GridSize>();
    let snap = (target.console != ConsoleKind::Novnc).then_some(snapshot).flatten();
    let mut session = Session::from_streams_with_snapshot(
        GridSize { cols: 80, rows: 24 },
        Box::new(ChanReader {
            rx: screen_rx,
            pending: Vec::new(),
        }),
        Box::new(ChanWriter(keys_tx)),
        Box::new(TermResizer(resize_tx)),
        snap,
    );
    session.launch = Some(Launch::Proxmox(target.clone()));
    let (remote, input) = Remote::new(session.waker());
    {
        let o = &target.vnc_options;
        // Only while not watching only: the view checks `view_only` live.
        remote.offer_clipboard.store(o.clipboard.to_remote(), Ordering::Relaxed);
        remote.cmd_as_ctrl.store(o.cmd_as_ctrl, Ordering::Relaxed);
        remote.actual_size.store(o.actual_size, Ordering::Relaxed);
        remote.view_only.store(o.view_only, Ordering::Relaxed);
    }
    session.remote = Some(remote.clone());
    session.link = remote.link.clone();
    let down = session.down.clone();
    let tty = Tty::new(screen_tx.clone(), keys_rx.clone());
    session.secret_prompt = tty.secret_prompt.clone();

    runtime().spawn(async move {
        use crate::session::{DownInfo, DownWait, set_down, set_down_wait};
        let mut last_size = GridSize { cols: 80, rows: 24 };
        loop {
            crate::session::set_link(&remote.link, crate::session::LINK_CONNECTING);
            set_down(&down, None);
            while let Ok(sz) = resize_rx.try_recv() {
                last_size = sz;
            }
            let (t, y, rm, i, stx, krx, rrx) = (
                target.clone(),
                tty.clone(),
                remote.clone(),
                input.clone(),
                screen_tx.clone(),
                keys_rx.clone(),
                resize_rx.clone(),
            );
            let sz_init = last_size;
            let r = match runtime()
                .spawn(async move {
                    let mut sz = sz_init;
                    let res = run_machine(&t, &y, &rm, &i, &stx, &krx, &rrx, &mut sz).await;
                    (res, sz)
                })
                .await
            {
                Ok((res, sz)) => {
                    last_size = sz;
                    res
                }
                Err(e) => Err(anyhow!("{}", tr!("internal Proxmox connection error: {e}", e = e))),
            };
            remote.set_active(false);
            let was_up = remote.link.load(Ordering::Relaxed) == crate::session::LINK_UP;
            let why = match r {
                Ok(()) => {
                    crate::session::set_link(&remote.link, crate::session::LINK_DOWN);
                    break;
                }
                Err(e) => format!("{e:#}"),
            };
            crate::session::set_link(&remote.link, crate::session::LINK_DOWN);
            let auto = was_up && target.vnc_options.auto_reconnect;
            let wait = if auto { DownWait::AutoRetry } else { DownWait::Choice };
            set_down(&down, Some(DownInfo::new(&why, was_up, wait)));
            tty.error(&format!("\n{why}"));
            if auto {
                tty.info(crate::i18n::tr(crate::session::AUTO_RECONNECT_HINT));
                if crate::session::auto_reconnect_countdown(&tty.keys).await {
                    continue;
                }
                set_down_wait(&down, DownWait::Choice);
            }
            tty.info(crate::i18n::tr(crate::session::RECONNECT_HINT));
            if !crate::session::wait_reconnect_choice_async(&tty.keys).await {
                break;
            }
        }
    });
    session
}

// ---- TLS TOFU (proxmox_known_hosts) -----------------------------------------

fn known_hosts_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".config/rusty/proxmox_known_hosts"))
}

fn known_hosts_key(gateway: Option<&crate::gateway::Gateway>, host: &str, port: u16) -> String {
    let clean = host.trim().trim_start_matches('[').trim_end_matches(']');
    let prefix = gateway.map(|g| g.rdp_key_prefix()).unwrap_or_default();
    format!("{prefix}{clean}:{port}")
}

fn cert_fingerprint(der: &[u8]) -> String {
    let d = sha2::Sha256::digest(der);
    d.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":")
}

static PVE_KH_LOCK: Mutex<()> = Mutex::new(());

fn lookup_known(text: &str, id: &str) -> Option<String> {
    text.lines()
        .find_map(|l| l.split_once(' ').filter(|(h, _)| *h == id).map(|(_, f)| f.to_string()))
}

fn remember_key(path: &Path, id: &str, fp: &str, overwrite: bool) -> Result<()> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    let mut lines: Vec<String> = Vec::new();
    let mut replaced = false;
    for line in existing.lines() {
        if let Some((h, saved)) = line.split_once(' ')
            && h == id
        {
            if saved == fp {
                return Ok(());
            }
            if !overwrite {
                bail!(
                    "{}",
                    tr!(
                        "the certificate of Proxmox server {id} changed while connecting",
                        id = id
                    )
                );
            }
            lines.push(format!("{id} {fp}"));
            replaced = true;
            continue;
        }
        if !line.trim().is_empty() {
            lines.push(line.to_string());
        }
    }
    if !replaced {
        lines.push(format!("{id} {fp}"));
    }
    let mut out = lines.join("\n");
    out.push('\n');
    crate::profiles::atomic_write_private(path, &out).map_err(|e| anyhow!("{e}"))
}

/// Trust and save a Proxmox server's SHA-256 certificate fingerprint (used by
/// the profile editor's VM picker after explicit user confirmation).
pub fn trust_host_fingerprint(
    gateway: Option<&crate::gateway::Gateway>,
    host: &str,
    port: u16,
    fingerprint: &str,
) -> Result<()> {
    let path = known_hosts_path().ok_or_else(|| anyhow!("cannot determine home directory"))?;
    let id = known_hosts_key(gateway, host, port);
    let _guard = PVE_KH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    remember_key(&path, &id, fingerprint, true)
}

#[derive(Debug)]
struct CertObservation {
    ca_trusted: bool,
    fingerprint: String,
}

#[derive(Debug)]
struct TofuVerifier {
    webpki: Option<Arc<rustls::client::WebPkiServerVerifier>>,
    algs: rustls::crypto::WebPkiSupportedAlgorithms,
    observed: Arc<Mutex<Option<CertObservation>>>,
}

impl ServerCertVerifier for TofuVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let ca_trusted = self.webpki.as_ref().is_some_and(|v| {
            v.verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
                .is_ok()
        });
        let fp = cert_fingerprint(end_entity.as_ref());
        *self.observed.lock().unwrap_or_else(|e| e.into_inner()) = Some(CertObservation {
            ca_trusted,
            fingerprint: fp,
        });
        // Real verification happens immediately after the TLS handshake, BEFORE
        // sending any HTTP request or credentials.
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.algs.supported_schemes()
    }
}

fn build_tls_connector() -> (tokio_rustls::TlsConnector, Arc<Mutex<Option<CertObservation>>>) {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = rustls::RootCertStore::empty();
    for cert in rustls_native_certs::load_native_certs().certs {
        let _ = roots.add(cert);
    }
    let webpki = rustls::client::WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
        .build()
        .ok();
    let observed: Arc<Mutex<Option<CertObservation>>> = Arc::default();
    let verifier = Arc::new(TofuVerifier {
        webpki,
        algs: provider.signature_verification_algorithms,
        observed: observed.clone(),
    });
    let cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("rustls versions")
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    (tokio_rustls::TlsConnector::from(Arc::new(cfg)), observed)
}

async fn verify_tofu_interactive(
    gateway: Option<&crate::gateway::Gateway>,
    host: &str,
    port: u16,
    obs: &CertObservation,
    tty: &Tty,
) -> Result<()> {
    if obs.ca_trusted {
        return Ok(());
    }
    let Some(path) = known_hosts_path() else {
        return Ok(());
    };
    let id = known_hosts_key(gateway, host, port);
    let known = {
        let _guard = PVE_KH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        lookup_known(&text, &id)
    };
    match known {
        Some(saved) if saved == obs.fingerprint => Ok(()),
        Some(saved) => {
            tty.error(&format!(
                "\r\n{}\r\n{}\r\n  {}: {}\r\n  {}: {}\r\n",
                tr!("WARNING: THE PROXMOX SERVER CERTIFICATE HAS CHANGED!"),
                tr!("Server {id} presented a different TLS certificate.", id = id),
                tr!("Expected SHA-256"),
                saved,
                tr!("Received SHA-256"),
                obs.fingerprint,
            ));
            bail!("{}", tr!("Proxmox TLS certificate mismatch"));
        }
        None => {
            tty.info(&format!(
                "{}\r\n  SHA-256: {}",
                tr!(
                    "The authenticity of Proxmox server {id} can't be established (self-signed certificate).",
                    id = id
                ),
                obs.fingerprint
            ));
            loop {
                let a = tty
                    .read_line(tr!("Are you sure you want to continue connecting (yes/no)? "), true)
                    .await?;
                match a.trim().to_ascii_lowercase().as_str() {
                    "yes" | "y" | "si" | "sí" => break,
                    "no" | "n" => bail!("{}", tr!("connection cancelled")),
                    _ => {}
                }
            }
            let _guard = PVE_KH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            remember_key(&path, &id, &obs.fingerprint, false)
        }
    }
}

fn verify_tofu_non_interactive(
    gateway: Option<&crate::gateway::Gateway>,
    host: &str,
    port: u16,
    obs: &CertObservation,
) -> std::result::Result<(), ListError> {
    if obs.ca_trusted {
        return Ok(());
    }
    let Some(path) = known_hosts_path() else {
        return Ok(());
    };
    let id = known_hosts_key(gateway, host, port);
    let known = {
        let _guard = PVE_KH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        lookup_known(&text, &id)
    };
    match known {
        Some(saved) if saved == obs.fingerprint => Ok(()),
        Some(_) => Err(ListError::UntrustedCert {
            host: host.to_string(),
            key_id: id,
            fingerprint: obs.fingerprint.clone(),
            changed: true,
        }),
        None => Err(ListError::UntrustedCert {
            host: host.to_string(),
            key_id: id,
            fingerprint: obs.fingerprint.clone(),
            changed: false,
        }),
    }
}

async fn connect_tcp(
    gateway: Option<&crate::gateway::Gateway>,
    host: &str,
    port: u16,
    user: &str,
    tty: Option<&Tty>,
) -> Result<crate::gateway::SyncStream> {
    let clean = host.trim().trim_start_matches('[').trim_end_matches(']');
    match gateway {
        Some(gw) => {
            let owned_tty;
            let tty_ref = match tty {
                Some(t) => {
                    t.info(&tr!("Going through the gateway “{}”…", gw.name));
                    t
                }
                None => {
                    let (stx, _srx) = flume::unbounded();
                    let (_ktx, krx) = flume::unbounded();
                    owned_tty = Tty::new(stx, krx);
                    &owned_tty
                }
            };
            let s = crate::gateway::connect(gw, clean, port, user, tty_ref)
                .await
                .map_err(|e| anyhow!("{e}"))?;
            Ok(crate::gateway::SyncStream::new(s))
        }
        None => {
            let tcp = tokio::time::timeout(Duration::from_secs(15), tokio::net::TcpStream::connect((clean, port)))
                .await
                .map_err(|_| anyhow!("{}", tr!("timed out")))??;
            let _ = tcp.set_nodelay(true);
            Ok(crate::gateway::SyncStream::new(Box::new(tcp)))
        }
    }
}

async fn connect_tls(
    gateway: Option<&crate::gateway::Gateway>,
    host: &str,
    port: u16,
    user: &str,
    tty: Option<&Tty>,
) -> Result<(
    tokio_rustls::client::TlsStream<crate::gateway::SyncStream>,
    CertObservation,
)> {
    let clean = host.trim().trim_start_matches('[').trim_end_matches(']');
    let tcp = connect_tcp(gateway, clean, port, user, tty).await?;
    let (connector, observed) = build_tls_connector();
    let server_name = ServerName::try_from(clean.to_string())
        .or_else(|_| ServerName::try_from("proxmox.local".to_string()))
        .map_err(|e| anyhow!("invalid host: {e}"))?;
    let stream = tokio::time::timeout(Duration::from_secs(15), connector.connect(server_name, tcp))
        .await
        .map_err(|_| anyhow!("{}", tr!("TLS handshake timed out")))?
        .map_err(|e| anyhow!("TLS: {e}"))?;
    let obs = observed
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .unwrap_or(CertObservation {
            ca_trusted: false,
            fingerprint: String::new(),
        });
    Ok((stream, obs))
}

// ---- Minimal HTTP/1.1 & RFC 6455 WebSocket ----------------------------------

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_HTTP_BODY: usize = 8 * 1024 * 1024;
const MAX_WS_FRAME: usize = 16 * 1024 * 1024;

pub(crate) fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn fill_random(buf: &mut [u8]) {
    #[cfg(target_os = "macos")]
    unsafe {
        libc::arc4random_buf(buf.as_mut_ptr().cast(), buf.len());
    }
    #[cfg(not(target_os = "macos"))]
    {
        use std::io::Read;
        if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
            let _ = f.read_exact(buf);
        }
    }
}

fn host_header(host: &str, port: u16) -> String {
    let clean = host.trim().trim_start_matches('[').trim_end_matches(']');
    if clean.contains(':') {
        format!("[{clean}]:{port}")
    } else {
        format!("{clean}:{port}")
    }
}

struct HttpResponse {
    status: u16,
    reason: String,
    body: Vec<u8>,
    keep_alive: bool,
}

async fn read_http_head_buf<S: AsyncRead + Unpin>(
    stream: &mut S,
    buf: &mut Vec<u8>,
) -> Result<(u16, String, HashMap<String, String>)> {
    let mut chunk = [0u8; 2048];
    let head_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > 64 * 1024 {
            bail!("HTTP response headers too large");
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            bail!("connection closed while reading HTTP response");
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head_str = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    buf.drain(..head_end + 4);
    let mut lines = head_str.split("\r\n");
    let status_line = lines.next().ok_or_else(|| anyhow!("empty HTTP response"))?;
    let mut parts = status_line.splitn(3, ' ');
    let _ver = parts.next();
    let status: u16 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| anyhow!("invalid HTTP status line: {status_line}"))?;
    let reason = parts.next().unwrap_or("").trim().to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    Ok((status, reason, headers))
}

async fn read_http_head<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> Result<(u16, String, HashMap<String, String>, Vec<u8>)> {
    let mut buf = Vec::with_capacity(1024);
    let (status, reason, headers) = read_http_head_buf(stream, &mut buf).await?;
    Ok((status, reason, headers, buf))
}

async fn read_chunked_buf<S: AsyncRead + Unpin>(stream: &mut S, buf: &mut Vec<u8>) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        let line_end = loop {
            if let Some(rel) = buf.windows(2).position(|w| w == b"\r\n") {
                break rel;
            }
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                return Ok(out);
            }
            buf.extend_from_slice(&tmp[..n]);
        };
        let size_str = std::str::from_utf8(&buf[..line_end])
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        buf.drain(..line_end + 2);
        let size = usize::from_str_radix(&size_str, 16).context("invalid HTTP chunk size")?;
        if size == 0 {
            // Consume optional trailer headers up to the terminating CRLF.
            loop {
                if buf.starts_with(b"\r\n") {
                    buf.drain(..2);
                    break;
                }
                if let Some(rel) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    buf.drain(..rel + 4);
                    break;
                }
                let n = stream.read(&mut tmp).await?;
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            break;
        }
        if out.len().saturating_add(size) > MAX_HTTP_BODY {
            bail!("HTTP response too large");
        }
        while buf.len() < size + 2 {
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                bail!("unexpected EOF in chunked HTTP response");
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        out.extend_from_slice(&buf[..size]);
        buf.drain(..size + 2);
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
async fn http_request_keepalive<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    buf: &mut Vec<u8>,
    method: &str,
    path: &str,
    host: &str,
    headers: &[(&str, &str)],
    body: &str,
    want_keep_alive: bool,
) -> Result<HttpResponse> {
    let conn_hdr = if want_keep_alive { "keep-alive" } else { "close" };
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: {conn_hdr}\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if !body.is_empty() || method == "POST" {
        req.push_str("Content-Type: application/x-www-form-urlencoded\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    req.push_str("\r\n");
    req.push_str(body);
    stream.write_all(req.as_bytes()).await?;
    stream.flush().await?;

    let (status, reason, resp_headers) = read_http_head_buf(stream, buf).await?;
    let server_close = resp_headers
        .get("connection")
        .is_some_and(|v| v.to_ascii_lowercase().contains("close"));
    let is_chunked = resp_headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let (body, can_reuse) = if is_chunked {
        (read_chunked_buf(stream, buf).await?, !server_close)
    } else if let Some(len) = resp_headers.get("content-length").and_then(|v| v.parse::<usize>().ok()) {
        if len > MAX_HTTP_BODY {
            bail!("HTTP response too large");
        }
        if buf.len() < len {
            let need = len - buf.len();
            let old = buf.len();
            buf.resize(old + need, 0);
            stream.read_exact(&mut buf[old..]).await?;
        }
        let body: Vec<u8> = buf.drain(..len).collect();
        (body, !server_close)
    } else {
        let mut body = std::mem::take(buf);
        let mut tmp = [0u8; 4096];
        loop {
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                break;
            }
            if body.len().saturating_add(n) > MAX_HTTP_BODY {
                bail!("HTTP response too large");
            }
            body.extend_from_slice(&tmp[..n]);
        }
        (body, false)
    };
    Ok(HttpResponse {
        status,
        reason,
        body,
        keep_alive: want_keep_alive && can_reuse,
    })
}

/// Reusable HTTP/1.1 Keep-Alive TLS session to a Proxmox VE host.
struct ApiClient {
    host: String,
    port: u16,
    hh: String,
    user: String,
    gateway: Option<crate::gateway::Gateway>,
    conn: Option<(tokio_rustls::client::TlsStream<crate::gateway::SyncStream>, Vec<u8>)>,
}

impl ApiClient {
    fn new(host: String, port: u16, user: String, gateway: Option<crate::gateway::Gateway>) -> Self {
        let hh = host_header(&host, port);
        Self {
            host,
            port,
            hh,
            user,
            gateway,
            conn: None,
        }
    }

    async fn request_non_interactive(
        &mut self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> std::result::Result<HttpResponse, ListError> {
        for attempt in 0..2 {
            let reused = self.conn.is_some();
            if self.conn.is_none() {
                let (stream, obs) = connect_tls(self.gateway.as_ref(), &self.host, self.port, &self.user, None)
                    .await
                    .map_err(|e| ListError::Other(format!("{e:#}")))?;
                verify_tofu_non_interactive(self.gateway.as_ref(), &self.host, self.port, &obs)?;
                self.conn = Some((stream, Vec::with_capacity(2048)));
            }
            let (stream, buf) = self.conn.as_mut().unwrap();
            match http_request_keepalive(stream, buf, method, path, &self.hh, headers, body, true).await {
                Ok(resp) => {
                    if !resp.keep_alive {
                        self.conn = None;
                    }
                    return Ok(resp);
                }
                Err(e) => {
                    self.conn = None;
                    if reused && attempt == 0 && method == "GET" {
                        continue;
                    }
                    return Err(ListError::Other(format!("{e:#}")));
                }
            }
        }
        Err(ListError::Other("Proxmox API request failed".into()))
    }

    async fn request_interactive(
        &mut self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
        tty: &Tty,
    ) -> Result<HttpResponse> {
        for attempt in 0..2 {
            let reused = self.conn.is_some();
            if self.conn.is_none() {
                let stream = open_verified_tls(self.gateway.as_ref(), &self.host, self.port, &self.user, tty).await?;
                self.conn = Some((stream, Vec::with_capacity(2048)));
            }
            let (stream, buf) = self.conn.as_mut().unwrap();
            match http_request_keepalive(stream, buf, method, path, &self.hh, headers, body, true).await {
                Ok(resp) => {
                    if !resp.keep_alive {
                        self.conn = None;
                    }
                    return Ok(resp);
                }
                Err(e) => {
                    self.conn = None;
                    if reused && attempt == 0 && method == "GET" {
                        continue;
                    }
                    return Err(e);
                }
            }
        }
        bail!("Proxmox API request failed")
    }
}

fn ws_accept_value(key: &str) -> String {
    let mut h = sha1::Sha1::new();
    h.update(key.as_bytes());
    h.update(WS_GUID.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(h.finalize())
}

struct WsConn<S> {
    stream: S,
    buf: Vec<u8>,
}

enum WsMsg {
    Binary(Vec<u8>),
    Text(Vec<u8>),
}

impl<S: AsyncRead + AsyncWrite + Unpin> WsConn<S> {
    async fn connect(
        mut stream: S,
        path: &str,
        host: &str,
        headers: &[(&str, &str)],
        subprotocol: Option<&str>,
    ) -> Result<Self> {
        let mut key_bytes = [0u8; 16];
        fill_random(&mut key_bytes);
        let key = base64::engine::general_purpose::STANDARD.encode(key_bytes);

        let mut req = format!(
            "GET {path} HTTP/1.1\r\n\
             Host: {host}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: {key}\r\n\
             Sec-WebSocket-Version: 13\r\n"
        );
        if let Some(proto) = subprotocol {
            req.push_str(&format!("Sec-WebSocket-Protocol: {proto}\r\n"));
        }
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        stream.write_all(req.as_bytes()).await?;
        stream.flush().await?;

        let (status, reason, resp_headers, leftover) = read_http_head(&mut stream).await?;
        if status != 101 {
            bail!("WebSocket upgrade failed: HTTP {status} {reason}");
        }
        let expected = ws_accept_value(&key);
        let got = resp_headers
            .get("sec-websocket-accept")
            .map(String::as_str)
            .unwrap_or("");
        if got != expected {
            bail!("WebSocket handshake rejected (invalid Sec-WebSocket-Accept)");
        }
        Ok(Self { stream, buf: leftover })
    }

    async fn read_exact_buf(&mut self, n: usize) -> Result<Option<Vec<u8>>> {
        while self.buf.len() < n {
            let mut tmp = [0u8; 8192];
            let r = self.stream.read(&mut tmp).await?;
            if r == 0 {
                if self.buf.is_empty() {
                    return Ok(None);
                }
                bail!("unexpected EOF in WebSocket stream");
            }
            self.buf.extend_from_slice(&tmp[..r]);
        }
        let out: Vec<u8> = self.buf.drain(..n).collect();
        Ok(Some(out))
    }

    async fn write_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<()> {
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | (opcode & 0x0f));
        let len = payload.len();
        if len < 126 {
            frame.push(0x80 | (len as u8));
        } else if len <= 0xffff {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        let mut mask = [0u8; 4];
        fill_random(&mut mask);
        frame.extend_from_slice(&mask);
        for (i, b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i & 3]);
        }
        self.stream.write_all(&frame).await?;
        self.stream.flush().await?;
        Ok(())
    }

    async fn write_binary(&mut self, payload: &[u8]) -> Result<()> {
        self.write_frame(0x02, payload).await
    }

    async fn write_close(&mut self) {
        let _ = self.write_frame(0x08, &[]).await;
    }

    async fn read_msg(&mut self) -> Result<Option<WsMsg>> {
        let mut frag_opcode: Option<u8> = None;
        let mut assembled = Vec::new();
        loop {
            let Some(h) = self.read_exact_buf(2).await? else {
                return Ok(None);
            };
            let fin = (h[0] & 0x80) != 0;
            let opcode = h[0] & 0x0f;
            let masked = (h[1] & 0x80) != 0;
            let mut len = (h[1] & 0x7f) as usize;
            if len == 126 {
                let Some(ext) = self.read_exact_buf(2).await? else {
                    return Ok(None);
                };
                len = u16::from_be_bytes([ext[0], ext[1]]) as usize;
            } else if len == 127 {
                let Some(ext) = self.read_exact_buf(8).await? else {
                    return Ok(None);
                };
                len = u64::from_be_bytes(ext.try_into().unwrap()) as usize;
            }
            if len > MAX_WS_FRAME {
                bail!("WebSocket frame too large ({len} bytes)");
            }
            let mask = if masked {
                let Some(m) = self.read_exact_buf(4).await? else {
                    return Ok(None);
                };
                Some([m[0], m[1], m[2], m[3]])
            } else {
                None
            };
            let mut payload = if len == 0 {
                Vec::new()
            } else {
                let Some(p) = self.read_exact_buf(len).await? else {
                    return Ok(None);
                };
                p
            };
            if let Some(m) = mask {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= m[i & 3];
                }
            }
            match opcode {
                // Control frames (may be interleaved in fragmented messages).
                0x08 => {
                    let _ = self.write_frame(0x08, &[]).await;
                    return Ok(None);
                }
                0x09 => {
                    // Ping -> Pong with identical payload.
                    let _ = self.write_frame(0x0a, &payload).await;
                }
                0x0a => {} // Pong
                0x01 | 0x02 => {
                    if fin {
                        return Ok(Some(if opcode == 0x01 {
                            WsMsg::Text(payload)
                        } else {
                            WsMsg::Binary(payload)
                        }));
                    }
                    frag_opcode = Some(opcode);
                    assembled = payload;
                }
                0x00 => {
                    if assembled.len().saturating_add(payload.len()) > MAX_WS_FRAME {
                        bail!("fragmented WebSocket message too large");
                    }
                    assembled.extend_from_slice(&payload);
                    if fin {
                        let op = frag_opcode.take().unwrap_or(0x02);
                        return Ok(Some(if op == 0x01 {
                            WsMsg::Text(assembled)
                        } else {
                            WsMsg::Binary(assembled)
                        }));
                    }
                }
                _ => {}
            }
        }
    }
}

/// Adapt a binary WebSocket into an `AsyncRead + AsyncWrite` byte stream for `vnc-rs`.
fn ws_into_byte_stream<S>(mut ws: WsConn<S>) -> tokio::io::DuplexStream
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (client_end, mut pump_end) = tokio::io::duplex(128 * 1024);
    runtime().spawn(async move {
        let mut out_buf = [0u8; 32 * 1024];
        loop {
            tokio::select! {
                msg = ws.read_msg() => {
                    match msg {
                        Ok(Some(WsMsg::Binary(data) | WsMsg::Text(data))) => {
                            if pump_end.write_all(&data).await.is_err() {
                                break;
                            }
                        }
                        Ok(None) | Err(_) => break,
                    }
                }
                n = pump_end.read(&mut out_buf) => {
                    match n {
                        Ok(0) | Err(_) => {
                            ws.write_close().await;
                            break;
                        }
                        Ok(n) => {
                            if ws.write_binary(&out_buf[..n]).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            }
        }
    });
    client_end
}

// ---- Proxmox REST API helpers -----------------------------------------------

#[derive(Clone)]
enum AuthCreds {
    ApiToken { header: String },
    Ticket { cookie: String, csrf: String },
}

impl AuthCreds {
    fn headers(&self, is_post: bool) -> Vec<(&'static str, &str)> {
        match self {
            AuthCreds::ApiToken { header } => vec![("Authorization", header.as_str())],
            AuthCreds::Ticket { cookie, csrf } => {
                if is_post && !csrf.is_empty() {
                    vec![("Cookie", cookie.as_str()), ("CSRFPreventionToken", csrf.as_str())]
                } else {
                    vec![("Cookie", cookie.as_str())]
                }
            }
        }
    }
}

fn parse_pve_json(resp: &HttpResponse) -> Result<serde_json::Value> {
    if resp.status == 401 {
        bail!(
            "{}",
            tr!(
                "Proxmox authentication failed (HTTP 401: {})",
                if resp.reason.is_empty() {
                    "Unauthorized"
                } else {
                    &resp.reason
                }
            )
        );
    }
    if resp.status == 403 {
        bail!(
            "{}",
            tr!(
                "Proxmox permission denied (HTTP 403: {})",
                if resp.reason.is_empty() {
                    "Forbidden"
                } else {
                    &resp.reason
                }
            )
        );
    }
    if !(200..300).contains(&resp.status) {
        let snippet = String::from_utf8_lossy(&resp.body);
        let detail = snippet.trim();
        if detail.is_empty() {
            bail!("Proxmox HTTP {} {}", resp.status, resp.reason);
        } else {
            bail!("Proxmox HTTP {} {}: {detail}", resp.status, resp.reason);
        }
    }
    let val: serde_json::Value = serde_json::from_slice(&resp.body).context("invalid JSON from Proxmox")?;
    Ok(val.get("data").cloned().unwrap_or(val))
}

// ---- Video / console auto-detection & topology parsing ----------------------

fn json_is_truthy(v: &serde_json::Value) -> bool {
    v.as_i64().is_some_and(|n| n != 0)
        || v.as_bool() == Some(true)
        || v.as_str().is_some_and(|s| s == "1" || s.eq_ignore_ascii_case("true"))
}

/// Inspect a QEMU VM `/config` JSON payload and determine its video/serial
/// console compatibility and preferred transport.
pub fn analyze_qemu_config(cfg: &serde_json::Value) -> ConsoleProbe {
    if cfg.get("template").is_some_and(json_is_truthy) {
        return ConsoleProbe {
            compatible: false,
            primary: None,
            secondary: None,
            tag: VideoTag::Template,
            detail: tr!("VM template (cannot be started or connected)").into(),
        };
    }
    let raw_vga = cfg.get("vga").and_then(|v| v.as_str()).unwrap_or("").trim();
    let vga_type = raw_vga.split(',').next().unwrap_or("").trim().to_ascii_lowercase();
    let has_serial0 = cfg
        .get("serial0")
        .and_then(|v| v.as_str())
        .is_some_and(|s| s.trim().starts_with("socket"));
    let has_any_serial_socket = ["serial0", "serial1", "serial2", "serial3"].iter().any(|k| {
        cfg.get(*k)
            .and_then(|v| v.as_str())
            .is_some_and(|s| s.trim().starts_with("socket"))
    });

    if vga_type.starts_with("serial") {
        let matching_socket = cfg
            .get(vga_type.as_str())
            .and_then(|v| v.as_str())
            .is_some_and(|s| s.trim().starts_with("socket"))
            || has_serial0;
        if matching_socket {
            return ConsoleProbe {
                compatible: true,
                primary: Some(ResolvedConsole::Terminal),
                secondary: None,
                tag: VideoTag::Serial,
                detail: format!("vga: {vga_type} + serial socket"),
            };
        }
        return ConsoleProbe {
            compatible: false,
            primary: None,
            secondary: None,
            tag: VideoTag::NoConsole,
            detail: format!("vga: {vga_type} (missing socket)"),
        };
    }

    if vga_type == "none" {
        if has_serial0 || has_any_serial_socket {
            return ConsoleProbe {
                compatible: true,
                primary: Some(ResolvedConsole::Terminal),
                secondary: None,
                tag: VideoTag::SerialHeadless,
                detail: "vga: none + serial0: socket".into(),
            };
        }
        return ConsoleProbe {
            compatible: false,
            primary: None,
            secondary: None,
            tag: VideoTag::NoConsole,
            detail: tr!("vga: none without serial0 socket").into(),
        };
    }

    if vga_type.starts_with("qxl") {
        let detail = if has_serial0 {
            format!("vga: {vga_type} (SPICE/noVNC) + serial0")
        } else {
            format!("vga: {vga_type} (SPICE/noVNC)")
        };
        return ConsoleProbe {
            compatible: true,
            primary: Some(ResolvedConsole::Novnc),
            secondary: has_serial0.then_some(ResolvedConsole::Terminal),
            tag: VideoTag::NovncQxl,
            detail,
        };
    }

    let vga_display = if vga_type.is_empty() { "std" } else { vga_type.as_str() };
    if has_serial0 {
        ConsoleProbe {
            compatible: true,
            primary: Some(ResolvedConsole::Novnc),
            secondary: Some(ResolvedConsole::Terminal),
            tag: VideoTag::NovncAndSerial,
            detail: format!("vga: {vga_display} + serial0: socket"),
        }
    } else {
        ConsoleProbe {
            compatible: true,
            primary: Some(ResolvedConsole::Novnc),
            secondary: None,
            tag: VideoTag::Novnc,
            detail: format!("vga: {vga_display}"),
        }
    }
}

/// Inspect an LXC container `/config` JSON payload.
pub fn analyze_lxc_config(cfg: &serde_json::Value) -> ConsoleProbe {
    if cfg.get("template").is_some_and(json_is_truthy) {
        return ConsoleProbe {
            compatible: false,
            primary: None,
            secondary: None,
            tag: VideoTag::Template,
            detail: tr!("Container template (cannot be started or connected)").into(),
        };
    }
    let cmode = cfg
        .get("cmode")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("tty");
    ConsoleProbe {
        compatible: true,
        primary: Some(ResolvedConsole::Terminal),
        secondary: Some(ResolvedConsole::Novnc),
        tag: VideoTag::LxcTerminal,
        detail: format!("LXC cmode: {cmode}"),
    }
}

pub fn probe_for_node() -> ConsoleProbe {
    ConsoleProbe {
        compatible: true,
        primary: Some(ResolvedConsole::Terminal),
        secondary: Some(ResolvedConsole::Novnc),
        tag: VideoTag::NodeShell,
        detail: tr!("Proxmox host shell").into(),
    }
}

fn fallback_probe_without_config(resource: ResourceKind, template: bool) -> ConsoleProbe {
    if template {
        return ConsoleProbe {
            compatible: false,
            primary: None,
            secondary: None,
            tag: VideoTag::Template,
            detail: tr!("Template").into(),
        };
    }
    match resource {
        ResourceKind::Node => probe_for_node(),
        ResourceKind::Lxc => ConsoleProbe {
            compatible: true,
            primary: Some(ResolvedConsole::Terminal),
            secondary: Some(ResolvedConsole::Novnc),
            tag: VideoTag::LxcTerminal,
            detail: "LXC".into(),
        },
        ResourceKind::Qemu => ConsoleProbe {
            compatible: true,
            primary: Some(ResolvedConsole::Novnc),
            secondary: None,
            tag: VideoTag::AutoUnknown,
            detail: tr!("Auto (config unreadable; requires VM.Audit)").into(),
        },
    }
}

/// Parse `/api2/json/cluster/status` into standalone vs multi-node cluster topology.
pub fn parse_cluster_status(data: &serde_json::Value) -> Option<ClusterTopology> {
    let arr = data.as_array()?;
    let mut cluster_name: Option<String> = None;
    let mut quorate: Option<bool> = None;
    let mut is_cluster = false;
    let mut nodes: Vec<ClusterNode> = Vec::new();
    for item in arr {
        match item.get("type").and_then(|v| v.as_str()) {
            Some("cluster") => {
                is_cluster = true;
                cluster_name = item
                    .get("name")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                quorate = item.get("quorate").map(json_is_truthy);
            }
            Some("node") => {
                if let Some(name) = item.get("name").and_then(|v| v.as_str()) {
                    let ip = item
                        .get("ip")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .map(String::from);
                    let online = item.get("online").map(json_is_truthy).unwrap_or(true);
                    nodes.push(ClusterNode {
                        name: name.to_string(),
                        ip,
                        online,
                        cpu: None,
                        mem: None,
                        maxmem: None,
                    });
                }
            }
            _ => {}
        }
    }
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    if is_cluster || nodes.len() > 1 {
        Some(ClusterTopology::Cluster {
            name: cluster_name,
            quorate,
            nodes,
        })
    } else if let Some(only) = nodes.into_iter().next() {
        Some(ClusterTopology::Standalone {
            node: only.name,
            online: only.online,
        })
    } else {
        None
    }
}

fn candidate_hosts(primary: &str, fallbacks: &[String]) -> Vec<String> {
    let mut hosts = Vec::new();
    let p = primary.trim();
    if !p.is_empty() {
        hosts.push(p.to_string());
    }
    for h in fallbacks {
        let h = h.trim();
        if !h.is_empty() && !hosts.iter().any(|x| x.eq_ignore_ascii_case(h)) {
            hosts.push(h.to_string());
        }
    }
    hosts
}

fn proxy_endpoint(
    resource: ResourceKind,
    node: &str,
    vmid: Option<u32>,
    console: ResolvedConsole,
) -> Result<(String, &'static str)> {
    let n = url_encode(node.trim());
    if n.is_empty() {
        bail!("{}", tr!("Proxmox node name is required"));
    }
    let need_vmid = || vmid.ok_or_else(|| anyhow!("{}", tr!("VMID is required")));
    Ok(match (resource, console) {
        (ResourceKind::Qemu, ResolvedConsole::Novnc) => (
            format!("/api2/json/nodes/{n}/qemu/{}/vncproxy", need_vmid()?),
            "websocket=1&generate-password=1",
        ),
        (ResourceKind::Lxc, ResolvedConsole::Novnc) => (
            format!("/api2/json/nodes/{n}/lxc/{}/vncproxy", need_vmid()?),
            "websocket=1",
        ),
        (ResourceKind::Node, ResolvedConsole::Novnc) => (format!("/api2/json/nodes/{n}/vncshell"), "websocket=1"),
        (ResourceKind::Qemu, ResolvedConsole::Terminal) => {
            (format!("/api2/json/nodes/{n}/qemu/{}/termproxy", need_vmid()?), "")
        }
        (ResourceKind::Lxc, ResolvedConsole::Terminal) => {
            (format!("/api2/json/nodes/{n}/lxc/{}/termproxy", need_vmid()?), "")
        }
        (ResourceKind::Node, ResolvedConsole::Terminal) => (format!("/api2/json/nodes/{n}/termproxy"), ""),
    })
}

fn ws_endpoint(resource: ResourceKind, node: &str, vmid: Option<u32>, port: &str, ticket: &str) -> Result<String> {
    let n = url_encode(node.trim());
    let enc_ticket = url_encode(ticket);
    let enc_port = url_encode(port);
    let need_vmid = || vmid.ok_or_else(|| anyhow!("{}", tr!("VMID is required")));
    Ok(match resource {
        ResourceKind::Qemu => {
            format!(
                "/api2/json/nodes/{n}/qemu/{}/vncwebsocket?port={enc_port}&vncticket={enc_ticket}",
                need_vmid()?
            )
        }
        ResourceKind::Lxc => {
            format!(
                "/api2/json/nodes/{n}/lxc/{}/vncwebsocket?port={enc_port}&vncticket={enc_ticket}",
                need_vmid()?
            )
        }
        ResourceKind::Node => {
            format!("/api2/json/nodes/{n}/vncwebsocket?port={enc_port}&vncticket={enc_ticket}")
        }
    })
}

struct ProxyTicket {
    port: String,
    ticket: String,
    /// One-time VNC password when `generate-password=1` was returned (QEMU).
    password: Option<String>,
    user: String,
}

fn parse_proxy_ticket(data: &serde_json::Value) -> Result<ProxyTicket> {
    let port = data
        .get("port")
        .and_then(|v| {
            v.as_str()
                .map(String::from)
                .or_else(|| v.as_u64().map(|n| n.to_string()))
        })
        .ok_or_else(|| anyhow!("Proxmox proxy response missing port"))?;
    let ticket = data
        .get("ticket")
        .and_then(|v| v.as_str())
        .map(String::from)
        .ok_or_else(|| anyhow!("Proxmox proxy response missing ticket"))?;
    let password = data.get("password").and_then(|v| v.as_str()).map(String::from);
    let user = data.get("user").and_then(|v| v.as_str()).unwrap_or("").to_string();
    Ok(ProxyTicket {
        port,
        ticket,
        password,
        user,
    })
}

async fn open_verified_tls(
    gateway: Option<&crate::gateway::Gateway>,
    host: &str,
    port: u16,
    user: &str,
    tty: &Tty,
) -> Result<tokio_rustls::client::TlsStream<crate::gateway::SyncStream>> {
    let (stream, obs) = connect_tls(gateway, host, port, user, Some(tty)).await?;
    verify_tofu_interactive(gateway, host, port, &obs, tty).await?;
    Ok(stream)
}

async fn open_interactive_client(target: &ProxmoxTarget, tty: &Tty) -> Result<ApiClient> {
    let hosts = candidate_hosts(&target.host, &target.fallback_hosts);
    if hosts.is_empty() {
        bail!("{}", tr!("Host is required"));
    }
    let mut last_err: Option<anyhow::Error> = None;
    for (idx, host) in hosts.iter().enumerate() {
        if idx > 0 {
            tty.info(&tr!(
                "Primary node unreachable; trying cluster node {host}…",
                host = host
            ));
        }
        match connect_tls(target.gateway.as_ref(), host, target.port, &target.user, Some(tty)).await {
            Ok((stream, obs)) => {
                // Never fall back past a certificate mismatch or user refusal.
                verify_tofu_interactive(target.gateway.as_ref(), host, target.port, &obs, tty).await?;
                let mut api = ApiClient::new(host.clone(), target.port, target.user.clone(), target.gateway.clone());
                api.conn = Some((stream, Vec::with_capacity(2048)));
                return Ok(api);
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow!("{}", tr!("Host is required"))))
}

async fn authenticate_interactive(
    target: &ProxmoxTarget,
    api: &mut ApiClient,
    tty: &Tty,
) -> Result<(AuthCreds, Option<String>)> {
    let saved = crate::keychain::get_async(target.keychain_id.clone()).await;
    let user = target.user.trim();
    if user.is_empty() {
        bail!("{}", tr!("Proxmox user or API token ID is required"));
    }
    let mut newly_typed: Option<String> = None;
    let secret = match saved.clone() {
        Some(s) if !s.is_empty() => s,
        _ => {
            let prompt = match target.auth {
                ProxmoxAuth::ApiToken => tr!("API token secret for {}: ", user),
                ProxmoxAuth::Password => tr!("Password for {} on {}: ", user, api.host),
            };
            let s = tty.read_line(&prompt, false).await?;
            newly_typed = Some(s.clone());
            s
        }
    };

    match target.auth {
        ProxmoxAuth::ApiToken => {
            let header = format!("PVEAPIToken={user}={secret}");
            Ok((AuthCreds::ApiToken { header }, newly_typed))
        }
        ProxmoxAuth::Password => {
            let username = if user.contains('@') {
                user.to_string()
            } else {
                format!("{user}@pam")
            };
            let body = format!("username={}&password={}", url_encode(&username), url_encode(&secret));
            let resp = api
                .request_interactive("POST", "/api2/json/access/ticket", &[], &body, tty)
                .await?;
            if resp.status == 401
                && saved.is_some()
                && let Some(id) = &target.keychain_id
            {
                crate::keychain::forget(id);
            }
            let mut data = parse_pve_json(&resp)?;

            // Handle optional Proxmox 2FA / TOTP challenge.
            let need_tfa = data.get("NeedTFA").is_some_and(json_is_truthy);
            if need_tfa {
                let challenge = data
                    .get("ticket")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow!("Proxmox TFA challenge missing ticket"))?;
                let code = tty.read_line(tr!("Proxmox 2FA / TOTP code: "), true).await?;
                let code = code.trim();
                let tfa_pass = if code.contains(':') {
                    code.to_string()
                } else {
                    format!("totp:{code}")
                };
                let body2 = format!(
                    "username={}&password={}&tfa-challenge={}",
                    url_encode(&username),
                    url_encode(&tfa_pass),
                    url_encode(challenge)
                );
                let resp2 = api
                    .request_interactive("POST", "/api2/json/access/ticket", &[], &body2, tty)
                    .await?;
                data = parse_pve_json(&resp2)?;
            }

            let ticket = data
                .get("ticket")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("Proxmox login response missing ticket"))?;
            let csrf = data
                .get("CSRFPreventionToken")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            Ok((
                AuthCreds::Ticket {
                    cookie: format!("PVEAuthCookie={ticket}"),
                    csrf,
                },
                newly_typed,
            ))
        }
    }
}

fn resource_api_segment(resource: ResourceKind) -> Option<&'static str> {
    match resource {
        ResourceKind::Qemu => Some("qemu"),
        ResourceKind::Lxc => Some("lxc"),
        ResourceKind::Node => None,
    }
}

/// If a VM/LXC migrated to another node in a cluster, look up its current node.
async fn relocate_vm_node(
    api: &mut ApiClient,
    auth: &AuthCreds,
    resource: ResourceKind,
    vmid: u32,
    tty: &Tty,
) -> Option<String> {
    let want_type = resource_api_segment(resource)?;
    let resp = api
        .request_interactive(
            "GET",
            "/api2/json/cluster/resources?type=vm",
            &auth.headers(false),
            "",
            tty,
        )
        .await
        .ok()?;
    let data = parse_pve_json(&resp).ok()?;
    for item in data.as_array()? {
        let same_id = item.get("vmid").and_then(|v| v.as_u64()) == Some(vmid as u64);
        let same_kind = item.get("type").and_then(|v| v.as_str()) == Some(want_type);
        if same_id && same_kind {
            return item.get("node").and_then(|v| v.as_str()).map(String::from);
        }
    }
    None
}

/// Unified Proxmox machine session: handles failover, HA node relocation,
/// stopped-VM startup, hardware console auto-detection (`Auto`), and opens
/// either `noVNC` or native `termproxy`.
#[allow(clippy::too_many_arguments)]
async fn run_machine(
    target: &ProxmoxTarget,
    tty: &Tty,
    remote: &Arc<Remote>,
    input: &flume::Receiver<Input>,
    screen_tx: &flume::Sender<Vec<u8>>,
    keys_rx: &flume::Receiver<Vec<u8>>,
    resize_rx: &flume::Receiver<GridSize>,
    last_size: &mut GridSize,
) -> Result<()> {
    tty.info(&tr!(
        "Connecting to {}:{} (Proxmox — {})…",
        target.host,
        target.port,
        target.label()
    ));
    let mut api = tokio::select! {
        r = open_interactive_client(target, tty) => r?,
        _ = crate::remote::until_closed(input) => return Ok(()),
    };
    let (auth, mut newly_typed) = tokio::select! {
        r = authenticate_interactive(target, &mut api, tty) => r?,
        _ = crate::remote::until_closed(input) => return Ok(()),
    };

    let mut node = target.node.trim().to_string();
    if node.is_empty() {
        bail!("{}", tr!("Proxmox node name is required"));
    }

    // 1. Check live VM/LXC status, relocate if migrated in cluster, and offer to start if stopped.
    if let (Some(seg), Some(vmid)) = (resource_api_segment(target.resource), target.vmid) {
        let status_path = |n: &str| format!("/api2/json/nodes/{}/{seg}/{vmid}/status/current", url_encode(n));
        let mut resp = api
            .request_interactive("GET", &status_path(&node), &auth.headers(false), "", tty)
            .await?;
        if resp.status == 401
            && matches!(target.auth, ProxmoxAuth::ApiToken)
            && newly_typed.is_none()
            && let Some(id) = &target.keychain_id
        {
            crate::keychain::forget(id);
        }
        if resp.status == 401 {
            parse_pve_json(&resp)?;
        }
        if (resp.status == 500 || resp.status == 404)
            && let Some(new_node) = relocate_vm_node(&mut api, &auth, target.resource, vmid, tty).await
            && new_node != node
        {
            tty.info(&tr!(
                "VM {vmid} moved to node “{new_node}”; connecting there…",
                vmid = vmid,
                new_node = new_node
            ));
            node = new_node;
            resp = api
                .request_interactive("GET", &status_path(&node), &auth.headers(false), "", tty)
                .await?;
        }
        if (200..300).contains(&resp.status)
            && let Ok(data) = parse_pve_json(&resp)
        {
            if let (Some(id), Some(secret)) = (&target.keychain_id, newly_typed.take()) {
                crate::keychain::set(id, &secret);
            }
            let status = data.get("status").and_then(|v| v.as_str()).unwrap_or("");
            if status == "stopped" || status == "paused" {
                let action = if status == "paused" {
                    PowerAction::Resume
                } else {
                    PowerAction::Start
                };
                let should_start = if target.auto_start {
                    tty.info(&tr!("“{}” is stopped; starting it automatically…", target.label()));
                    true
                } else {
                    let prompt = tr!("“{}” is stopped. Start it now? (y/N) ", target.label());
                    let ans = tokio::select! {
                        r = tty.read_line(&prompt, true) => r?,
                        _ = crate::remote::until_closed(input) => return Ok(()),
                    };
                    let a = ans.trim().to_ascii_lowercase();
                    matches!(a.as_str(), "y" | "yes" | "s" | "si" | "sí")
                };
                if !should_start {
                    bail!("{}", tr!("The machine is stopped."));
                }
                let start_path = format!(
                    "/api2/json/nodes/{}/{seg}/{vmid}/status/{}",
                    url_encode(&node),
                    action.api_segment()
                );
                let sresp = api
                    .request_interactive("POST", &start_path, &auth.headers(true), "", tty)
                    .await?;
                parse_pve_json(&sresp)?;
                tty.info(tr!("Waiting for the machine to start…"));
                let deadline = std::time::Instant::now() + Duration::from_secs(45);
                loop {
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                        _ = crate::remote::until_closed(input) => return Ok(()),
                    }
                    let poll = api
                        .request_interactive("GET", &status_path(&node), &auth.headers(false), "", tty)
                        .await?;
                    if let Ok(d) = parse_pve_json(&poll)
                        && d.get("status").and_then(|v| v.as_str()) == Some("running")
                    {
                        break;
                    }
                    if std::time::Instant::now() >= deadline {
                        bail!("{}", tr!("Timed out waiting for the machine to start."));
                    }
                }
            }
        }
    }

    // 2. Resolve console format (auto-detecting video/serial hardware when `Auto`).
    let mut allow_serial_fallback = false;
    let resolved = match target.console {
        ConsoleKind::Novnc => ResolvedConsole::Novnc,
        ConsoleKind::Terminal => ResolvedConsole::Terminal,
        ConsoleKind::Auto => match (resource_api_segment(target.resource), target.vmid) {
            (None, _) => ResolvedConsole::Terminal, // Node shell
            (Some(seg), Some(vmid)) => {
                let cfg_path = format!("/api2/json/nodes/{}/{seg}/{vmid}/config", url_encode(&node));
                let cfg_resp = api
                    .request_interactive("GET", &cfg_path, &auth.headers(false), "", tty)
                    .await?;
                if (200..300).contains(&cfg_resp.status)
                    && let Ok(cfg) = parse_pve_json(&cfg_resp)
                {
                    let probe = match target.resource {
                        ResourceKind::Qemu => analyze_qemu_config(&cfg),
                        ResourceKind::Lxc => analyze_lxc_config(&cfg),
                        ResourceKind::Node => probe_for_node(),
                    };
                    if !probe.compatible {
                        bail!(
                            "{}",
                            tr!(
                                "This machine has no compatible console ({detail}).",
                                detail = probe.detail
                            )
                        );
                    }
                    let chosen = probe.primary.unwrap_or(ResolvedConsole::Novnc);
                    tty.info(&tr!("Console: {} ({})", probe.tag.badge(), probe.detail));
                    chosen
                } else if target.resource == ResourceKind::Lxc {
                    ResolvedConsole::Terminal
                } else {
                    // Missing VM.Audit permission on /config: try noVNC first, fall back to serial if rejected.
                    allow_serial_fallback = true;
                    ResolvedConsole::Novnc
                }
            }
            _ => bail!("{}", tr!("VMID is required")),
        },
    };

    // 3. Request proxy ticket (with automatic fallback to serial termproxy if Auto lacked VM.Audit).
    let (mut active_console, pt) = {
        let (proxy_path, proxy_body) = proxy_endpoint(target.resource, &node, target.vmid, resolved)?;
        let resp = api
            .request_interactive("POST", &proxy_path, &auth.headers(true), proxy_body, tty)
            .await?;
        if resp.status == 401
            && matches!(target.auth, ProxmoxAuth::ApiToken)
            && newly_typed.is_none()
            && let Some(id) = &target.keychain_id
        {
            crate::keychain::forget(id);
        }
        match parse_pve_json(&resp) {
            Ok(data) => {
                if let (Some(id), Some(secret)) = (&target.keychain_id, newly_typed.take()) {
                    crate::keychain::set(id, &secret);
                }
                (resolved, parse_proxy_ticket(&data)?)
            }
            Err(first_err) if allow_serial_fallback && resolved == ResolvedConsole::Novnc => {
                tty.info(tr!("noVNC unavailable; switching automatically to serial terminal…"));
                let (tp_path, tp_body) =
                    proxy_endpoint(target.resource, &node, target.vmid, ResolvedConsole::Terminal)?;
                let resp2 = api
                    .request_interactive("POST", &tp_path, &auth.headers(true), tp_body, tty)
                    .await?;
                let data2 = parse_pve_json(&resp2).map_err(|_| first_err)?;
                if let (Some(id), Some(secret)) = (&target.keychain_id, newly_typed.take()) {
                    crate::keychain::set(id, &secret);
                }
                (ResolvedConsole::Terminal, parse_proxy_ticket(&data2)?)
            }
            Err(e) => return Err(e),
        }
    };

    let ws_path = ws_endpoint(target.resource, &node, target.vmid, &pt.port, &pt.ticket)?;
    let ws_tls = open_verified_tls(target.gateway.as_ref(), &api.host, api.port, &target.user, tty).await?;
    let ws = WsConn::connect(ws_tls, &ws_path, &api.hh, &auth.headers(false), Some("binary")).await?;
    match active_console {
        ResolvedConsole::Novnc => {
            let vnc_password = pt.password.or(Some(pt.ticket));
            let byte_stream = ws_into_byte_stream(ws);
            crate::vnc_client::run_rfb_stream(byte_stream, vnc_password, &target.vnc_options, tty, remote, input).await
        }
        ResolvedConsole::Terminal => {
            // Avoid accidentally triggering `active_console` mut warning while keeping match clean.
            active_console = ResolvedConsole::Terminal;
            let _ = active_console;
            run_termproxy_ws(ws, &pt, screen_tx, keys_rx, resize_rx, last_size, &remote.link).await
        }
    }
}

async fn run_termproxy_ws<S: AsyncRead + AsyncWrite + Unpin>(
    mut ws: WsConn<S>,
    pt: &ProxyTicket,
    screen_tx: &flume::Sender<Vec<u8>>,
    keys_rx: &flume::Receiver<Vec<u8>>,
    resize_rx: &flume::Receiver<GridSize>,
    last_size: &mut GridSize,
    link: &crate::session::Link,
) -> Result<()> {
    // Proxmox termproxy initial authentication frame: "<user>:<ticket>\n".
    let hello = format!("{}:{}\n", pt.user, pt.ticket);
    ws.write_binary(hello.as_bytes()).await?;

    // Wait for server "OK" acknowledgement.
    let ack = tokio::time::timeout(Duration::from_secs(10), ws.read_msg())
        .await
        .map_err(|_| anyhow!("Proxmox terminal handshake timed out"))??;
    match ack {
        Some(WsMsg::Binary(b) | WsMsg::Text(b)) if b.starts_with(b"OK") => {
            crate::session::set_link(link, crate::session::LINK_UP);
            if b.len() > 2 {
                let _ = screen_tx.send_async(b[2..].to_vec()).await;
            }
        }
        Some(WsMsg::Binary(b) | WsMsg::Text(b)) => {
            bail!(
                "Proxmox terminal rejected ticket: {}",
                String::from_utf8_lossy(&b).trim()
            );
        }
        None => bail!("Proxmox terminal closed during handshake"),
    }

    // Drain any pending resize and announce initial terminal size.
    while let Ok(sz) = resize_rx.try_recv() {
        *last_size = sz;
    }
    let resize_msg = format!("1:{}:{}:", last_size.cols, last_size.rows);
    ws.write_binary(resize_msg.as_bytes()).await?;

    let mut keepalive = tokio::time::interval(Duration::from_secs(30));
    keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    keepalive.tick().await; // consume immediate tick

    loop {
        tokio::select! {
            msg = ws.read_msg() => {
                match msg? {
                    Some(WsMsg::Binary(data) | WsMsg::Text(data)) => {
                        if !data.is_empty() && screen_tx.send_async(data).await.is_err() {
                            ws.write_close().await;
                            return Ok(());
                        }
                    }
                    None => return Ok(()),
                }
            }
            keys = keys_rx.recv_async() => {
                let Ok(bytes) = keys else {
                    ws.write_close().await;
                    return Ok(());
                };
                if bytes.is_empty() {
                    continue;
                }
                let mut frame = Vec::with_capacity(bytes.len() + 16);
                let _ = write!(frame, "0:{}:", bytes.len());
                frame.extend_from_slice(&bytes);
                ws.write_binary(&frame).await?;
            }
            sz = resize_rx.recv_async() => {
                let Ok(mut sz) = sz else { break };
                while let Ok(newer) = resize_rx.try_recv() {
                    sz = newer;
                }
                *last_size = sz;
                let msg = format!("1:{}:{}:", sz.cols, sz.rows);
                ws.write_binary(msg.as_bytes()).await?;
            }
            _ = keepalive.tick() => {
                ws.write_binary(b"2").await?;
            }
        }
    }
    Ok(())
}

// ---- Non-interactive API helpers (Dashboard, Editor, Power Actions) ---------

async fn connect_non_interactive_client(
    host: &str,
    port: u16,
    fallback_hosts: &[String],
    auth: ProxmoxAuth,
    user: &str,
    secret: &str,
    gateway: Option<&crate::gateway::Gateway>,
) -> std::result::Result<(ApiClient, AuthCreds), ListError> {
    let hosts = candidate_hosts(host, fallback_hosts);
    let user = user.trim();
    if hosts.is_empty() {
        return Err(ListError::Other(tr!("Host is required").into()));
    }
    if user.is_empty() || secret.is_empty() {
        return Err(ListError::Other(tr!("User and password/token are required").into()));
    }

    let mut last_err: Option<ListError> = None;
    let mut chosen: Option<ApiClient> = None;
    for h in hosts {
        match connect_tls(gateway, &h, port, user, None).await {
            Ok((stream, obs)) => {
                // Certificate errors never silently fall back to another host.
                verify_tofu_non_interactive(gateway, &h, port, &obs)?;
                let mut client = ApiClient::new(h, port, user.to_string(), gateway.cloned());
                client.conn = Some((stream, Vec::with_capacity(2048)));
                chosen = Some(client);
                break;
            }
            Err(e) => last_err = Some(ListError::Other(format!("{e:#}"))),
        }
    }
    let mut api = chosen.ok_or_else(|| last_err.unwrap_or_else(|| ListError::Other(tr!("Host is required").into())))?;

    let creds = match auth {
        ProxmoxAuth::ApiToken => AuthCreds::ApiToken {
            header: format!("PVEAPIToken={user}={secret}"),
        },
        ProxmoxAuth::Password => {
            let username = if user.contains('@') {
                user.to_string()
            } else {
                format!("{user}@pam")
            };
            let body = format!("username={}&password={}", url_encode(&username), url_encode(secret));
            let resp = api
                .request_non_interactive("POST", "/api2/json/access/ticket", &[], &body)
                .await?;
            let data = parse_pve_json(&resp).map_err(|e| ListError::Other(format!("{e:#}")))?;
            if data.get("NeedTFA").is_some_and(json_is_truthy) {
                return Err(ListError::Other(
                    tr!("This account requires 2FA; use an API token to load the VM list, or enter node & VMID manually.")
                        .into(),
                ));
            }
            let ticket = data
                .get("ticket")
                .and_then(|v| v.as_str())
                .ok_or_else(|| ListError::Other("Proxmox login missing ticket".into()))?;
            let csrf = data
                .get("CSRFPreventionToken")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            AuthCreds::Ticket {
                cookie: format!("PVEAuthCookie={ticket}"),
                csrf,
            }
        }
    };
    Ok((api, creds))
}

/// Discover topology (standalone vs multi-node cluster), all nodes/VMs/LXCs,
/// live status/CPU/RAM, and auto-detected video/console hardware (`vga`,
/// `serial0`, LXC `cmode`) over reusable HTTP/1.1 Keep-Alive connections.
#[allow(clippy::too_many_arguments)]
pub async fn discover_cluster(
    host: &str,
    port: u16,
    fallback_hosts: &[String],
    auth: ProxmoxAuth,
    user: &str,
    secret: &str,
    gateway: Option<&crate::gateway::Gateway>,
    probe_configs: bool,
) -> std::result::Result<ClusterSnapshot, ListError> {
    let (mut api, creds) =
        connect_non_interactive_client(host, port, fallback_hosts, auth, user, secret, gateway).await?;

    // 1. Detect cluster vs standalone topology via `/cluster/status` (with `/nodes` fallback).
    let mut topology: Option<ClusterTopology> = None;
    if let Ok(resp) = api
        .request_non_interactive("GET", "/api2/json/cluster/status", &creds.headers(false), "")
        .await
        && (200..300).contains(&resp.status)
        && let Ok(data) = parse_pve_json(&resp)
    {
        topology = parse_cluster_status(&data);
    }

    // 2. Fetch `/nodes` for per-node CPU/RAM metrics (and fallback topology if `/cluster/status` was 403).
    let mut out: Vec<ProxmoxResource> = Vec::new();
    let mut node_list: Vec<ClusterNode> = Vec::new();
    {
        let resp = api
            .request_non_interactive("GET", "/api2/json/nodes", &creds.headers(false), "")
            .await?;
        let data = parse_pve_json(&resp).map_err(|e| ListError::Other(format!("{e:#}")))?;
        if let Some(arr) = data.as_array() {
            for item in arr {
                if let Some(node) = item.get("node").and_then(|v| v.as_str()) {
                    let status = item.get("status").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let online = status == "online";
                    let cpu = item.get("cpu").and_then(|v| v.as_f64()).map(|c| c as f32);
                    let mem = item.get("mem").and_then(|v| v.as_u64());
                    let maxmem = item.get("maxmem").and_then(|v| v.as_u64());
                    node_list.push(ClusterNode {
                        name: node.to_string(),
                        ip: None,
                        online,
                        cpu,
                        mem,
                        maxmem,
                    });
                    out.push(ProxmoxResource {
                        node: node.to_string(),
                        resource: ResourceKind::Node,
                        vmid: None,
                        name: node.to_string(),
                        status,
                        template: false,
                        cpu,
                        mem,
                        maxmem,
                        probe: probe_for_node(),
                    });
                }
            }
        }
    }

    // Merge CPU/RAM from `/nodes` into `/cluster/status` topology, or build fallback topology.
    let topology = match topology {
        Some(ClusterTopology::Cluster {
            name,
            quorate,
            mut nodes,
        }) => {
            for n in &mut nodes {
                if let Some(m) = node_list.iter().find(|x| x.name == n.name) {
                    n.cpu = m.cpu;
                    n.mem = m.mem;
                    n.maxmem = m.maxmem;
                    n.online = n.online || m.online;
                }
            }
            ClusterTopology::Cluster { name, quorate, nodes }
        }
        Some(standalone) => standalone,
        None => {
            node_list.sort_by(|a, b| a.name.cmp(&b.name));
            if node_list.len() > 1 {
                ClusterTopology::Cluster {
                    name: None,
                    quorate: None,
                    nodes: node_list.clone(),
                }
            } else if let Some(only) = node_list.first() {
                ClusterTopology::Standalone {
                    node: only.name.clone(),
                    online: only.online,
                }
            } else {
                ClusterTopology::Standalone {
                    node: api.host.clone(),
                    online: true,
                }
            }
        }
    };

    // Extract discovered cluster node IPs as failover candidates (excluding primary host).
    let mut learned_fallbacks: Vec<String> = Vec::new();
    if let ClusterTopology::Cluster { nodes, .. } = &topology {
        for n in nodes {
            if let Some(ip) = &n.ip
                && !ip.eq_ignore_ascii_case(host.trim())
                && !learned_fallbacks.iter().any(|x| x.eq_ignore_ascii_case(ip))
            {
                learned_fallbacks.push(ip.clone());
            }
        }
    }

    // 3. List all VMs and LXC containers via `/cluster/resources?type=vm` (fallback: per-node endpoints).
    let parse_vm_item = |item: &serde_json::Value,
                         fallback_node: Option<&str>,
                         fallback_kind: Option<ResourceKind>|
     -> Option<ProxmoxResource> {
        let node = item.get("node").and_then(|v| v.as_str()).or(fallback_node)?;
        let vmid = item.get("vmid").and_then(|v| v.as_u64()).map(|n| n as u32)?;
        let kind = match item.get("type").and_then(|v| v.as_str()) {
            Some("qemu") => ResourceKind::Qemu,
            Some("lxc") => ResourceKind::Lxc,
            _ => fallback_kind?,
        };
        let name = item
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(String::from)
            .unwrap_or_else(|| format!("{} {vmid}", kind.short()));
        let status = item.get("status").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let template = item.get("template").is_some_and(json_is_truthy);
        let cpu = item.get("cpu").and_then(|v| v.as_f64()).map(|c| c as f32);
        let mem = item.get("mem").and_then(|v| v.as_u64());
        let maxmem = item.get("maxmem").and_then(|v| v.as_u64());
        Some(ProxmoxResource {
            node: node.to_string(),
            resource: kind,
            vmid: Some(vmid),
            name,
            status,
            template,
            cpu,
            mem,
            maxmem,
            probe: fallback_probe_without_config(kind, template),
        })
    };

    let cluster_ok = match api
        .request_non_interactive("GET", "/api2/json/cluster/resources?type=vm", &creds.headers(false), "")
        .await
    {
        Ok(resp) if (200..300).contains(&resp.status) => {
            if let Ok(data) = parse_pve_json(&resp)
                && let Some(arr) = data.as_array()
            {
                for item in arr {
                    if let Some(res) = parse_vm_item(item, None, None) {
                        out.push(res);
                    }
                }
                true
            } else {
                false
            }
        }
        _ => false,
    };

    if !cluster_ok {
        for n in &node_list {
            if !n.online {
                continue;
            }
            for (kind, seg) in [(ResourceKind::Qemu, "qemu"), (ResourceKind::Lxc, "lxc")] {
                let path = format!("/api2/json/nodes/{}/{seg}", url_encode(&n.name));
                if let Ok(resp) = api
                    .request_non_interactive("GET", &path, &creds.headers(false), "")
                    .await
                    && let Ok(data) = parse_pve_json(&resp)
                    && let Some(arr) = data.as_array()
                {
                    for item in arr {
                        if let Some(res) = parse_vm_item(item, Some(&n.name), Some(kind)) {
                            out.push(res);
                        }
                    }
                }
            }
        }
    }

    // 4. Probe `/config` over Keep-Alive for non-template QEMU/LXC resources to detect video/serial compatibility.
    if probe_configs {
        for r in &mut out {
            if r.template {
                continue;
            }
            let Some(seg) = resource_api_segment(r.resource) else {
                continue;
            };
            let Some(vmid) = r.vmid else {
                continue;
            };
            // Skip probing guests on nodes known to be offline (would hang/500).
            if let ClusterTopology::Cluster { nodes, .. } = &topology
                && nodes.iter().any(|n| n.name == r.node && !n.online)
            {
                continue;
            }
            let path = format!("/api2/json/nodes/{}/{seg}/{vmid}/config", url_encode(&r.node));
            if let Ok(resp) = api
                .request_non_interactive("GET", &path, &creds.headers(false), "")
                .await
            {
                if resp.status == 403 {
                    // Token lacks VM.Audit — stop probing further configs to save roundtrips.
                    break;
                }
                if (200..300).contains(&resp.status)
                    && let Ok(cfg) = parse_pve_json(&resp)
                {
                    r.probe = match r.resource {
                        ResourceKind::Qemu => analyze_qemu_config(&cfg),
                        ResourceKind::Lxc => analyze_lxc_config(&cfg),
                        ResourceKind::Node => probe_for_node(),
                    };
                    if r.probe.tag == VideoTag::Template {
                        r.template = true;
                    }
                }
            }
        }
    }

    out.sort_by(|a, b| {
        a.node
            .cmp(&b.node)
            .then_with(|| a.resource.cmp(&b.resource))
            .then_with(|| a.vmid.cmp(&b.vmid))
    });
    Ok(ClusterSnapshot {
        topology,
        resources: out,
        active_host: api.host,
        fallback_hosts: learned_fallbacks,
    })
}

/// Trigger a power action (`Start`, `Shutdown`, `Reboot`, `Stop`, `Resume`) on a VM or LXC.
#[allow(clippy::too_many_arguments)]
pub async fn power_action(
    host: &str,
    port: u16,
    fallback_hosts: &[String],
    auth: ProxmoxAuth,
    user: &str,
    secret: &str,
    gateway: Option<&crate::gateway::Gateway>,
    resource: ResourceKind,
    node: &str,
    vmid: u32,
    action: PowerAction,
) -> std::result::Result<String, ListError> {
    let seg = resource_api_segment(resource)
        .ok_or_else(|| ListError::Other(tr!("Power actions apply only to VMs and containers.").into()))?;
    let (mut api, creds) =
        connect_non_interactive_client(host, port, fallback_hosts, auth, user, secret, gateway).await?;
    let path = format!(
        "/api2/json/nodes/{}/{seg}/{vmid}/status/{}",
        url_encode(node),
        action.api_segment()
    );
    let resp = api
        .request_non_interactive("POST", &path, &creds.headers(true), "")
        .await?;
    let data = parse_pve_json(&resp).map_err(|e| ListError::Other(format!("{e:#}")))?;
    Ok(data.as_str().unwrap_or("").to_string())
}

/// Poll a VM/LXC until `status == "running"` (or timeout), returning `Ok(())` once ready.
#[allow(clippy::too_many_arguments)]
pub async fn wait_until_running(
    host: &str,
    port: u16,
    fallback_hosts: &[String],
    auth: ProxmoxAuth,
    user: &str,
    secret: &str,
    gateway: Option<&crate::gateway::Gateway>,
    resource: ResourceKind,
    node: &str,
    vmid: u32,
    timeout: Duration,
) -> std::result::Result<(), ListError> {
    let seg = resource_api_segment(resource)
        .ok_or_else(|| ListError::Other(tr!("Power actions apply only to VMs and containers.").into()))?;
    let (mut api, creds) =
        connect_non_interactive_client(host, port, fallback_hosts, auth, user, secret, gateway).await?;
    let path = format!("/api2/json/nodes/{}/{seg}/{vmid}/status/current", url_encode(node));
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let resp = api
            .request_non_interactive("GET", &path, &creds.headers(false), "")
            .await?;
        let data = parse_pve_json(&resp).map_err(|e| ListError::Other(format!("{e:#}")))?;
        if data.get("status").and_then(|v| v.as_str()) == Some("running") {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            return Err(ListError::Other(
                tr!("Timed out waiting for the machine to start.").into(),
            ));
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_encoding_and_endpoints() {
        assert_eq!(url_encode("PVEVNC:a+b/c=d"), "PVEVNC%3Aa%2Bb%2Fc%3Dd");
        assert_eq!(
            proxy_endpoint(ResourceKind::Qemu, "pve1", Some(100), ResolvedConsole::Novnc).unwrap(),
            (
                "/api2/json/nodes/pve1/qemu/100/vncproxy".into(),
                "websocket=1&generate-password=1"
            )
        );
        assert_eq!(
            proxy_endpoint(ResourceKind::Lxc, "pve1", Some(105), ResolvedConsole::Novnc).unwrap(),
            ("/api2/json/nodes/pve1/lxc/105/vncproxy".into(), "websocket=1")
        );
        assert_eq!(
            proxy_endpoint(ResourceKind::Node, "pve1", None, ResolvedConsole::Novnc).unwrap(),
            ("/api2/json/nodes/pve1/vncshell".into(), "websocket=1")
        );
        assert_eq!(
            proxy_endpoint(ResourceKind::Lxc, "pve1", Some(105), ResolvedConsole::Terminal).unwrap(),
            ("/api2/json/nodes/pve1/lxc/105/termproxy".into(), "")
        );
        assert_eq!(
            ws_endpoint(ResourceKind::Qemu, "pve1", Some(100), "5900", "PVEVNC:a+b=").unwrap(),
            "/api2/json/nodes/pve1/qemu/100/vncwebsocket?port=5900&vncticket=PVEVNC%3Aa%2Bb%3D"
        );
    }

    #[test]
    fn video_and_console_auto_detection() {
        // Default QEMU (no vga field) -> noVNC
        let p = analyze_qemu_config(&serde_json::json!({ "memory": 2048 }));
        assert!(p.compatible);
        assert_eq!(p.primary, Some(ResolvedConsole::Novnc));
        assert_eq!(p.secondary, None);
        assert_eq!(p.tag, VideoTag::Novnc);

        // Cloud-Init hybrid (virtio + serial0) -> noVNC primary, Terminal secondary
        let p = analyze_qemu_config(&serde_json::json!({ "vga": "virtio,memory=64", "serial0": "socket" }));
        assert!(p.compatible);
        assert_eq!(p.primary, Some(ResolvedConsole::Novnc));
        assert_eq!(p.secondary, Some(ResolvedConsole::Terminal));
        assert_eq!(p.tag, VideoTag::NovncAndSerial);

        // Serial-only VM -> Terminal only
        let p = analyze_qemu_config(&serde_json::json!({ "vga": "serial0", "serial0": "socket" }));
        assert!(p.compatible);
        assert_eq!(p.primary, Some(ResolvedConsole::Terminal));
        assert_eq!(p.secondary, None);
        assert_eq!(p.tag, VideoTag::Serial);

        // Headless vga:none + serial0 -> Terminal
        let p = analyze_qemu_config(&serde_json::json!({ "vga": "none", "serial0": "socket" }));
        assert!(p.compatible);
        assert_eq!(p.primary, Some(ResolvedConsole::Terminal));
        assert_eq!(p.tag, VideoTag::SerialHeadless);

        // GPU passthrough (vga:none, no serial0) -> incompatible
        let p = analyze_qemu_config(&serde_json::json!({ "vga": "none" }));
        assert!(!p.compatible);
        assert_eq!(p.primary, None);
        assert_eq!(p.tag, VideoTag::NoConsole);

        // QXL / SPICE -> noVNC (QXL)
        let p = analyze_qemu_config(&serde_json::json!({ "vga": "qxl,memory=32" }));
        assert!(p.compatible);
        assert_eq!(p.primary, Some(ResolvedConsole::Novnc));
        assert_eq!(p.tag, VideoTag::NovncQxl);

        // VM template -> incompatible
        let p = analyze_qemu_config(&serde_json::json!({ "template": 1, "vga": "std" }));
        assert!(!p.compatible);
        assert_eq!(p.tag, VideoTag::Template);

        // LXC container -> Terminal primary, noVNC secondary
        let p = analyze_lxc_config(&serde_json::json!({ "cmode": "tty", "ostype": "debian" }));
        assert!(p.compatible);
        assert_eq!(p.primary, Some(ResolvedConsole::Terminal));
        assert_eq!(p.secondary, Some(ResolvedConsole::Novnc));
        assert_eq!(p.tag, VideoTag::LxcTerminal);

        // LXC template -> incompatible
        let p = analyze_lxc_config(&serde_json::json!({ "template": 1 }));
        assert!(!p.compatible);
        assert_eq!(p.tag, VideoTag::Template);
    }

    #[test]
    fn topology_cluster_vs_standalone() {
        let standalone = parse_cluster_status(&serde_json::json!([
            { "type": "node", "name": "pve", "online": 1, "ip": "192.168.1.10" }
        ]))
        .unwrap();
        assert!(!standalone.is_cluster());
        assert_eq!(
            standalone,
            ClusterTopology::Standalone {
                node: "pve".into(),
                online: true,
            }
        );

        let cluster = parse_cluster_status(&serde_json::json!([
            { "type": "cluster", "name": "homelab", "quorate": 1, "nodes": 2 },
            { "type": "node", "name": "pve2", "online": 0, "ip": "10.0.0.12" },
            { "type": "node", "name": "pve1", "online": 1, "ip": "10.0.0.11" },
        ]))
        .unwrap();
        assert!(cluster.is_cluster());
        match cluster {
            ClusterTopology::Cluster { name, quorate, nodes } => {
                assert_eq!(name.as_deref(), Some("homelab"));
                assert_eq!(quorate, Some(true));
                assert_eq!(nodes.len(), 2);
                assert_eq!(nodes[0].name, "pve1");
                assert!(nodes[0].online);
                assert_eq!(nodes[1].name, "pve2");
                assert!(!nodes[1].online);
            }
            _ => panic!("expected cluster"),
        }
    }

    #[test]
    fn http_keepalive_reuses_single_stream() {
        runtime().block_on(async {
            let (mut client, mut server) = tokio::io::duplex(8192);
            let srv = tokio::spawn(async move {
                let mut tmp = [0u8; 1024];
                let _ = server.read(&mut tmp).await.unwrap();
                let r1 = b"HTTP/1.1 200 OK\r\nContent-Length: 13\r\nConnection: keep-alive\r\n\r\n{\"data\":\"ok\"}";
                server.write_all(r1).await.unwrap();
                let _ = server.read(&mut tmp).await.unwrap();
                let r2 = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: keep-alive\r\n\r\nE\r\n{\"data\":\"two\"}\r\n0\r\n\r\n";
                server.write_all(r2).await.unwrap();
            });
            let mut buf = Vec::new();
            let resp1 = http_request_keepalive(&mut client, &mut buf, "GET", "/1", "h:8006", &[], "", true)
                .await
                .unwrap();
            assert!(resp1.keep_alive);
            assert_eq!(parse_pve_json(&resp1).unwrap(), serde_json::json!("ok"));

            let resp2 = http_request_keepalive(&mut client, &mut buf, "GET", "/2", "h:8006", &[], "", true)
                .await
                .unwrap();
            assert!(resp2.keep_alive);
            assert_eq!(parse_pve_json(&resp2).unwrap(), serde_json::json!("two"));
            srv.await.unwrap();
        });
    }

    #[test]
    fn tofu_known_hosts_pinning_and_mismatch() {
        let dir = std::env::temp_dir().join(format!("rusty-pvekh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("proxmox_known_hosts");
        remember_key(&path, "pve.local:8006", "aa:bb", false).unwrap();
        // Same key succeeds.
        remember_key(&path, "pve.local:8006", "aa:bb", false).unwrap();
        // Different key fails without overwrite.
        assert!(remember_key(&path, "pve.local:8006", "cc:dd", false).is_err());
        // Overwrite succeeds when user explicitly re-trusts.
        remember_key(&path, "pve.local:8006", "cc:dd", true).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(lookup_known(&text, "pve.local:8006").as_deref(), Some("cc:dd"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Minimal RFC 6455 test server helper (accepts one WebSocket client).
    async fn accept_ws(
        mut stream: tokio::net::TcpStream,
    ) -> (String, HashMap<String, String>, WsConn<tokio::net::TcpStream>) {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 2048];
        let head_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            let n = stream.read(&mut tmp).await.unwrap();
            assert!(n > 0);
            buf.extend_from_slice(&tmp[..n]);
        };
        let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
        let leftover = buf[head_end + 4..].to_vec();
        let mut lines = head.split("\r\n");
        let req_line = lines.next().unwrap().to_string();
        let mut headers = HashMap::new();
        for l in lines {
            if let Some((k, v)) = l.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        let key = headers.get("sec-websocket-key").unwrap();
        let accept = ws_accept_value(key);
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\nSec-WebSocket-Protocol: binary\r\n\r\n"
        );
        stream.write_all(resp.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
        (req_line, headers, WsConn { stream, buf: leftover })
    }

    /// Send an unmasked server WebSocket binary frame (RFC 6455).
    async fn server_send_ws_bin(stream: &mut tokio::net::TcpStream, payload: &[u8]) {
        let mut frame = Vec::with_capacity(payload.len() + 10);
        frame.push(0x82);
        if payload.len() < 126 {
            frame.push(payload.len() as u8);
        } else if payload.len() <= 0xffff {
            frame.push(126);
            frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        } else {
            frame.push(127);
            frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
        frame.extend_from_slice(payload);
        stream.write_all(&frame).await.unwrap();
        stream.flush().await.unwrap();
    }

    #[test]
    fn termproxy_websocket_e2e() {
        runtime().block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();

            let server = tokio::spawn(async move {
                let (sock, _) = listener.accept().await.unwrap();
                let (req_line, headers, mut ws) = accept_ws(sock).await;
                assert!(req_line.contains("/api2/json/nodes/pve/lxc/101/vncwebsocket"));
                assert_eq!(
                    headers.get("authorization").map(String::as_str),
                    Some("PVEAPIToken=root@pam!t=sec")
                );
                // Client sends "<user>:<ticket>\n".
                let Some(WsMsg::Binary(hello)) = ws.read_msg().await.unwrap() else {
                    panic!("expected hello frame");
                };
                assert_eq!(hello, b"root@pam:TICKET123\n");
                server_send_ws_bin(&mut ws.stream, b"OKWelcome to LXC\r\n").await;

                // Expect initial resize "1:100:30:".
                let Some(WsMsg::Binary(r)) = ws.read_msg().await.unwrap() else {
                    panic!("expected resize frame");
                };
                assert_eq!(r, b"1:100:30:");

                // Expect typed input "0:4:ls\r\n" -> echo back.
                let Some(WsMsg::Binary(inp)) = ws.read_msg().await.unwrap() else {
                    panic!("expected input frame");
                };
                assert_eq!(inp, b"0:3:ls\r");
                server_send_ws_bin(&mut ws.stream, b"file1.txt\r\n").await;
                tokio::time::sleep(Duration::from_millis(50)).await;
            });

            let sock = tokio::net::TcpStream::connect(addr).await.unwrap();
            let ws = WsConn::connect(
                sock,
                "/api2/json/nodes/pve/lxc/101/vncwebsocket?port=5900&vncticket=TICKET123",
                &addr.to_string(),
                &[("Authorization", "PVEAPIToken=root@pam!t=sec")],
                Some("binary"),
            )
            .await
            .unwrap();

            let (screen_tx, screen_rx) = flume::bounded(32);
            let (keys_tx, keys_rx) = flume::unbounded();
            let (_rtx, resize_rx) = flume::unbounded();
            let link = crate::session::Link::default();
            let pt = ProxyTicket {
                port: "5900".into(),
                ticket: "TICKET123".into(),
                password: None,
                user: "root@pam".into(),
            };
            let mut size = GridSize { cols: 100, rows: 30 };

            let client = tokio::spawn(async move {
                run_termproxy_ws(ws, &pt, &screen_tx, &keys_rx, &resize_rx, &mut size, &link)
                    .await
                    .unwrap();
            });

            let first = screen_rx.recv_async().await.unwrap();
            assert_eq!(first, b"Welcome to LXC\r\n");
            keys_tx.send(b"ls\r".to_vec()).unwrap();
            let second = screen_rx.recv_async().await.unwrap();
            assert_eq!(second, b"file1.txt\r\n");
            drop(keys_tx);

            server.await.unwrap();
            client.await.unwrap();
        });
    }

    #[test]
    fn novnc_websocket_to_real_vnc_server_and_paced_typing() {
        use rustvncserver::VncServer;
        use rustvncserver::server::ServerEvent;
        runtime().block_on(async {
            // 1. Start a real localhost VNC server (no password, like QEMU socket behind proxy).
            let vnc_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let vnc_port = vnc_listener.local_addr().unwrap().port();
            drop(vnc_listener);
            let (vnc_srv, mut vnc_events) = VncServer::new(64, 48, "pve-vm".into(), None);
            let mut rgba = vec![0u8; 64 * 48 * 4];
            for px in rgba.as_chunks_mut::<4>().0 {
                px.copy_from_slice(&[10, 20, 30, 255]);
            }
            let vnc_srv = Arc::new(vnc_srv);
            vnc_srv.framebuffer().update_cropped(&rgba, 0, 0, 64, 48).await.unwrap();
            let vnc_srv_c = vnc_srv.clone();
            tokio::spawn(async move {
                let _ = vnc_srv_c.listen(vnc_port).await;
            });
            tokio::time::sleep(Duration::from_millis(120)).await;

            // 2. Start a WebSocket-to-TCP proxy mimicking Proxmox `vncwebsocket`.
            let ws_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let ws_addr = ws_listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (sock, _) = ws_listener.accept().await.unwrap();
                let (_req, _hdrs, mut ws) = accept_ws(sock).await;
                let mut vnc_tcp = tokio::net::TcpStream::connect(("127.0.0.1", vnc_port)).await.unwrap();
                let mut buf = [0u8; 32 * 1024];
                loop {
                    tokio::select! {
                        msg = ws.read_msg() => match msg {
                            Ok(Some(WsMsg::Binary(d) | WsMsg::Text(d))) => {
                                if vnc_tcp.write_all(&d).await.is_err() { break; }
                            }
                            _ => break,
                        },
                        n = vnc_tcp.read(&mut buf) => match n {
                            Ok(0) | Err(_) => break,
                            Ok(n) => server_send_ws_bin(&mut ws.stream, &buf[..n]).await,
                        }
                    }
                }
            });

            // 3. Connect through our WebSocket adapter + shared `vnc_client::run_rfb_stream`.
            let sock = tokio::net::TcpStream::connect(ws_addr).await.unwrap();
            let ws = WsConn::connect(
                sock,
                "/api2/json/nodes/pve/qemu/100/vncwebsocket?port=5900&vncticket=T",
                &ws_addr.to_string(),
                &[],
                Some("binary"),
            )
            .await
            .unwrap();
            let stream = ws_into_byte_stream(ws);
            let (ui_tx, _ui_rx) = flume::unbounded();
            let (remote, input) = Remote::new(ui_tx);
            let (stx, _srx) = flume::unbounded();
            let (_ktx, krx) = flume::unbounded();
            let tty = Tty::new(stx, krx);
            let remote_c = remote.clone();
            let rfb_task = tokio::spawn(async move {
                crate::vnc_client::run_rfb_stream(
                    stream,
                    None,
                    &crate::vnc_client::VncOptions::default(),
                    &tty,
                    &remote_c,
                    &input,
                )
                .await
            });

            // Wait for framebuffer active.
            let start = std::time::Instant::now();
            while !remote.is_active() {
                assert!(
                    start.elapsed() < Duration::from_secs(5),
                    "noVNC framebuffer never activated"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert_eq!(remote.screen.lock().unwrap().width, 64);

            // Send paced multi-line clipboard paste (`\r\n` normalized to single Enter).
            remote.input.send(Input::TypeText("ab\r\nc".into())).unwrap();

            let mut keys_down = Vec::new();
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while keys_down.len() < 4 && std::time::Instant::now() < deadline {
                if let Ok(Some(ServerEvent::KeyPress { key, down, .. })) =
                    tokio::time::timeout(Duration::from_millis(200), vnc_events.recv()).await
                    && down
                {
                    keys_down.push(key);
                }
            }
            assert_eq!(keys_down, vec![b'a' as u32, b'b' as u32, 0xff0d, b'c' as u32]);
            let _ = remote.input.send(Input::Close);
            let _ = tokio::time::timeout(Duration::from_secs(2), rfb_task).await;
        });
    }
}
