//! SSH sessions with russh: agent / key / password / keyboard-interactive auth,
//! known_hosts checking, ProxyJump. Prompts (passwords, host-key confirmation)
//! are shown inside the terminal itself.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use anyhow::{Context as _, Result, anyhow, bail};
use russh::client::{self, AuthResult, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{ChannelMsg, Disconnect};

use crate::profiles::Launch;
use crate::session::{GridSize, Resizer, Session};
use crate::ssh_config::{SshConfig, expand_tilde};

pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .thread_name("cefiro-terminal-ssh")
            .build()
            .expect("tokio runtime")
    })
}

/// Which authentication methods to try.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthMethod {
    /// Agent, then keys, then keyboard-interactive, then password.
    #[default]
    Auto,
    Agent,
    Key,
    Password,
}

impl AuthMethod {
    pub const ALL: [AuthMethod; 4] = [
        AuthMethod::Auto,
        AuthMethod::Agent,
        AuthMethod::Key,
        AuthMethod::Password,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AuthMethod::Auto => tr!("Auto"),
            AuthMethod::Agent => "ssh-agent",
            AuthMethod::Key => tr!("Key"),
            AuthMethod::Password => tr!("Password"),
        }
    }
}

/// What to do with a host key that is not in known_hosts yet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HostKeyPolicy {
    /// Show the fingerprint and ask (like OpenSSH).
    #[default]
    Ask,
    /// Save new keys without asking; a changed key is still refused.
    AcceptNew,
    /// Only hosts already in known_hosts.
    Strict,
}

impl HostKeyPolicy {
    pub const ALL: [HostKeyPolicy; 3] = [HostKeyPolicy::Ask, HostKeyPolicy::AcceptNew, HostKeyPolicy::Strict];
    pub fn label(self) -> &'static str {
        match self {
            HostKeyPolicy::Ask => tr!("Ask"),
            HostKeyPolicy::AcceptNew => tr!("Accept new ones"),
            HostKeyPolicy::Strict => tr!("Known ones only"),
        }
    }
}

/// Connection settings of an SSH profile.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SshOptions {
    /// Seconds between keepalives; 0 = off.
    pub keepalive_secs: u32,
    /// Give up connecting after this many seconds.
    pub connect_timeout_secs: u32,
    /// Reconnect on its own when an established session drops.
    pub auto_reconnect: bool,
    /// zlib compression, for slow links.
    pub compression: bool,
    /// Offer only the chosen key files, not every key in the agent.
    pub identities_only: bool,
    pub host_key: HostKeyPolicy,
    /// Also allow SHA-1 key exchange and MACs and CBC ciphers (old devices).
    pub legacy_algorithms: bool,
    /// Variables sent to the server (it must accept them with AcceptEnv).
    pub env: BTreeMap<String, String>,
    /// TERM given to the server; empty = xterm-256color.
    pub term: String,
    /// The SFTP panel of this connection.
    pub sftp: crate::sftp_panel::SftpOptions,
}

impl Default for SshOptions {
    fn default() -> Self {
        Self {
            keepalive_secs: 30,
            connect_timeout_secs: 15,
            auto_reconnect: false,
            compression: false,
            identities_only: false,
            host_key: HostKeyPolicy::Ask,
            legacy_algorithms: false,
            env: BTreeMap::new(),
            term: String::new(),
            sftp: Default::default(),
        }
    }
}

impl SshOptions {
    pub fn term_name(&self) -> &str {
        let t = self.term.trim();
        if t.is_empty() { "xterm-256color" } else { t }
    }
}

pub const KEEPALIVES: [u32; 6] = [0, 15, 30, 60, 120, 300];
pub const CONNECT_TIMEOUTS: [u32; 5] = [5, 10, 15, 30, 60];
pub const TERM_NAMES: [&str; 5] = ["xterm-256color", "xterm", "vt100", "vt220", "linux"];

/// Where to connect. `alias` is the ~/.ssh/config Host name (or profile name).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SshTarget {
    pub alias: Option<String>,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub identity_files: Vec<PathBuf>,
    pub proxy_jump: Option<String>,
    #[serde(default)]
    pub auth: AuthMethod,
    /// Profile id under which the password is kept in the Keychain.
    #[serde(default)]
    pub keychain_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forwards: Vec<crate::forward::Forward>,
    #[serde(default)]
    pub agent_forward: bool,
    #[serde(default)]
    pub x11: bool,
    #[serde(default)]
    pub proxy: crate::proxy::Proxy,
    /// Optional remote shell or command to run instead of the server's default login shell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    #[serde(default)]
    pub options: SshOptions,
    /// Where the connection leaves from (see `gateway.rs`); `None` = from the Mac.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway: Option<crate::gateway::Gateway>,
}

impl SshTarget {
    /// Resolve "alias", "user@host" or "user@host:port" against ~/.ssh/config.
    pub fn resolve(spec: &str, cfg: &SshConfig) -> Self {
        let (user, rest) = match spec.split_once('@') {
            Some((u, r)) => (Some(u.to_string()), r),
            None => (None, spec),
        };
        let (name, port) = split_host_port(rest);
        let r = cfg.resolve(name);
        let is_alias = cfg.hosts().iter().any(|h| h == name);
        SshTarget {
            alias: is_alias.then(|| name.to_string()),
            host: r.hostname.unwrap_or_else(|| name.to_string()),
            port: port.or(r.port).unwrap_or(22),
            user: user
                .or(r.user)
                .or_else(|| std::env::var("USER").ok())
                .unwrap_or_else(|| "root".into()),
            identity_files: r.identity_files,
            proxy_jump: r.proxy_jump,
            auth: AuthMethod::Auto,
            keychain_id: None,
            forwards: r.forwards,
            agent_forward: r.forward_agent.unwrap_or(false),
            x11: r.forward_x11.unwrap_or(false),
            proxy: match r.proxy_command {
                Some(c) => crate::proxy::Proxy {
                    kind: crate::proxy::ProxyKind::Command,
                    value: c,
                },
                None => Default::default(),
            },
            shell: None,
            options: SshOptions::default(),
            gateway: None,
        }
    }

    pub fn label(&self) -> String {
        self.alias
            .clone()
            .unwrap_or_else(|| format!("{}@{}", self.user, self.host))
    }

    /// The hops the connection itself adds before the target, after its
    /// gateway's: its ProxyJump hosts or, with no gateway (which replaces
    /// it), its proxy. A proxy's credentials are left out.
    pub fn own_hops(&self) -> Vec<String> {
        let jumps: Vec<String> = self
            .proxy_jump
            .iter()
            .flat_map(|j| j.split(','))
            .map(str::trim)
            .filter(|h| !h.is_empty())
            .map(str::to_string)
            .collect();
        if !jumps.is_empty() || self.gateway.is_some() {
            return jumps;
        }
        use crate::proxy::ProxyKind;
        match self.proxy.kind {
            ProxyKind::None => Vec::new(),
            ProxyKind::Command => vec!["ProxyCommand".into()],
            kind => {
                let addr = self.proxy.value.rsplit('@').next().unwrap_or_default().trim();
                vec![if addr.is_empty() {
                    kind.label().to_string()
                } else {
                    format!("{} {addr}", kind.label())
                }]
            }
        }
    }
}

/// Split "host", "host:port", "[v6]", "[v6]:port" or a bare IPv6 address.
/// A bare IPv6 address has several colons and never carries a port.
fn split_host_port(rest: &str) -> (&str, Option<u16>) {
    if let Some(inner) = rest.strip_prefix('[')
        && let Some((host, tail)) = inner.split_once(']')
    {
        let port = tail.strip_prefix(':').and_then(|p| p.parse().ok());
        return (host, port);
    }
    if rest.matches(':').count() > 1 {
        return (rest, None);
    }
    match rest.rsplit_once(':') {
        Some((h, p)) if p.parse::<u16>().is_ok() => (h, p.parse().ok()),
        _ => (rest, None),
    }
}

// ---- in-terminal I/O for prompts --------------------------------------------

#[derive(Clone)]
pub(crate) enum Screen {
    Strong(flume::Sender<Vec<u8>>),
    /// Held by the russh handler, so a kept-alive connection doesn't keep
    /// the tab open after the shell exits.
    Weak(flume::WeakSender<Vec<u8>>),
}

#[derive(Clone)]
pub(crate) struct Tty {
    screen: Screen,
    pub(crate) keys: flume::Receiver<Vec<u8>>,
    pub(crate) secret_prompt: Arc<std::sync::atomic::AtomicBool>,
}

impl Tty {
    pub(crate) fn new(screen: flume::Sender<Vec<u8>>, keys: flume::Receiver<Vec<u8>>) -> Tty {
        Tty {
            screen: Screen::Strong(screen),
            keys,
            secret_prompt: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    /// Send raw bytes to the screen; false once the tab is gone.
    pub(crate) fn send(&self, bytes: Vec<u8>) -> bool {
        match &self.screen {
            Screen::Strong(tx) => tx.send(bytes).is_ok(),
            Screen::Weak(w) => w.upgrade().is_some_and(|tx| tx.send(bytes).is_ok()),
        }
    }

    /// Wait while the terminal is behind on output, so a fast producer (say,
    /// `cat` of a huge file) is slowed by SSH flow control instead of piling
    /// up in memory.
    pub(crate) async fn wait_room(&self) {
        const MAX_QUEUED_CHUNKS: usize = 256;
        loop {
            let tx = match &self.screen {
                Screen::Strong(tx) => tx.clone(),
                Screen::Weak(w) => match w.upgrade() {
                    Some(tx) => tx,
                    None => return,
                },
            };
            if tx.is_disconnected() || tx.len() < MAX_QUEUED_CHUNKS {
                return;
            }
            drop(tx);
            tokio::time::sleep(std::time::Duration::from_millis(4)).await;
        }
    }

    fn weak(&self) -> Tty {
        let screen = match &self.screen {
            Screen::Strong(tx) => Screen::Weak(tx.downgrade()),
            Screen::Weak(w) => Screen::Weak(w.clone()),
        };
        Tty {
            screen,
            keys: self.keys.clone(),
            secret_prompt: self.secret_prompt.clone(),
        }
    }

    pub(crate) fn print(&self, s: &str) {
        self.send(s.replace('\n', "\r\n").into_bytes());
    }

    pub(crate) fn info(&self, s: &str) {
        self.print(&format!("\x1b[2m{s}\x1b[0m\n"));
    }

    pub(crate) fn error(&self, s: &str) {
        self.print(&format!("\x1b[31m{s}\x1b[0m\n"));
    }

    /// True once the owning tab has been closed.
    pub(crate) fn is_closed(&self) -> bool {
        self.keys.is_disconnected()
    }

    /// Read a line typed by the user. Ctrl-C / Ctrl-D cancel.
    pub(crate) async fn read_line(&self, prompt: &str, echo: bool) -> Result<String> {
        struct SecretGuard(Option<Arc<std::sync::atomic::AtomicBool>>);
        impl Drop for SecretGuard {
            fn drop(&mut self) {
                if let Some(f) = &self.0 {
                    f.store(false, std::sync::atomic::Ordering::Relaxed);
                }
            }
        }
        let guard = if !echo {
            self.secret_prompt.store(true, std::sync::atomic::Ordering::Relaxed);
            SecretGuard(Some(self.secret_prompt.clone()))
        } else {
            SecretGuard(None)
        };
        self.print(prompt);
        let mut line = String::new();
        loop {
            let bytes = self.keys.recv_async().await.map_err(|_| anyhow!("cancelado"))?;
            // Escape sequences (arrows...) are ignored as a whole.
            if bytes.first() == Some(&0x1b) {
                continue;
            }
            for c in String::from_utf8_lossy(&bytes).chars() {
                match c {
                    '\r' | '\n' => {
                        drop(guard);
                        self.print("\n");
                        return Ok(line);
                    }
                    '\x03' | '\x04' => {
                        drop(guard);
                        self.print("^C\n");
                        bail!("cancelado");
                    }
                    '\x7f' | '\x08' => {
                        if line.pop().is_some() && echo {
                            self.print("\x08 \x08");
                        }
                    }
                    c if c.is_control() => {}
                    c => {
                        line.push(c);
                        if echo {
                            self.print(&c.to_string());
                        }
                    }
                }
            }
        }
    }
}

// ---- russh client handler ----------------------------------------------------

pub struct Client {
    host: String,
    port: u16,
    tty: Tty,
    /// Forwards, agent and X11: only on the final host, not on jump hosts.
    extras: Option<Arc<Extras>>,
    /// Lets the connect timeout stand still while the user answers a prompt.
    user_wait: Arc<UserWait>,
    host_key: HostKeyPolicy,
    /// The gateway's own known_hosts; `None` = `~/.ssh/known_hosts`.
    known_hosts: Option<PathBuf>,
}

/// Tracks whether the handshake is blocked on the user (host-key question),
/// so that time is not charged against the connect timeout.
#[derive(Default)]
pub(crate) struct UserWait {
    active: std::sync::atomic::AtomicBool,
    touched: std::sync::atomic::AtomicBool,
}

pub(crate) struct UserWaitGuard(Arc<UserWait>);

impl UserWaitGuard {
    pub(crate) fn new(w: &Arc<UserWait>) -> Self {
        use std::sync::atomic::Ordering::SeqCst;
        w.active.store(true, SeqCst);
        w.touched.store(true, SeqCst);
        Self(w.clone())
    }
}

impl Drop for UserWaitGuard {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering::SeqCst;
        self.0.active.store(false, SeqCst);
        self.0.touched.store(true, SeqCst);
    }
}

/// `tokio::time::timeout`, except the clock restarts whenever the user was
/// being asked something during the window. `None` means it timed out.
pub(crate) async fn timeout_excluding_prompts<F: std::future::Future>(
    limit: std::time::Duration,
    wait: &UserWait,
    fut: F,
) -> Option<F::Output> {
    use std::sync::atomic::Ordering::SeqCst;
    tokio::pin!(fut);
    loop {
        match tokio::time::timeout(limit, &mut fut).await {
            Ok(v) => return Some(v),
            Err(_) => {
                let touched = wait.touched.swap(false, SeqCst);
                if !touched && !wait.active.load(SeqCst) {
                    return None;
                }
            }
        }
    }
}

pub struct Extras {
    pub forwards: Arc<crate::forward::Forwards>,
    pub agent: bool,
    pub x11: Option<crate::x11::Display>,
}

/// Strip control/escape characters from untrusted server banners and prompts.
pub(crate) fn sanitize_server_text(s: &str) -> String {
    s.chars()
        .filter(|&c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
        .collect()
}

/// Check if a public key is explicitly listed as `@revoked` in `path`.
fn is_revoked_key(path: &std::path::Path, key: &russh::keys::PublicKey) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let target_fp = key.fingerprint(HashAlg::Sha256);
    text.lines().any(|l| {
        let mut f = l.split_whitespace();
        if f.next() != Some("@revoked") {
            return false;
        }
        let _patterns = f.next();
        let _alg = f.next();
        f.next()
            .and_then(|b64| russh::keys::parse_public_key_base64(b64).ok())
            .is_some_and(|k| k.fingerprint(HashAlg::Sha256) == target_fp)
    })
}

/// CA keys from `@cert-authority` lines in `path` that apply to this host.
fn cert_authorities(path: &std::path::Path, host: &str, port: u16) -> Vec<russh::keys::PublicKey> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let names: Vec<String> = if port == 22 {
        vec![host.to_string(), format!("[{host}]:{port}")]
    } else {
        vec![format!("[{host}]:{port}")]
    };
    text.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            if f.next()? != "@cert-authority" {
                return None;
            }
            let patterns = f.next()?;
            let _alg = f.next()?;
            let b64 = f.next()?;
            let mut matched = false;
            for p in patterns.split(',') {
                if let Some(neg) = p.strip_prefix('!') {
                    if names.iter().any(|n| crate::ssh_config::glob_match(neg, n)) {
                        return None;
                    }
                } else if names.iter().any(|n| crate::ssh_config::glob_match(p, n)) {
                    matched = true;
                }
            }
            matched
                .then(|| russh::keys::parse_public_key_base64(b64).ok())
                .flatten()
        })
        .collect()
}

impl Client {
    /// The known_hosts file that holds this host's key.
    fn known_hosts_file(&self) -> Result<PathBuf, String> {
        match &self.known_hosts {
            Some(p) => Ok(p.clone()),
            None => dirs::home_dir()
                .map(|h| h.join(".ssh/known_hosts"))
                .ok_or_else(|| tr!("couldn't find the HOME folder").to_string()),
        }
    }

    /// A certificate signed by a trusted CA, valid now, for this host.
    fn check_certificate(&self, cert: &russh::keys::Certificate) -> Result<(), String> {
        let kh_file = self.known_hosts_file()?;
        let host_key = russh::keys::PublicKey::from(cert.public_key().clone());
        let ca_key = russh::keys::PublicKey::from(cert.signature_key().clone());
        if is_revoked_key(&kh_file, &host_key) || is_revoked_key(&kh_file, &ca_key) {
            return Err(tr!("key or CA revoked in known_hosts").into());
        }
        if !cert.critical_options().is_empty() {
            return Err(tr!("the certificate has unsupported critical options").into());
        }
        let cas = cert_authorities(&kh_file, &self.host, self.port);
        if cas.is_empty() {
            return Err(tr!("no @cert-authority in known_hosts covers this host").into());
        }
        if cert.cert_type() != russh::keys::ssh_key::certificate::CertType::Host {
            return Err(tr!("not a host certificate").into());
        }
        let fps: Vec<_> = cas.iter().map(|k| k.fingerprint(HashAlg::Sha256)).collect();
        cert.validate(fps.iter())
            .map_err(|e| tr!("invalid certificate: {e}", e = e))?;
        let principals = cert.valid_principals();
        if !principals.is_empty() && !principals.iter().any(|p| p == &self.host) {
            return Err(tr!("the certificate isn't for “{}”", self.host));
        }
        Ok(())
    }
}

impl client::Handler for Client {
    type Error = anyhow::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let plain;
        let key = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key,
            PublicKeyOrCertificate::Certificate(cert) => match self.check_certificate(cert) {
                Ok(()) => {
                    self.tty.info(&tr!(
                        "Valid host certificate (signed by {}).",
                        cert.signature_key().fingerprint(HashAlg::Sha256)
                    ));
                    return Ok(true);
                }
                Err(why) => {
                    // Like OpenSSH: fall back to the plain host key.
                    self.tty.info(&tr!("Host certificate not accepted: {why}.", why = why));
                    plain = russh::keys::PublicKey::from(cert.public_key().clone());
                    &plain
                }
            },
        };
        let file = self.known_hosts_file();
        let file = file.as_deref().map_err(|e| anyhow!("{e}"))?;
        match russh::keys::check_known_hosts_path(&self.host, self.port, key, file) {
            Ok(true) => Ok(true),
            Ok(false) if self.host_key == HostKeyPolicy::Strict => {
                self.tty.error(&tr!(
                    "'{}' isn't in known_hosts and the connection only accepts known keys. Connection refused.",
                    self.host
                ));
                Ok(false)
            }
            Ok(false) if self.host_key == HostKeyPolicy::AcceptNew => {
                let fp = key.fingerprint(HashAlg::Sha256);
                match russh::keys::known_hosts::learn_known_hosts_path(&self.host, self.port, key, file) {
                    Ok(()) => self.tty.info(&tr!(
                        "'{}' added to known_hosts ({} {fp}).",
                        self.host,
                        key.algorithm().as_str(),
                        fp = fp
                    )),
                    Err(e) => self.tty.error(&tr!("Couldn't save to known_hosts: {e}", e = e)),
                }
                Ok(true)
            }
            Ok(false) => {
                let fp = key.fingerprint(HashAlg::Sha256);
                self.tty.print(&tr!(
                    "The authenticity of '{}' can't be established.\n{} key fingerprint is {}.\n",
                    self.host,
                    key.algorithm().as_str(),
                    fp
                ));
                let _waiting = UserWaitGuard::new(&self.user_wait);
                loop {
                    let a = self
                        .tty
                        .read_line(tr!("Are you sure you want to continue connecting (yes/no)? "), true)
                        .await?;
                    match a.trim().to_ascii_lowercase().as_str() {
                        "yes" | "y" | "si" | "sí" => {
                            if let Err(e) =
                                russh::keys::known_hosts::learn_known_hosts_path(&self.host, self.port, key, file)
                            {
                                self.tty.error(&tr!("Couldn't save to known_hosts: {e}", e = e));
                            } else {
                                self.tty.info(&tr!("'{}' added to known_hosts.", self.host));
                            }
                            return Ok(true);
                        }
                        "no" | "n" => return Ok(false),
                        _ => {}
                    }
                }
            }
            Err(russh::keys::Error::KeyChanged { line }) => {
                self.tty.error(&tr!("WARNING! THE HOST KEY HAS CHANGED (known_hosts line {line}).\nSomeone could be intercepting the connection. Connection refused.", line = line));
                Ok(false)
            }
            Err(e) => {
                self.tty.error(&tr!("Error reading known_hosts: {e}", e = e));
                Ok(false)
            }
        }
    }

    async fn auth_banner(&mut self, banner: &str, _s: &mut client::Session) -> Result<(), Self::Error> {
        self.tty.print(&sanitize_server_text(banner));
        Ok(())
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<client::Msg>,
        connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _s: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let target = self
            .extras
            .as_ref()
            .and_then(|e| e.forwards.remote_target(connected_address, connected_port));
        let Some((host, port)) = target else {
            reply
                .reject(russh::ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        };
        reply.accept().await;
        tokio::spawn(async move {
            if let Ok(t) = tokio::net::TcpStream::connect((host.as_str(), port)).await {
                crate::forward::pipe(t, channel.into_stream()).await;
            }
        });
        Ok(())
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        channel: russh::Channel<client::Msg>,
        reply: client::ChannelOpenHandle,
        _s: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let sock = std::env::var("SSH_AUTH_SOCK")
            .ok()
            .filter(|_| self.extras.as_ref().is_some_and(|e| e.agent));
        let Some(sock) = sock else {
            reply
                .reject(russh::ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        };
        reply.accept().await;
        tokio::spawn(async move {
            if let Ok(agent) = tokio::net::UnixStream::connect(sock).await {
                crate::forward::pipe(agent, channel.into_stream()).await;
            }
        });
        Ok(())
    }

    async fn server_channel_open_x11(
        &mut self,
        channel: russh::Channel<client::Msg>,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _s: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let Some(display) = self.extras.as_ref().and_then(|e| e.x11.clone()) else {
            reply
                .reject(russh::ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        };
        reply.accept().await;
        let tty = self.tty.clone();
        tokio::spawn(async move {
            if let Err(e) = x11_bridge(&display, channel).await {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    tty.error(&tr!("X11: connection refused ({e}).", e = e));
                } else {
                    tty.error(&tr!(
                        "X11: couldn't open the local X server ({e}). Is XQuartz running?",
                        e = e
                    ));
                }
            }
        });
        Ok(())
    }
}

async fn x11_bridge(display: &crate::x11::Display, channel: russh::Channel<client::Msg>) -> std::io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    // The remote side only knows a throwaway cookie: check it and swap in the
    // real one before anything reaches the local X server.
    let mut remote = channel.into_stream();
    let bad = |e: String| std::io::Error::new(std::io::ErrorKind::PermissionDenied, e);
    let mut header = [0u8; crate::x11::SETUP_HEADER];
    remote.read_exact(&mut header).await?;
    let body_len = crate::x11::setup_body_len(&header).ok_or_else(|| bad(tr!("malformed X11 request").into()))?;
    let mut body = vec![0u8; body_len];
    remote.read_exact(&mut body).await?;
    let setup = display.rewrite_setup(&header, &body).map_err(bad)?;
    match &display.socket {
        crate::x11::Socket::Unix(p) => {
            let mut s = tokio::net::UnixStream::connect(p).await?;
            s.write_all(&setup).await?;
            crate::forward::pipe(s, remote).await;
        }
        crate::x11::Socket::Tcp(h, port) => {
            let mut s = tokio::net::TcpStream::connect((h.as_str(), *port)).await?;
            s.write_all(&setup).await?;
            crate::forward::pipe(s, remote).await;
        }
    }
    Ok(())
}

pub type SshHandle = Arc<Handle<Client>>;

/// The tab's current connection, shared with SFTP; empty while disconnected.
pub type HandleSlot = Arc<std::sync::Mutex<Option<SshHandle>>>;

/// Client settings; host certificates are requested only when known_hosts
/// trusts a CA for this host.
fn client_config(target: &SshTarget) -> Arc<client::Config> {
    let mut preferred = russh::Preferred::default();
    let kh_path = target
        .gateway
        .as_ref()
        .map(|g| g.known_hosts_path())
        .or_else(|| dirs::home_dir().map(|h| h.join(".ssh/known_hosts")));
    if kh_path
        .as_deref()
        .is_some_and(|p| !cert_authorities(p, &target.host, target.port).is_empty())
    {
        preferred.host_key_certificates = std::borrow::Cow::Owned(vec![
            russh::keys::Algorithm::Ed25519,
            russh::keys::Algorithm::Ecdsa {
                curve: russh::keys::EcdsaCurve::NistP256,
            },
            russh::keys::Algorithm::Rsa {
                hash: Some(HashAlg::Sha512),
            },
            russh::keys::Algorithm::Rsa {
                hash: Some(HashAlg::Sha256),
            },
        ]);
    }
    let o = &target.options;
    if o.compression {
        preferred.compression = std::borrow::Cow::Borrowed(&[
            russh::compression::ZLIB_LEGACY,
            russh::compression::ZLIB,
            russh::compression::NONE,
        ]);
    }
    if o.legacy_algorithms {
        let mut kex = preferred.kex.to_vec();
        kex.extend([
            russh::kex::ECDH_SHA2_NISTP256,
            russh::kex::ECDH_SHA2_NISTP384,
            russh::kex::ECDH_SHA2_NISTP521,
            russh::kex::DH_G14_SHA1,
            russh::kex::DH_GEX_SHA1,
            russh::kex::DH_G1_SHA1,
        ]);
        preferred.kex = std::borrow::Cow::Owned(kex);
        let mut cipher = preferred.cipher.to_vec();
        cipher.extend([
            russh::cipher::AES_128_GCM,
            russh::cipher::AES_256_CBC,
            russh::cipher::AES_192_CBC,
            russh::cipher::AES_128_CBC,
        ]);
        preferred.cipher = std::borrow::Cow::Owned(cipher);
        let mut mac = preferred.mac.to_vec();
        mac.extend([russh::mac::HMAC_SHA1_ETM, russh::mac::HMAC_SHA1]);
        preferred.mac = std::borrow::Cow::Owned(mac);
    }
    Arc::new(client::Config {
        inactivity_timeout: None,
        keepalive_interval: (o.keepalive_secs > 0).then(|| std::time::Duration::from_secs(u64::from(o.keepalive_secs))),
        keepalive_max: 4,
        preferred,
        ..Default::default()
    })
}

type ConnectFut<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<(Handle<Client>, Vec<Handle<Client>>)>> + Send + 'a>>;

/// Connect (through ProxyJump if configured) and authenticate.
/// Returns the target handle alongside any jump-host handles that must stay alive.
fn connect_and_auth<'a>(
    target: &'a SshTarget,
    tty: &'a Tty,
    depth: usize,
    extras: Option<Arc<Extras>>,
) -> ConnectFut<'a> {
    Box::pin(async move {
        if depth > 8 {
            bail!("{}", tr!("too many ProxyJump hops"));
        }
        let user_wait = Arc::new(UserWait::default());
        let handler = Client {
            host: target.host.clone(),
            port: target.port,
            tty: tty.weak(),
            extras,
            user_wait: user_wait.clone(),
            host_key: target.options.host_key,
            known_hosts: target.gateway.as_ref().map(|g| g.known_hosts_path()),
        };
        let timeout = std::time::Duration::from_secs(u64::from(target.options.connect_timeout_secs.max(1)));
        let late = || anyhow!("{}", tr!("timed out connecting to {}:{}", target.host, target.port));
        let mut jumps = Vec::new();
        let mut handle = if let Some(jump) = &target.proxy_jump {
            // "a,b,c" means a -> b -> c -> target: connect to the last hop
            // through the ones before it, which replace its own ProxyJump.
            let hops: Vec<&str> = jump.split(',').map(str::trim).filter(|h| !h.is_empty()).collect();
            let Some((last, earlier)) = hops.split_last() else {
                bail!("{}", tr!("empty ProxyJump"));
            };
            let cfg = tokio::task::spawn_blocking(SshConfig::load_default)
                .await
                .unwrap_or_default();
            let mut jt = SshTarget::resolve(last, &cfg);
            if !earlier.is_empty() {
                jt.proxy_jump = Some(earlier.join(","));
            }
            // Behind a gateway, the first hop goes through it too.
            jt.gateway = target.gateway.clone();
            // Jump hosts connect the same way as the target.
            jt.options = SshOptions {
                env: BTreeMap::new(),
                ..target.options.clone()
            };
            tty.info(&tr!("Jumping through {}…", jt.label()));
            let (jh, mut inner_jumps) = connect_and_auth(&jt, tty, depth + 1, None).await?;
            let ch = jh
                .channel_open_direct_tcpip(target.host.clone(), target.port as u32, "127.0.0.1", 0)
                .await
                .context(tr!("opening the ProxyJump tunnel"))?;
            let stream = ch.into_stream();
            jumps.push(jh);
            jumps.append(&mut inner_jumps);
            timeout_excluding_prompts(
                timeout,
                &user_wait,
                client::connect_stream(client_config(target), stream, handler),
            )
            .await
            .ok_or_else(late)??
        } else if let Some(gw) = &target.gateway {
            if target.proxy.kind != crate::proxy::ProxyKind::None {
                tty.info(tr!("The gateway replaces the connection's proxy."));
            }
            tty.info(&tr!("Going through the gateway “{}”…", gw.name));
            let stream = crate::gateway::connect_with_policy(
                gw,
                &target.host,
                target.port,
                &target.user,
                target.options.host_key,
                tty,
            )
            .await
            .map_err(|e| anyhow!("{e}"))?;
            timeout_excluding_prompts(
                timeout,
                &user_wait,
                client::connect_stream(client_config(target), stream, handler),
            )
            .await
            .ok_or_else(late)??
        } else if target.proxy.kind == crate::proxy::ProxyKind::None {
            timeout_excluding_prompts(
                timeout,
                &user_wait,
                client::connect(client_config(target), (target.host.as_str(), target.port), handler),
            )
            .await
            .ok_or_else(late)??
        } else {
            tty.info(&tr!("Using proxy {}…", target.proxy.kind.label()));
            let stream = tokio::time::timeout(
                timeout,
                crate::proxy::connect_logged(&target.proxy, &target.host, target.port, &target.user, {
                    let tty = tty.clone();
                    move |line| tty.error(&format!("ProxyCommand: {}", sanitize_server_text(&line)))
                }),
            )
            .await
            .map_err(|_| late())?
            .map_err(|e| anyhow!("{e}"))?;
            timeout_excluding_prompts(
                timeout,
                &user_wait,
                client::connect_stream(client_config(target), stream, handler),
            )
            .await
            .ok_or_else(late)??
        };
        authenticate(&mut handle, target, tty).await?;
        Ok((handle, jumps))
    })
}

/// A stream to `host:port` opened by an SSH server, as `ssh -J` does: the
/// way SSH gateways reach hosts for every protocol. `jump` is an alias,
/// `user@host[:port]` or a chain `a,b`; the jump connections stay open as
/// long as the stream.
pub(crate) async fn open_tunnel(
    jump: &str,
    host: &str,
    port: u16,
    host_key: HostKeyPolicy,
    via: Option<&crate::gateway::Gateway>,
    tty: &Tty,
) -> Result<Box<dyn crate::proxy::Stream>> {
    let hops: Vec<&str> = jump.split(',').map(str::trim).filter(|h| !h.is_empty()).collect();
    let Some((last, earlier)) = hops.split_last() else {
        bail!("{}", tr!("the gateway's SSH server is missing"));
    };
    let cfg = tokio::task::spawn_blocking(SshConfig::load_default)
        .await
        .unwrap_or_default();
    let mut jt = SshTarget::resolve(last, &cfg);
    if !earlier.is_empty() {
        jt.proxy_jump = Some(earlier.join(","));
    }
    jt.options.host_key = host_key;
    // A jump gateway that hangs from another gateway is reached through it.
    jt.gateway = via.cloned();
    tty.info(&tr!("Jumping through {}…", jt.label()));
    let (jh, hops) = connect_and_auth(&jt, tty, 1, None).await?;
    let ch = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        jh.channel_open_direct_tcpip(host.to_string(), u32::from(port), "127.0.0.1", 0),
    )
    .await
    .map_err(|_| {
        anyhow!(
            "{}",
            tr!(
                "timed out opening the tunnel to {host}:{port}",
                host = host,
                port = port
            )
        )
    })?
    .with_context(|| tr!("opening the tunnel to {host}:{port}", host = host, port = port))?;
    Ok(Box::new(Tunnel {
        stream: ch.into_stream(),
        _jumps: (jh, hops),
    }))
}

/// A direct-tcpip channel plus the SSH connections it rides on.
struct Tunnel {
    stream: russh::ChannelStream<client::Msg>,
    _jumps: (Handle<Client>, Vec<Handle<Client>>),
}

impl tokio::io::AsyncRead for Tunnel {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl tokio::io::AsyncWrite for Tunnel {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.stream).poll_write(cx, buf)
    }
    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_flush(cx)
    }
    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

async fn authenticate(handle: &mut Handle<Client>, target: &SshTarget, tty: &Tty) -> Result<()> {
    let user = target.user.clone();
    let rsa_hash = handle.best_supported_rsa_hash().await.ok().flatten().flatten();

    let m = target.auth;
    let use_agent = matches!(m, AuthMethod::Auto | AuthMethod::Agent);
    let use_keys = matches!(m, AuthMethod::Auto | AuthMethod::Key);
    let use_password = matches!(m, AuthMethod::Auto | AuthMethod::Password);
    // A saved password is tried once, silently, before asking. The Keychain
    // can block (it may show a dialog), so it is read off the async threads.
    let mut saved = crate::keychain::get_async(target.keychain_id.clone().filter(|_| use_password)).await;
    let remember = |pass: &str| {
        if let Some(id) = &target.keychain_id {
            crate::keychain::set(id, pass);
        }
    };

    // Servers count every rejected key against MaxAuthTries (6 by default),
    // so the keys configured for this host go first and the rest of the agent
    // is capped, leaving room for the key files and the password.
    const MAX_AGENT_TRIES: usize = 5;
    let config_name = target.alias.clone().unwrap_or_else(|| target.host.clone());
    let identities_only =
        tokio::task::spawn_blocking(move || SshConfig::load_default().resolve(&config_name).identities_only)
            .await
            .ok()
            .flatten()
            .unwrap_or(false)
            || target.options.identities_only;
    let configured: Vec<russh::keys::PublicKey> = if use_keys {
        target.identity_files.iter().filter_map(|p| public_half(p)).collect()
    } else {
        Vec::new()
    };
    let is_configured = |k: &russh::keys::PublicKey| configured.iter().any(|c| c.key_data() == k.key_data());
    // Keys the server already turned down through the agent.
    let mut rejected: Vec<russh::keys::PublicKey> = Vec::new();

    // 1. ssh-agent
    if use_agent
        && let Ok(mut agent) = russh::keys::agent::client::AgentClient::connect_env().await
        && let Ok(ids) = agent.request_identities().await
    {
        let mut keys: Vec<russh::keys::PublicKey> = ids
            .into_iter()
            .filter_map(|id| match id {
                russh::keys::agent::AgentIdentity::PublicKey { key, .. } => Some(key),
                _ => None,
            })
            .collect();
        if identities_only {
            keys.retain(|k| is_configured(k));
        }
        keys.sort_by_key(|k| !is_configured(k));
        let limit = if m == AuthMethod::Agent {
            keys.len()
        } else {
            MAX_AGENT_TRIES
        };
        for key in keys.into_iter().take(limit) {
            if let Ok(AuthResult::Success) = handle
                .authenticate_publickey_with(&user, key.clone(), rsa_hash, &mut agent)
                .await
            {
                return Ok(());
            }
            rejected.push(key);
        }
    }

    // 2. Key files (configured ones, else the usual defaults)
    let mut files = if use_keys {
        target.identity_files.clone()
    } else {
        Vec::new()
    };
    if files.is_empty() && use_keys {
        for name in ["id_ed25519", "id_ecdsa", "id_rsa"] {
            files.push(expand_tilde(&format!("~/.ssh/{name}")));
        }
    }
    for path in files.iter().filter(|p| p.exists()) {
        // Same key the agent already offered: no point asking for its passphrase.
        if let Some(public) = public_half(path)
            && rejected.iter().any(|r| r.key_data() == public.key_data())
        {
            continue;
        }
        let key = match russh::keys::load_secret_key(path, None) {
            Ok(k) => k,
            Err(russh::keys::Error::KeyIsEncrypted) => {
                let mut key = None;
                for _ in 0..3 {
                    let pass = tty
                        .read_line(&tr!("Passphrase for {}: ", path.display()), false)
                        .await?;
                    match russh::keys::load_secret_key(path, Some(&pass)) {
                        Ok(k) => {
                            key = Some(k);
                            break;
                        }
                        Err(_) => tty.error(tr!("Wrong passphrase.")),
                    }
                }
                match key {
                    Some(k) => k,
                    None => continue,
                }
            }
            Err(_) => continue,
        };
        let key = PrivateKeyWithHashAlg::new(Arc::new(key), rsa_hash);
        if let Ok(AuthResult::Success) = handle.authenticate_publickey(&user, key).await {
            return Ok(());
        }
    }

    if !use_password {
        bail!(
            "{}",
            tr!(
                "authentication failed for {user}@{} (method: {})",
                user = user,
                target.host,
                m.label()
            )
        );
    }

    // 3. Keyboard-interactive (covers most password + 2FA setups)
    if let Ok(mut resp) = handle.authenticate_keyboard_interactive_start(&user, None).await {
        let mut rounds = 0;
        // The answer to a lone hidden prompt is the password: keep it to save it.
        let mut typed: Option<String> = None;
        let mut used_saved = false;
        // Whether the server has already shown what it thought of the saved
        // password: a later failure (say, a wrong 2FA code) says nothing about it.
        let mut saved_judged = false;
        let mut password_prompt = String::new();
        loop {
            match resp {
                KeyboardInteractiveAuthResponse::Success => {
                    if let Some(p) = &typed {
                        remember(p);
                    }
                    return Ok(());
                }
                KeyboardInteractiveAuthResponse::Failure { .. } => {
                    if used_saved && !saved_judged {
                        // The saved password is stale.
                        if let Some(id) = &target.keychain_id {
                            crate::keychain::forget(id);
                        }
                        tty.error(tr!("The saved password is no longer valid."));
                    }
                    break;
                }
                KeyboardInteractiveAuthResponse::InfoRequest {
                    name,
                    instructions,
                    prompts,
                } => {
                    rounds += 1;
                    if rounds > 6 {
                        break;
                    }
                    if !name.is_empty() {
                        tty.print(&format!("{}\n", sanitize_server_text(&name)));
                    }
                    if !instructions.is_empty() {
                        tty.print(&format!("{}\n", sanitize_server_text(&instructions)));
                    }
                    let looks_like_password = prompts.len() == 1
                        && !prompts[0].echo
                        && (prompts[0].prompt.is_empty() || prompts[0].prompt.to_ascii_lowercase().contains("pass"));
                    let mut retyping = false;
                    if used_saved && !saved_judged {
                        saved_judged = true;
                        if looks_like_password && prompts[0].prompt == password_prompt {
                            // Asked for the password again: the saved one was wrong.
                            if let Some(id) = &target.keychain_id {
                                crate::keychain::forget(id);
                            }
                            tty.error(tr!("The saved password is no longer valid."));
                            retyping = true;
                        }
                    }
                    let mut answers = Vec::new();
                    if looks_like_password
                        && rounds == 1
                        && let Some(p) = saved.take()
                    {
                        used_saved = true;
                        password_prompt = prompts[0].prompt.clone();
                        answers.push(p);
                    }
                    if answers.is_empty() {
                        for p in prompts {
                            let label = if p.prompt.is_empty() {
                                format!("{user}@{} password: ", target.host)
                            } else {
                                sanitize_server_text(&p.prompt)
                            };
                            answers.push(tty.read_line(&label, p.echo).await?);
                        }
                        if (rounds == 1 || retyping) && looks_like_password {
                            typed = Some(answers[0].clone());
                        }
                    }
                    resp = handle.authenticate_keyboard_interactive_respond(answers).await?;
                }
            }
        }
    }

    // 4. Plain password
    if let Some(pass) = saved.take() {
        if let AuthResult::Success = handle.authenticate_password(&user, pass).await? {
            return Ok(());
        }
        if let Some(id) = &target.keychain_id {
            crate::keychain::forget(id);
        }
        tty.error(tr!("The saved password is no longer valid."));
    }
    for _ in 0..3 {
        let pass = tty
            .read_line(&format!("{user}@{}'s password: ", target.host), false)
            .await?;
        if let AuthResult::Success = handle.authenticate_password(&user, pass.clone()).await? {
            remember(&pass);
            return Ok(());
        }
        tty.error(tr!("Permission denied, please try again."));
    }
    bail!(
        "{}",
        tr!("authentication failed for {user}@{}", user = user, target.host)
    )
}

/// Public key of an identity file, from its `.pub` sibling (no passphrase needed).
fn public_half(private: &std::path::Path) -> Option<russh::keys::PublicKey> {
    let mut name = private.as_os_str().to_owned();
    name.push(".pub");
    russh::keys::load_public_key(PathBuf::from(name)).ok()
}

// ---- glue between the async SSH channel and the blocking Session I/O ----------

pub(crate) struct ChanReader {
    pub(crate) rx: flume::Receiver<Vec<u8>>,
    pub(crate) pending: Vec<u8>,
}

impl Read for ChanReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pending.is_empty() {
            match self.rx.recv() {
                Ok(v) => self.pending = v,
                Err(_) => return Ok(0),
            }
        }
        let n = buf.len().min(self.pending.len());
        buf[..n].copy_from_slice(&self.pending[..n]);
        self.pending.drain(..n);
        Ok(n)
    }
}

pub(crate) struct ChanWriter(pub(crate) flume::Sender<Vec<u8>>);

impl Write for ChanWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .send(buf.to_vec())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "closed"))?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct ChanResizer(flume::Sender<(GridSize, u16, u16)>);

impl Resizer for ChanResizer {
    fn resize(&self, size: GridSize, w: u16, h: u16) {
        let _ = self.0.send((size, w, h));
    }
}

/// Start an SSH session. Returns immediately; connection progress, prompts and
/// errors appear inside the terminal.
#[cfg(test)]
pub fn connect_session(target: SshTarget) -> Session {
    connect_session_with_snapshot(target, None)
}

/// Opens the connection, restoring a saved screen and scrollback first,
/// before anything the connection prints.
pub fn connect_session_with_snapshot(target: SshTarget, snapshot: Option<&[u8]>) -> Session {
    let (screen_tx, screen_rx) = flume::unbounded::<Vec<u8>>();
    let (keys_tx, keys_rx) = flume::unbounded::<Vec<u8>>();
    let (resize_tx, resize_rx) = flume::unbounded();
    let initial = GridSize { cols: 80, rows: 24 };
    let mut session = Session::from_streams_with_snapshot(
        initial,
        Box::new(ChanReader {
            rx: screen_rx,
            pending: Vec::new(),
        }),
        Box::new(ChanWriter(keys_tx)),
        Box::new(ChanResizer(resize_tx)),
        snapshot,
    );
    session.launch = Some(Launch::Ssh(target.clone()));
    let forwards = crate::forward::Forwards::new(&target.forwards);
    session.forwards = Some(forwards.clone());
    let handle_slot = session.ssh_handle.clone();
    let link = session.link.clone();
    let down = session.down.clone();
    let tty = Tty::new(screen_tx, keys_rx);
    session.secret_prompt = tty.secret_prompt.clone();

    runtime().spawn(async move {
        use crate::session::{DownInfo, DownWait, LINK_CONNECTING, LINK_DOWN, set_down, set_down_wait, set_link};
        loop {
            set_link(&link, LINK_CONNECTING);
            set_down(&down, None);
            tty.info(&tr!("Connecting to {}@{}:{}…", target.user, target.host, target.port));
            let result = run_shell(&target, &tty, &resize_rx, &handle_slot, &forwards, &link).await;
            if result.is_err() {
                // Failed after connecting: don't leave listeners or the
                // shared handle behind.
                forwards.stop_all();
            }
            *handle_slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
            let was_up = link.load(std::sync::atomic::Ordering::Relaxed) == crate::session::LINK_UP;
            let why = match result {
                Ok(End::Exited) | Ok(End::TabClosed) => break,
                Ok(End::Lost) => tr!("The connection was lost.").to_string(),
                Err(e) => format!("{e:#}"),
            };
            set_link(&link, LINK_DOWN);
            let auto = was_up && target.options.auto_reconnect;
            let wait = if auto { DownWait::AutoRetry } else { DownWait::Choice };
            set_down(&down, Some(DownInfo::new(&why, was_up, wait)));
            tty.error(&format!("\n{why}"));
            if auto {
                tty.info(crate::i18n::tr(crate::session::AUTO_RECONNECT_HINT));
                if crate::session::auto_reconnect_countdown(&tty.keys).await {
                    tty.print("\n");
                    continue;
                }
                set_down_wait(&down, DownWait::Choice);
            }
            tty.info(crate::i18n::tr(crate::session::RECONNECT_HINT));
            if crate::session::wait_reconnect_choice_async(&tty.keys).await {
                tty.print("\n");
                continue;
            }
            break;
        }
        // Dropping `tty` closes the screen stream -> the tab closes.
    });
    session
}

/// How a shell session ended.
#[derive(Debug, PartialEq)]
enum End {
    /// The remote shell exited (e.g. `exit`).
    Exited,
    /// The connection dropped.
    Lost,
    /// The user closed the tab.
    TabClosed,
}

async fn run_shell(
    target: &SshTarget,
    tty: &Tty,
    resize_rx: &flume::Receiver<(GridSize, u16, u16)>,
    handle_slot: &HandleSlot,
    forwards: &Arc<crate::forward::Forwards>,
    link: &crate::session::Link,
) -> Result<End> {
    let x11 = if target.x11 {
        // Runs `xauth`: keep it off the async threads.
        let found = tokio::task::spawn_blocking(crate::x11::local_display)
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        match found {
            Ok(d) => Some(d),
            Err(e) => {
                tty.error(&format!("X11: {e}"));
                None
            }
        }
    } else {
        None
    };
    let extras = Arc::new(Extras {
        forwards: forwards.clone(),
        agent: target.agent_forward,
        x11: x11.clone(),
    });
    let (handle, jumps) = connect_and_auth(target, tty, 0, Some(extras)).await?;
    let handle = Arc::new(handle);
    *handle_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle.clone());
    crate::session::set_link(link, crate::session::LINK_UP);
    forwards.start_all(&handle);
    for f in forwards.specs() {
        tty.info(&tr!("Forwarding: {}", f.describe()));
    }

    // Use the latest known size for the PTY request.
    let mut size = (GridSize { cols: 80, rows: 24 }, 0u16, 0u16);
    while let Ok(s) = resize_rx.try_recv() {
        size = s;
    }
    let mut channel = handle.channel_open_session().await?;
    channel
        .request_pty(
            false,
            target.options.term_name(),
            size.0.cols as u32,
            size.0.rows as u32,
            0,
            0,
            &[],
        )
        .await?;
    if target.agent_forward {
        let _ = channel.agent_forward(false).await;
    }
    if let Some(d) = &x11 {
        let _ = channel
            .request_x11(false, false, crate::x11::AUTH_PROTOCOL, d.fake_cookie.clone(), d.screen)
            .await;
    }
    let _ = channel.set_env(false, "COLORTERM", "truecolor").await;
    let lang = std::env::var("LANG")
        .ok()
        .filter(|l| !l.is_empty())
        .unwrap_or_else(crate::session::default_lang);
    let _ = channel.set_env(false, "LANG", lang).await;
    for (k, v) in &target.options.env {
        let _ = channel.set_env(false, k.as_str(), v.as_str()).await;
    }
    match target.shell.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(sh) => {
            let cmd = if !sh.contains(char::is_whitespace) && crate::profiles::is_login_shell_bin(sh) {
                format!("exec {sh} -l")
            } else {
                sh.to_string()
            };
            channel.exec(false, cmd).await?;
        }
        None => {
            channel.request_shell(false).await?;
        }
    }

    let mut exited = false;
    let end = loop {
        tokio::select! {
            msg = channel.wait() => match msg {
                Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                    if !tty.send(data.to_vec()) { break End::TabClosed; }
                    tty.wait_room().await;
                }
                Some(ChannelMsg::ExitStatus { .. }) | Some(ChannelMsg::ExitSignal { .. }) => exited = true,
                Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => {
                    break if exited || handle_alive(&handle) { End::Exited } else { End::Lost };
                }
                _ => {}
            },
            keys = tty.keys.recv_async() => match keys {
                Ok(bytes) => {
                    if channel.data(&bytes[..]).await.is_err() { break End::Lost; }
                }
                Err(_) => break End::TabClosed,
            },
            r = resize_rx.recv_async() => {
                if let Ok((s, w, h)) = r {
                    let _ = channel
                        .window_change(
                            s.cols as u32,
                            s.rows as u32,
                            (s.cols as u32) * (w as u32),
                            (s.rows as u32) * (h as u32),
                        )
                        .await;
                }
            }
        }
    };
    let _ = channel.close().await;
    forwards.stop_all();
    *handle_slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
    // The forward tasks just aborted still hold the connection until they are
    // dropped: give them a moment before counting who else uses it.
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    // Only disconnect if no SFTP panel still holds the connection.
    if Arc::strong_count(&handle) <= 1 {
        let _ = handle.disconnect(Disconnect::ByApplication, "", "es").await;
        for jh in jumps {
            let _ = jh.disconnect(Disconnect::ByApplication, "", "es").await;
        }
    } else if !jumps.is_empty() {
        // Still in use (SFTP): the jump hosts carry it, so they stay up
        // until the last user lets go.
        let in_use = Arc::downgrade(&handle);
        tokio::spawn(async move {
            while in_use.strong_count() > 0 {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
            for jh in jumps {
                let _ = jh.disconnect(Disconnect::ByApplication, "", "es").await;
            }
        });
    }
    Ok(end)
}

/// A channel ending while the connection is still up means the shell closed it.
fn handle_alive(handle: &SshHandle) -> bool {
    !handle.is_closed()
}

#[cfg(test)]
mod options_tests {
    use super::{SshOptions, SshTarget, client_config};

    #[test]
    fn profile_options_reach_the_client() {
        let mut t = SshTarget {
            host: "example.invalid".into(),
            port: 22,
            ..Default::default()
        };
        let c = client_config(&t);
        assert_eq!(c.keepalive_interval, Some(std::time::Duration::from_secs(30)));
        assert_eq!(c.preferred.compression[0], russh::compression::NONE);
        assert!(!c.preferred.cipher.contains(&russh::cipher::AES_128_CBC));

        t.options = SshOptions {
            keepalive_secs: 0,
            compression: true,
            legacy_algorithms: true,
            ..Default::default()
        };
        let c = client_config(&t);
        assert_eq!(c.keepalive_interval, None);
        assert_eq!(c.preferred.compression[0], russh::compression::ZLIB_LEGACY);
        assert!(c.preferred.cipher.contains(&russh::cipher::AES_128_CBC));
        assert!(c.preferred.kex.contains(&russh::kex::DH_G14_SHA1));
        assert!(c.preferred.mac.contains(&russh::mac::HMAC_SHA1));
        assert_eq!(SshOptions::default().term_name(), "xterm-256color");
    }

    #[test]
    fn own_hops_are_the_jumps_or_the_proxy_without_credentials() {
        use crate::proxy::{Proxy, ProxyKind};
        let mut t = SshTarget::default();
        assert!(t.own_hops().is_empty());
        t.proxy = Proxy {
            kind: ProxyKind::Socks5,
            value: "me:secret@10.0.0.1:1080".into(),
        };
        assert_eq!(t.own_hops(), ["SOCKS5 10.0.0.1:1080"]);
        // A gateway replaces the proxy.
        t.gateway = Some(crate::gateway::Gateway::new_socks5());
        assert!(t.own_hops().is_empty());
        // A ProxyJump goes after the gateway, and wins over the proxy.
        t.proxy_jump = Some("a, b".into());
        assert_eq!(t.own_hops(), ["a", "b"]);
    }
}
