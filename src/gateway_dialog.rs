//! Gateway editor sheet and the chip row that profiles and folders use to
//! choose their gateway.
//!
//! Like the profile editor, the sheet has a type selector and pages (tabs):
//! General (name, color, idle disconnect) plus, for the VPNs of the
//! micro-VM, what each vendor's own client lets you set:
//!
//! - WireGuard: the interface and its peers, field by field like the
//!   official app (import a `.conf` to fill them, generate keys).
//! - OpenVPN: the imported `.ovpn` plus overrides (server, protocol,
//!   timeouts, TLS, old ciphers, compression), as OpenVPN Connect.
//! - openconnect (Cisco, GlobalProtect, Ivanti…): group, usergroup, SAML,
//!   software OTP token, client certificate, server pin, reported OS and
//!   client version, DTLS and MTU.
//! - FortiGate: realm, SAML, client certificate, FortiToken push, TLS.
//! - IPsec: IKEv2 (EAP, certificate or pre-shared key) or IKEv1 with XAuth
//!   (Cisco IPSec), proposals, DPD, MOBIKE and split routes.
//!
//! Wherever the client takes a client certificate (openconnect, FortiGate,
//! IPsec, OpenVPN), it can be an electronic certificate chosen from the
//! macOS Keychain (see `cert_store`) or a file.
//!
//! Configurations, passwords, keys and certificates go to the Keychain,
//! never to `profiles.toml`.

use std::collections::BTreeMap;

use gpui::prelude::FluentBuilder;
use gpui::*;
use rusty_vmm::vpn::{FortivpnOptions, IpsecOptions, OpenconnectOptions, OpenvpnOptions, VpnSecrets, WgDoc, WgPeer};

use crate::gateway::{DIRECT, Gateway, GatewayKind};
use crate::profile_editor::{FolderPicker, folder_selector_control, render_folder_picker};
use crate::profiles::{COLORS, Group, Store};
use crate::proxy::{Proxy, ProxyKind};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{color_by_name, theme, to_hsla};
use crate::workspace::Workspace;

/// The types offered in the editor.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Socks5,
    Http,
    Command,
    Ssh,
    Wireguard,
    Openvpn,
    Openconnect,
    Fortivpn,
    Ipsec,
}

/// A page of the editor. Each type shows the pages it needs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    General,
    /// Server (WireGuard: the interface; OpenVPN: the profile).
    Server,
    Auth,
    Security,
    /// Advanced (OpenVPN: the connection).
    Advanced,
    /// WireGuard peers.
    Peers,
}

impl Kind {
    const VPN_KINDS: [Kind; 5] = [
        Kind::Wireguard,
        Kind::Openvpn,
        Kind::Openconnect,
        Kind::Fortivpn,
        Kind::Ipsec,
    ];

    const PROXY_KINDS: [Kind; 4] = [Kind::Socks5, Kind::Http, Kind::Command, Kind::Ssh];

    /// Semantic bucket for the `value` text input, so switching between
    /// incompatible fields (e.g. OpenVPN username -> SOCKS5 address) clears it.
    fn value_bucket(self) -> u8 {
        match self {
            Kind::Socks5 | Kind::Http => 1,
            Kind::Command => 2,
            Kind::Ssh => 3,
            Kind::Wireguard => 4,
            Kind::Openvpn => 5,
            Kind::Openconnect | Kind::Fortivpn | Kind::Ipsec => 6,
        }
    }

    /// Runs in the gateway micro-VM.
    fn is_vpn(self) -> bool {
        matches!(
            self,
            Kind::Wireguard | Kind::Openvpn | Kind::Openconnect | Kind::Fortivpn | Kind::Ipsec
        )
    }

    /// Takes a configuration file (WireGuard, OpenVPN).
    fn has_config(self) -> bool {
        matches!(self, Kind::Wireguard | Kind::Openvpn)
    }

    fn pages(self) -> &'static [Page] {
        use Page::*;
        match self {
            Kind::Wireguard => &[General, Server, Peers],
            Kind::Openvpn => &[General, Server, Advanced, Security],
            Kind::Openconnect => &[General, Server, Auth, Security, Advanced],
            Kind::Fortivpn => &[General, Server, Auth, Security],
            Kind::Ipsec => &[General, Server, Auth, Advanced],
            _ => &[General],
        }
    }

    fn page_label(self, p: Page) -> &'static str {
        match (self, p) {
            (_, Page::General) => "General",
            (Kind::Wireguard, Page::Server) => "Interfaz",
            (Kind::Openvpn, Page::Server) => "Perfil",
            (Kind::Openvpn, Page::Advanced) => "Conexión",
            (_, Page::Server) => "Servidor",
            (_, Page::Auth) => "Autenticación",
            (_, Page::Security) => "Seguridad",
            (_, Page::Advanced) => "Avanzado",
            (_, Page::Peers) => "Pares",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Kind::Socks5 => "SOCKS5",
            Kind::Http => "HTTP CONNECT",
            Kind::Command => "Comando",
            Kind::Ssh => "Salto SSH",
            Kind::Wireguard => "WireGuard",
            Kind::Openvpn => "OpenVPN",
            Kind::Openconnect => "OpenConnect",
            Kind::Fortivpn => "FortiGate",
            Kind::Ipsec => "IPsec",
        }
    }

    fn tooltip(self) -> Option<&'static str> {
        match self {
            Kind::Openconnect => Some("Cisco AnyConnect, GlobalProtect, Ivanti / Pulse, Juniper, F5, Array"),
            _ => None,
        }
    }

    fn field(self) -> &'static str {
        match self {
            Kind::Socks5 | Kind::Http => "Dirección del proxy",
            Kind::Command => "Comando",
            Kind::Ssh => "Servidor SSH",
            Kind::Wireguard => "Configuración",
            Kind::Openvpn => "Usuario",
            Kind::Openconnect | Kind::Fortivpn | Kind::Ipsec => "Servidor",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Kind::Socks5 => "127.0.0.1:1080 o usuario:clave@proxy:1080",
            Kind::Http => "proxy.empresa.lan:3128",
            Kind::Command => "nc -X 5 -x 127.0.0.1:1080 %h %p",
            Kind::Ssh => "bastion, usuario@salto.empresa.com:22 o a,b",
            Kind::Wireguard => "",
            Kind::Openvpn => "Solo si el servidor pide usuario y contraseña",
            Kind::Openconnect => "vpn.empresa.com o vpn.empresa.com/grupo",
            Kind::Fortivpn => "vpn.empresa.com:10443",
            Kind::Ipsec => "vpn.empresa.com o 203.0.113.5",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Kind::Socks5 => "Los nombres se resuelven en el proxy, no en el Mac.",
            Kind::Http => "El proxy debe permitir CONNECT al puerto de cada protocolo.",
            Kind::Command => "Debe conectar su entrada y salida con %h:%p (%r es el usuario).",
            Kind::Ssh => "Un alias de ~/.ssh/config o usuario@host[:puerto]. Abre un túnel por conexión, como ssh -J.",
            Kind::Wireguard | Kind::Openvpn | Kind::Openconnect | Kind::Fortivpn | Kind::Ipsec => {
                "Se conecta dentro de la VM de gateways: no cambia las rutas ni el DNS del Mac, y si el túnel cae nada sale por la red normal."
            }
        }
    }

    fn of(g: &GatewayKind) -> (Kind, String) {
        match g {
            GatewayKind::Proxy { proxy } => (
                match proxy.kind {
                    ProxyKind::Http => Kind::Http,
                    ProxyKind::Command => Kind::Command,
                    ProxyKind::Socks5 | ProxyKind::None => Kind::Socks5,
                },
                proxy.value.clone(),
            ),
            GatewayKind::Ssh { jump } => (Kind::Ssh, jump.clone()),
            GatewayKind::Wireguard {} => (Kind::Wireguard, String::new()),
            GatewayKind::Openvpn { user, .. } => (Kind::Openvpn, user.clone()),
            GatewayKind::Openconnect { server, .. } => (Kind::Openconnect, server.clone()),
            GatewayKind::Fortivpn { server, .. } => (Kind::Fortivpn, server.clone()),
            GatewayKind::Ipsec { server, .. } => (Kind::Ipsec, server.clone()),
            GatewayKind::Missing => (Kind::Socks5, String::new()),
        }
    }

    /// The model of a gateway of this kind. `v` holds the VPN fields.
    fn build(self, value: String, v: &VpnFields) -> GatewayKind {
        let proxy = |kind| GatewayKind::Proxy {
            proxy: Proxy {
                kind,
                value: value.clone(),
            },
        };
        match self {
            Kind::Socks5 => proxy(ProxyKind::Socks5),
            Kind::Http => proxy(ProxyKind::Http),
            Kind::Command => proxy(ProxyKind::Command),
            Kind::Ssh => GatewayKind::Ssh { jump: value },
            Kind::Wireguard => GatewayKind::Wireguard {},
            Kind::Openvpn => GatewayKind::Openvpn {
                user: value,
                options: v.ovpn.clone(),
            },
            Kind::Openconnect => GatewayKind::Openconnect {
                protocol: v.protocol.to_string(),
                server: value,
                user: v.user.clone(),
                authgroup: v.extra.clone(),
                saml: v.saml && v.protocol == "anyconnect",
                options: v.oc.clone(),
            },
            Kind::Fortivpn => GatewayKind::Fortivpn {
                server: value,
                user: v.user.clone(),
                trusted_cert: v.extra.clone(),
                saml: v.saml,
                options: v.forti.clone(),
            },
            Kind::Ipsec => GatewayKind::Ipsec {
                server: value,
                remote_id: v.extra.clone(),
                user: v.user.clone(),
                cert: v.cert && !v.ipsec.psk && !v.ipsec.ikev1,
                options: v.ipsec.clone(),
            },
        }
    }

    /// Label and placeholder of the user field.
    fn user_field(self, cert: bool) -> (&'static str, &'static str) {
        match self {
            Kind::Ipsec if cert => (
                "Identidad del certificado",
                "ana@empresa.com (vacío: la del certificado)",
            ),
            Kind::Ipsec => ("Usuario", "Usuario EAP o XAuth"),
            _ => ("Usuario", "Vacío: se pregunta al conectar"),
        }
    }

    /// Label and placeholder of the third field, if the kind has one.
    fn extra_field(self) -> Option<(&'static str, &'static str)> {
        match self {
            Kind::Openconnect => Some(("Grupo (opcional)", "El grupo o perfil que elegirías en el cliente")),
            Kind::Fortivpn => Some((
                "Certificado de confianza (opcional)",
                "Huella SHA-256 que muestra openfortivpn si el certificado no es de una CA",
            )),
            Kind::Ipsec => Some(("Identidad del servidor (opcional)", "Vacío: el nombre del servidor")),
            _ => None,
        }
    }
}

/// Text fields of the VPN pages: key, placeholder, and whether it holds a
/// secret (masked, with a button to show it).
const INPUTS: &[(&str, &str, bool)] = &[
    ("ovpn_server", "Vacío: el del perfil · vpn.empresa.com:443", false),
    ("ovpn_timeout", "Vacío: el de OpenVPN (120 s)", false),
    ("ovpn_mtu", "Vacío: el del perfil", false),
    ("key_password", "Solo si la clave privada del perfil está cifrada", true),
    ("usergroup", "GlobalProtect: portal o gateway", false),
    ("servercert", "pin-sha256:… (vacío: las CA del sistema)", false),
    ("useragent", "Vacío: el de openconnect", false),
    ("version_string", "Vacío: el de openconnect · 5.1.04052", false),
    ("local_hostname", "Vacío: el de la VM", false),
    ("oc_mtu", "Vacío: negociado", false),
    ("token", "Base32 (JBSWY3DP…) o hexadecimal con 0x", true),
    ("cert_password", "Vacío si no tiene", true),
    ("realm", "Vacío si el FortiGate no usa realms", false),
    ("local_id", "Vacío: automática", false),
    ("psk", "Clave compartida (pre-shared key)", true),
    ("ike", "Vacío: las de strongSwan · aes256-sha256-modp2048", false),
    ("esp", "Vacío: las de strongSwan · aes256gcm16", false),
    ("dpd", "30", false),
    ("routes", "Vacío: todo por el túnel · 10.0.0.0/8, 192.168.1.0/24", false),
    ("wg_private", "Clave privada en base64", true),
    ("wg_address", "10.0.0.2/32, fd00::2/128", false),
    ("wg_dns", "Vacío: el de la red · 10.0.0.1, empresa.lan", false),
    ("wg_mtu", "Vacío: automático", false),
    ("wg_port", "Vacío: aleatorio", false),
];

/// What the VPN pages hold, read when saving.
struct VpnFields {
    protocol: &'static str,
    user: String,
    extra: String,
    cert: bool,
    /// Single sign-on in the browser (FortiGate, Cisco AnyConnect).
    saml: bool,
    ovpn: OpenvpnOptions,
    oc: OpenconnectOptions,
    forti: FortivpnOptions,
    ipsec: IpsecOptions,
    secrets: VpnSecrets,
}

/// The fields of one WireGuard peer.
struct PeerInputs {
    public_key: Entity<TextInput>,
    preshared_key: Entity<TextInput>,
    endpoint: Entity<TextInput>,
    allowed_ips: Entity<TextInput>,
    keepalive: Entity<TextInput>,
    /// Lines of the `.conf` the editor has no field for, kept as they were.
    extra: Vec<String>,
}

impl PeerInputs {
    fn new(p: &WgPeer, cx: &mut App) -> Self {
        let input = |placeholder: &'static str, text: &str, masked: bool, cx: &mut App| {
            let text = text.to_string();
            cx.new(|cx| {
                let i = TextInput::new(placeholder, cx).with_text(text);
                if masked { i.masked().revealable() } else { i }
            })
        };
        PeerInputs {
            public_key: input("Clave pública del servidor", &p.public_key, false, cx),
            preshared_key: input("Vacío: sin clave precompartida", &p.preshared_key, true, cx),
            endpoint: input("vpn.empresa.com:51820", &p.endpoint, false, cx),
            allowed_ips: input("0.0.0.0/0, ::/0 o 10.0.0.0/8", &p.allowed_ips, false, cx),
            keepalive: input("Vacío: 25 s", &p.keepalive, false, cx),
            extra: p.extra.clone(),
        }
    }

    fn peer(&self, cx: &App) -> WgPeer {
        let t = |i: &Entity<TextInput>| i.read(cx).text().trim().to_string();
        WgPeer {
            public_key: t(&self.public_key),
            preshared_key: t(&self.preshared_key),
            endpoint: t(&self.endpoint),
            allowed_ips: t(&self.allowed_ips),
            keepalive: t(&self.keepalive),
            extra: self.extra.clone(),
        }
    }
}

/// Files imported from disk into the gateway's Keychain entries.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FileTarget {
    IpsecCa,
    IpsecP12,
    /// openconnect: PKCS#12 or PEM; FortiGate: PEM certificate.
    ClientCert,
    /// FortiGate: PEM private key.
    ClientKey,
}

impl FileTarget {
    fn prompt(self) -> &'static str {
        match self {
            FileTarget::IpsecCa => "Importar CA (.pem o .crt)",
            FileTarget::IpsecP12 => "Importar certificado (.p12)",
            FileTarget::ClientCert => "Importar certificado de cliente",
            FileTarget::ClientKey => "Importar clave privada (.key o .pem)",
        }
    }
}

pub struct GatewayDialog {
    workspace: WeakEntity<Workspace>,
    id: String,
    existing: bool,
    original_gateway: Option<Gateway>,
    initial_was_vpn: bool,
    kind: Kind,
    /// The last type chosen in each family, so VPN ⇄ Salto comes back to it.
    last_vpn: Kind,
    last_jump: Kind,
    page: Page,
    color: Option<String>,
    /// Sidebar folder (`None`: the root) and the folders to choose from.
    group: Option<String>,
    groups: Vec<Group>,
    folder_picker: Option<FolderPicker>,
    name: Entity<TextInput>,
    value: Entity<TextInput>,
    /// VPN password (the certificate's for IPsec with a certificate); empty
    /// keeps the saved one unless `clear_password` is set.
    password: Entity<TextInput>,
    /// User of openconnect, FortiGate and IPsec.
    user: Entity<TextInput>,
    /// Group (openconnect), trusted certificate (FortiGate) or server identity (IPsec).
    extra: Entity<TextInput>,
    /// The other text fields of the VPN pages (see [`INPUTS`]).
    inputs: BTreeMap<&'static str, Entity<TextInput>>,
    /// openconnect protocol.
    protocol: &'static str,
    /// IPsec with a client certificate instead of EAP.
    cert: bool,
    /// FortiGate and Cisco AnyConnect: SAML login in the browser.
    saml: bool,
    /// Choices and switches of each VPN; their text fields are in `inputs`.
    ovpn: OpenvpnOptions,
    oc: OpenconnectOptions,
    forti: FortivpnOptions,
    ipsec: IpsecOptions,
    /// Certificate and key files; the text secrets are in `inputs`.
    secrets: VpnSecrets,
    /// VPNs: minutes without connections before it disconnects (0: never).
    idle_minutes: u32,
    /// IPsec CA and certificate (saved on Guardar).
    ipsec_files: crate::vmd::IpsecFiles,
    /// An OpenVPN configuration imported in this session (saved on Guardar).
    imported: Option<(Kind, String)>,
    /// Summary of the configuration already in the Keychain, tagged by its Kind.
    saved_config: Option<(Kind, String)>,
    /// WireGuard peers and the `[Interface]` lines without a field.
    peers: Vec<PeerInputs>,
    wg_extra: Vec<String>,
    /// A short confirmation under the import buttons.
    notice: Option<String>,
    /// The Keychain's certificates, while the picker is open (`None`: loading).
    keychain: Option<Option<Result<Vec<crate::cert_store::IdentityInfo>, String>>>,
    /// Filter input inside the Keychain certificate picker.
    keychain_filter: Entity<TextInput>,
    /// Whether the current client certificate was exported from the macOS Keychain
    /// (so its PKCS#12 password was generated automatically).
    cert_from_keychain: bool,
    /// A Keychain certificate being exported (macOS may be asking).
    exporting: bool,
    /// Brief visual confirmation after copying the WireGuard public key.
    copied_pub: bool,
    has_password: bool,
    clear_password: bool,
    loading_secrets: bool,
    saving: bool,
    initial_fp: String,
    error: Option<String>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _peer_subs: Vec<Subscription>,
}

/// The initial text of an `INPUTS` field for gateway `gw`.
fn initial_text(key: &str, gw: &GatewayKind) -> String {
    let num = |n: u32| if n == 0 { String::new() } else { n.to_string() };
    match (key, gw) {
        ("ovpn_server", GatewayKind::Openvpn { options, .. }) => options.server.clone(),
        ("ovpn_timeout", GatewayKind::Openvpn { options, .. }) => num(options.timeout),
        ("ovpn_mtu", GatewayKind::Openvpn { options, .. }) => num(options.mtu),
        ("usergroup", GatewayKind::Openconnect { options, .. }) => options.usergroup.clone(),
        ("servercert", GatewayKind::Openconnect { options, .. }) => options.servercert.clone(),
        ("useragent", GatewayKind::Openconnect { options, .. }) => options.useragent.clone(),
        ("version_string", GatewayKind::Openconnect { options, .. }) => options.version_string.clone(),
        ("local_hostname", GatewayKind::Openconnect { options, .. }) => options.local_hostname.clone(),
        ("oc_mtu", GatewayKind::Openconnect { options, .. }) => num(options.mtu),
        ("realm", GatewayKind::Fortivpn { options, .. }) => options.realm.clone(),
        ("local_id", GatewayKind::Ipsec { options, .. }) => options.local_id.clone(),
        ("ike", GatewayKind::Ipsec { options, .. }) => options.ike.clone(),
        ("esp", GatewayKind::Ipsec { options, .. }) => options.esp.clone(),
        ("dpd", GatewayKind::Ipsec { options, .. }) => num(options.dpd),
        ("routes", GatewayKind::Ipsec { options, .. }) => options.routes.clone(),
        _ => String::new(),
    }
}

/// A whole number typed in a field (empty: 0).
fn number(what: &str, text: &str) -> Result<u32, String> {
    let t = text.trim().trim_end_matches(" s").trim();
    if t.is_empty() {
        return Ok(0);
    }
    t.parse::<u32>()
        .map_err(|_| format!("{what} debe ser un número entero."))
}

impl GatewayDialog {
    pub fn new(
        workspace: WeakEntity<Workspace>,
        existing: Option<Gateway>,
        folder: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let is_existing = existing.is_some();
        let original_gateway = existing.clone();
        let gw = existing.unwrap_or_else(|| Gateway {
            kind: GatewayKind::Wireguard {},
            group: folder,
            ..Gateway::new_socks5()
        });
        let groups = Store::load().map(|s| s.groups).unwrap_or_default();
        let initial_was_vpn = is_existing && gw.kind.in_vm();
        let (kind, value) = Kind::of(&gw.kind);
        let name = cx.new(|cx| TextInput::new("Cliente A, Oficina, Laboratorio…", cx).with_text(gw.name.clone()));
        let value = cx.new(|cx| TextInput::new(kind.placeholder(), cx).with_text(value));
        let on_event = |d: &mut Self,
                        _: &Entity<TextInput>,
                        ev: &InputEvent,
                        window: &mut Window,
                        cx: &mut Context<Self>| {
            match ev {
                InputEvent::Submit => d.save(window, cx),
                InputEvent::Cancel => d.request_close(window, cx),
                InputEvent::Changed if d.error.take().is_some() => cx.notify(),
                _ => {}
            }
        };
        let password = cx.new(|cx| TextInput::new("Contraseña", cx).masked().revealable());
        let saml = matches!(
            gw.kind,
            GatewayKind::Openconnect { saml: true, .. } | GatewayKind::Fortivpn { saml: true, .. }
        );
        let (protocol, user, extra, cert) = match &gw.kind {
            GatewayKind::Openconnect {
                protocol,
                user,
                authgroup,
                ..
            } => (
                rusty_vmm::vpn::OPENCONNECT_PROTOCOLS
                    .iter()
                    .find(|(p, _)| p == protocol)
                    .map_or("anyconnect", |(p, _)| *p),
                user.clone(),
                authgroup.clone(),
                false,
            ),
            GatewayKind::Fortivpn { user, trusted_cert, .. } => {
                ("anyconnect", user.clone(), trusted_cert.clone(), false)
            }
            GatewayKind::Ipsec {
                remote_id, user, cert, ..
            } => ("anyconnect", user.clone(), remote_id.clone(), *cert),
            _ => ("anyconnect", String::new(), String::new(), false),
        };
        let (ovpn, oc, forti, ipsec) = match &gw.kind {
            GatewayKind::Openvpn { options, .. } => (
                options.clone(),
                Default::default(),
                Default::default(),
                Default::default(),
            ),
            GatewayKind::Openconnect { options, .. } => (
                Default::default(),
                options.clone(),
                Default::default(),
                Default::default(),
            ),
            GatewayKind::Fortivpn { options, .. } => (
                Default::default(),
                Default::default(),
                options.clone(),
                Default::default(),
            ),
            GatewayKind::Ipsec { options, .. } => (
                Default::default(),
                Default::default(),
                Default::default(),
                options.clone(),
            ),
            _ => Default::default(),
        };
        let cert_id_mode = kind == Kind::Ipsec && cert && !ipsec.cert_eap && !ipsec.psk && !ipsec.ikev1;
        let user_hint = kind.user_field(cert_id_mode).1;
        let user = cx.new(|cx| TextInput::new(user_hint, cx).with_text(user));
        let extra = cx.new(|cx| TextInput::new(kind.extra_field().map_or("", |(_, p)| p), cx).with_text(extra));
        let keychain_filter = cx.new(|cx| TextInput::new("Filtrar certificados…", cx));
        let mut subs = vec![
            cx.subscribe_in(&name, window, on_event),
            cx.subscribe_in(&value, window, on_event),
            cx.subscribe_in(&password, window, on_event),
            cx.subscribe_in(&user, window, on_event),
            cx.subscribe_in(&extra, window, on_event),
            cx.subscribe_in(&keychain_filter, window, |d, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Cancel if !d.exporting => {
                    d.keychain = None;
                    window.focus(&d.focus);
                    cx.notify();
                }
                InputEvent::Changed => cx.notify(),
                _ => {}
            }),
        ];
        let mut inputs = BTreeMap::new();
        for &(key, placeholder, masked) in INPUTS {
            let text = initial_text(key, &gw.kind);
            let input = cx.new(|cx| {
                let i = TextInput::new(placeholder, cx).with_text(text);
                if masked { i.masked().revealable() } else { i }
            });
            subs.push(cx.subscribe_in(&input, window, on_event));
            inputs.insert(key, input);
        }
        name.read(cx).focus(window);

        let loading_secrets = initial_was_vpn;
        if loading_secrets {
            let gid = gw.id.clone();
            let orig_kind = kind;
            cx.spawn_in(window, async move |this, cx| {
                let (config, has_pw, ipsec_files, secrets) = cx
                    .background_executor()
                    .spawn(async move {
                        let cfg = orig_kind
                            .has_config()
                            .then(|| crate::keychain::get(&crate::vmd::config_account(&gid)))
                            .flatten();
                        let has_pw = crate::keychain::get(&crate::vmd::password_account(&gid)).is_some();
                        let ipsec = if orig_kind == Kind::Ipsec {
                            crate::vmd::IpsecFiles::load(&gid)
                        } else {
                            Default::default()
                        };
                        (cfg, has_pw, ipsec, crate::vmd::load_secrets(&gid))
                    })
                    .await;
                let _ = this.update_in(cx, |d, window, cx| {
                    d.loading_secrets = false;
                    if let Some(c) = config {
                        if orig_kind == Kind::Wireguard {
                            d.set_wireguard(WgDoc::parse(&c), window, cx);
                        }
                        d.saved_config = Some((orig_kind, rusty_vmm::vpn::summary(&c)));
                    }
                    d.has_password = has_pw;
                    if d.ipsec_files.ca.is_empty() && d.ipsec_files.p12.is_empty() {
                        d.ipsec_files = ipsec_files;
                    }
                    for (key, text) in [
                        ("token", &secrets.token),
                        ("cert_password", &secrets.key_password),
                        ("key_password", &secrets.key_password),
                        ("psk", &secrets.psk),
                    ] {
                        d.set_input(key, text, cx);
                    }
                    d.cert_from_keychain =
                        !secrets.cert_label.is_empty() && !secrets.cert_label.starts_with("Archivo ");
                    d.secrets = VpnSecrets {
                        cert: secrets.cert,
                        key: secrets.key,
                        cert_label: secrets.cert_label,
                        ..Default::default()
                    };
                    if has_pw && !d.clear_password {
                        d.password.update(cx, |i, cx| {
                            i.set_placeholder("•••••• (guardada)");
                            cx.notify();
                        });
                    }
                    d.initial_fp = d.fingerprint(cx);
                    cx.notify();
                });
            })
            .detach();
        }

        let mut this = Self {
            workspace,
            id: gw.id,
            existing: is_existing,
            original_gateway,
            initial_was_vpn,
            kind,
            last_vpn: if kind.is_vpn() { kind } else { Kind::Wireguard },
            last_jump: if kind.is_vpn() { Kind::Ssh } else { kind },
            page: Page::General,
            color: gw.color,
            group: gw.group.filter(|id| groups.iter().any(|g| &g.id == id)),
            groups,
            folder_picker: None,
            name,
            value,
            password,
            user,
            extra,
            inputs,
            protocol,
            cert,
            saml,
            ovpn,
            oc,
            forti,
            ipsec,
            secrets: VpnSecrets::default(),
            idle_minutes: gw.idle_minutes,
            ipsec_files: Default::default(),
            imported: None,
            saved_config: None,
            peers: Vec::new(),
            wg_extra: Vec::new(),
            notice: None,
            keychain: None,
            keychain_filter,
            cert_from_keychain: false,
            exporting: false,
            copied_pub: false,
            has_password: false,
            clear_password: false,
            loading_secrets,
            saving: false,
            initial_fp: String::new(),
            error: None,
            focus: cx.focus_handle(),
            _subs: subs,
            _peer_subs: Vec::new(),
        };
        this.initial_fp = this.fingerprint(cx);
        this
    }

    fn on_input_event(&mut self, _: &Entity<TextInput>, ev: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Submit => self.save(window, cx),
            InputEvent::Cancel => self.request_close(window, cx),
            InputEvent::Changed if self.error.take().is_some() => cx.notify(),
            _ => {}
        }
    }

    fn subscribe_peer(&mut self, p: &PeerInputs, window: &mut Window, cx: &mut Context<Self>) {
        for input in [
            &p.public_key,
            &p.preshared_key,
            &p.endpoint,
            &p.allowed_ips,
            &p.keepalive,
        ] {
            self._peer_subs
                .push(cx.subscribe_in(input, window, Self::on_input_event));
        }
    }

    fn sync_user_placeholder(&self, cx: &mut App) {
        let cert_id_mode =
            self.kind == Kind::Ipsec && self.cert && !self.ipsec.cert_eap && !self.ipsec.psk && !self.ipsec.ikev1;
        let hint = self.kind.user_field(cert_id_mode).1;
        self.user.update(cx, |i, cx| {
            i.set_placeholder(hint);
            cx.notify();
        });
    }

    fn clear_client_cert(&mut self, cx: &mut Context<Self>) {
        if self.exporting {
            return;
        }
        self.secrets.cert.clear();
        self.secrets.key.clear();
        self.secrets.cert_label.clear();
        self.cert_from_keychain = false;
        self.keychain = None;
        match self.kind {
            Kind::Ipsec => {
                self.ipsec_files.p12.clear();
                self.set_input("cert_password", "", cx);
            }
            Kind::Openconnect => self.set_input("cert_password", "", cx),
            Kind::Openvpn => self.set_input("key_password", "", cx),
            _ => {}
        }
        self.error = None;
        cx.notify();
    }

    fn input(&self, key: &str) -> Entity<TextInput> {
        self.inputs[key].clone()
    }

    fn text(&self, key: &str, cx: &App) -> String {
        self.inputs[key].read(cx).text().trim().to_string()
    }

    fn set_input(&self, key: &str, text: &str, cx: &mut App) {
        let text = text.to_string();
        self.inputs[key].update(cx, |i, cx| {
            i.set_text(text);
            cx.notify();
        });
    }

    /// Fills the WireGuard pages with `doc`.
    fn set_wireguard(&mut self, doc: WgDoc, window: &mut Window, cx: &mut Context<Self>) {
        self.set_input("wg_private", &doc.private_key, cx);
        self.set_input("wg_address", &doc.address, cx);
        self.set_input("wg_dns", &doc.dns, cx);
        self.set_input("wg_mtu", &doc.mtu, cx);
        self.set_input("wg_port", &doc.listen_port, cx);
        self.wg_extra = doc.extra;
        self._peer_subs.clear();
        let peers: Vec<PeerInputs> = doc.peers.iter().map(|p| PeerInputs::new(p, cx)).collect();
        for p in &peers {
            self.subscribe_peer(p, window, cx);
        }
        self.peers = peers;
        cx.notify();
    }

    /// The WireGuard configuration as the pages show it.
    fn wireguard_doc(&self, cx: &App) -> WgDoc {
        WgDoc {
            private_key: self.text("wg_private", cx),
            address: self.text("wg_address", cx),
            dns: self.text("wg_dns", cx),
            mtu: self.text("wg_mtu", cx),
            listen_port: self.text("wg_port", cx),
            extra: self.wg_extra.clone(),
            peers: self.peers.iter().map(|p| p.peer(cx)).collect(),
        }
    }

    fn fingerprint(&self, cx: &App) -> String {
        let inputs: Vec<&str> = self.inputs.values().map(|i| i.read(cx).text()).collect();
        let peers: Vec<WgPeer> = self.peers.iter().map(|p| p.peer(cx)).collect();
        format!(
            "{:?}|{:?}|{:?}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{:?}|{:?}|{:?}|{:?}|{}|{}|{:?}|{:?}",
            self.kind,
            self.color,
            self.group,
            self.protocol,
            self.cert,
            self.saml,
            self.idle_minutes,
            self.clear_password,
            self.imported.is_some(),
            self.ipsec_files.ca.len(),
            self.ipsec_files.p12.len(),
            self.name.read(cx).text(),
            self.value.read(cx).text(),
            self.password.read(cx).text(),
            self.user.read(cx).text(),
            self.extra.read(cx).text(),
            inputs.join("\u{1}"),
            self.ovpn,
            self.oc,
            self.forti,
            self.ipsec,
            self.secrets.cert.len(),
            self.secrets.key.len(),
            peers,
            self.wg_extra,
        )
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if self.fingerprint(cx) == self.initial_fp {
            close(&self.workspace, window, cx);
            return;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            "¿Descartar los cambios?",
            Some("Has modificado este gateway y no lo has guardado."),
            &["Descartar", "Seguir editando"],
            cx,
        );
        cx.spawn_in(window, async move |d, cx| {
            if answer.await == Ok(0) {
                let _ = d.update_in(cx, |d, window, cx| close(&d.workspace, window, cx));
            }
        })
        .detach();
    }

    fn switch_kind(&mut self, next: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if self.kind == next {
            return;
        }
        let prev = self.kind;
        self.kind = next;
        if next.is_vpn() {
            self.last_vpn = next;
        } else {
            self.last_jump = next;
        }
        self.error = None;
        self.notice = None;
        if !next.pages().contains(&self.page) {
            self.page = Page::General;
        }
        if prev.value_bucket() != next.value_bucket() {
            self.value.update(cx, |i, cx| {
                i.set_text("");
                cx.notify();
            });
        }
        // `extra` has incompatible semantics across Openconnect / Fortivpn / Ipsec,
        // and so do the certificate files (PKCS#12 for one, PEM for the other).
        self.extra.update(cx, |i, cx| {
            i.set_text("");
            cx.notify();
        });
        self.secrets.cert.clear();
        self.secrets.key.clear();
        self.secrets.cert_label.clear();
        self.cert_from_keychain = false;
        self.keychain = None;
        self.value.update(cx, |i, cx| {
            i.set_placeholder(next.placeholder());
            cx.notify();
        });
        self.sync_user_placeholder(cx);
        self.extra.update(cx, |i, cx| {
            i.set_placeholder(next.extra_field().map_or("", |(_, p)| p));
            cx.notify();
        });
        // Keep focus inside the dialog if the previously focused input was unmounted.
        window.focus(&self.focus);
        cx.notify();
    }

    fn effective_has_password(&self) -> bool {
        self.has_password && !self.clear_password
    }

    /// The VPN pages' fields, with their text fields read and checked.
    fn vpn_fields(&self, cx: &App) -> Result<VpnFields, (Page, String)> {
        let mut ovpn = self.ovpn.clone();
        ovpn.server = self.text("ovpn_server", cx);
        ovpn.timeout =
            number("El tiempo de espera", &self.text("ovpn_timeout", cx)).map_err(|e| (Page::Advanced, e))?;
        ovpn.mtu = number("El MTU", &self.text("ovpn_mtu", cx)).map_err(|e| (Page::Advanced, e))?;
        let mut oc = self.oc.clone();
        oc.usergroup = self.text("usergroup", cx);
        oc.servercert = self.text("servercert", cx);
        oc.useragent = self.text("useragent", cx);
        oc.version_string = self.text("version_string", cx);
        oc.local_hostname = self.text("local_hostname", cx);
        oc.mtu = number("El MTU", &self.text("oc_mtu", cx)).map_err(|e| (Page::Advanced, e))?;
        let mut forti = self.forti.clone();
        forti.realm = self.text("realm", cx);
        let mut ipsec = self.ipsec.clone();
        ipsec.cert_eap = ipsec.cert_eap && self.cert && !ipsec.psk && !ipsec.ikev1;
        ipsec.local_id = self.text("local_id", cx);
        ipsec.ike = self.text("ike", cx);
        ipsec.esp = self.text("esp", cx);
        ipsec.dpd = number("El intervalo DPD", &self.text("dpd", cx)).map_err(|e| (Page::Advanced, e))?;
        ipsec.routes = self.text("routes", cx);
        // Only the secrets this kind uses, so switching types leaves nothing behind.
        let raw = |k: &str| self.inputs[k].read(cx).text().to_string();
        let secrets = match self.kind {
            Kind::Openvpn => VpnSecrets {
                key_password: raw("key_password"),
                cert: if ovpn.cert {
                    self.secrets.cert.clone()
                } else {
                    String::new()
                },
                cert_label: if ovpn.cert {
                    self.secrets.cert_label.clone()
                } else {
                    String::new()
                },
                ..Default::default()
            },
            Kind::Openconnect => VpnSecrets {
                token: if oc.token.is_empty() {
                    String::new()
                } else {
                    self.text("token", cx)
                },
                cert: if oc.cert {
                    self.secrets.cert.clone()
                } else {
                    String::new()
                },
                key_password: if oc.cert { raw("cert_password") } else { String::new() },
                cert_label: if oc.cert {
                    self.secrets.cert_label.clone()
                } else {
                    String::new()
                },
                ..Default::default()
            },
            Kind::Fortivpn if forti.cert => VpnSecrets {
                cert: self.secrets.cert.clone(),
                key: self.secrets.key.clone(),
                cert_label: self.secrets.cert_label.clone(),
                ..Default::default()
            },
            Kind::Ipsec if ipsec.ikev1 || ipsec.psk => VpnSecrets {
                psk: raw("psk"),
                ..Default::default()
            },
            Kind::Ipsec if self.cert => VpnSecrets {
                key_password: raw("cert_password"),
                cert_label: self.secrets.cert_label.clone(),
                ..Default::default()
            },
            _ => VpnSecrets::default(),
        };
        Ok(VpnFields {
            protocol: self.protocol,
            user: self.user.read(cx).text().trim().to_string(),
            extra: self.extra.read(cx).text().trim().to_string(),
            cert: self.cert,
            saml: self.saml,
            ovpn,
            oc,
            forti,
            ipsec,
            secrets,
        })
    }

    /// Shows `e` and the page it is about.
    fn fail(&mut self, page: Page, e: String, cx: &mut Context<Self>) {
        if self.kind.pages().contains(&page) {
            self.page = page;
        }
        self.error = Some(e);
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving || self.loading_secrets || self.exporting {
            return;
        }
        let name = self.name.read(cx).text().trim().to_string();
        let value = self.value.read(cx).text().trim().to_string();
        if name.is_empty() {
            return self.fail(Page::General, "Escribe un nombre para el gateway.".into(), cx);
        }
        if name == DIRECT {
            return self.fail(Page::General, format!("«{DIRECT}» está reservado."), cx);
        }
        if value.is_empty() && (!self.kind.is_vpn() || !self.kind.has_config()) {
            let page = if self.kind.is_vpn() {
                Page::Server
            } else {
                Page::General
            };
            return self.fail(page, format!("Falta: {}.", self.kind.field().to_lowercase()), cx);
        }
        let fields = match self.vpn_fields(cx) {
            Ok(f) => f,
            Err((page, e)) => return self.fail(page, e, cx),
        };
        let password = self.password.read(cx).text().to_string();
        if let Some((page, e)) = self.check_vpn(&value, &password, &fields) {
            return self.fail(page, e, cx);
        }
        let kind = self.kind;
        // WireGuard: the configuration is whatever the pages show.
        if kind == Kind::Wireguard {
            let doc = self.wireguard_doc(cx);
            if doc == WgDoc::default() {
                return self.fail(
                    Page::Server,
                    "Importa la configuración (archivo o portapapeles) o rellena la interfaz y los pares.".into(),
                    cx,
                );
            }
            if let Err(e) = doc.check() {
                let page = if e.contains("par") { Page::Peers } else { Page::Server };
                return self.fail(page, format!("{}.", capitalize(e)), cx);
            }
            self.imported = Some((Kind::Wireguard, doc.to_config()));
        }
        let imported = self
            .imported
            .as_ref()
            .filter(|(k, _)| *k == self.kind)
            .map(|(_, c)| c.clone());
        let has_saved_for_kind = self.saved_config.as_ref().is_some_and(|(k, _)| *k == kind);
        if kind.has_config() && imported.is_none() && !has_saved_for_kind {
            return self.fail(
                Page::Server,
                "Importa la configuración de la VPN (archivo o portapapeles).".into(),
                cx,
            );
        }
        let gw = Gateway {
            id: self.id.clone(),
            name: name.clone(),
            color: self.color.clone(),
            group: self.group.clone(),
            idle_minutes: if kind.is_vpn() { self.idle_minutes } else { 0 },
            kind: kind.build(value.clone(), &fields),
        };
        let secrets = fields.secrets;
        let ipsec_files = crate::vmd::IpsecFiles {
            ca: self.ipsec_files.ca.clone(),
            p12: self.ipsec_files.p12.clone(),
        };
        let effective_has_pw = self.effective_has_password();
        let clear_password = self.clear_password;
        let forget_old_vpn = self.initial_was_vpn && !kind.is_vpn();
        let old_gw = self.original_gateway.clone();

        self.saving = true;
        self.error = None;
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let res: Result<(), String> = cx
                .background_executor()
                .spawn(async move {
                    if kind.has_config() {
                        let config = match imported.clone() {
                            Some(c) => c,
                            None => crate::keychain::get(&crate::vmd::config_account(&gw.id)).ok_or_else(|| {
                                "Importa la configuración de la VPN (archivo o portapapeles).".to_string()
                            })?,
                        };
                        if let GatewayKind::Openvpn { options, .. } = &gw.kind {
                            let clean = rusty_vmm::vpn::sanitize_ovpn(&config, false)?;
                            rusty_vmm::vpn::apply_openvpn_options(&clean, options)?;
                            if rusty_vmm::vpn::ovpn_needs_password(&config)
                                && (value.is_empty() || (password.is_empty() && !effective_has_pw))
                            {
                                return Err("Este servidor OpenVPN pide usuario y contraseña.".into());
                            }
                        }
                    }
                    // Write Keychain secrets first so a Keychain error never leaves
                    // `profiles.toml` pointing to missing credentials.
                    if kind.is_vpn() {
                        if let Some(c) = &imported {
                            crate::keychain::try_set(&crate::vmd::config_account(&gw.id), c)?;
                        }
                        if kind == Kind::Ipsec {
                            ipsec_files.save(&gw.id)?;
                        }
                        if !password.is_empty() {
                            crate::keychain::try_set(&crate::vmd::password_account(&gw.id), &password)?;
                        } else if clear_password {
                            crate::keychain::forget(&crate::vmd::password_account(&gw.id));
                        }
                        crate::vmd::save_secrets(&gw.id, &secrets)?;
                    }
                    Store::load().and_then(|mut s| {
                        if s.gateways.iter().any(|g| g.name == name && g.id != gw.id) {
                            return Err(format!("Ya existe un gateway «{name}»."));
                        }
                        s.upsert_gateway(gw.clone());
                        s.save()
                    })?;
                    if forget_old_vpn && let Some(old) = old_gw {
                        crate::vmd::forget(&old);
                    }
                    Ok(())
                })
                .await;

            let _ = this.update_in(cx, |d, window, cx| {
                d.saving = false;
                match res {
                    Ok(()) => {
                        if let Some(ws) = d.workspace.upgrade() {
                            ws.update(cx, |ws, cx| {
                                ws.profiles_changed(cx);
                                ws.close_modal(window, cx);
                            });
                        }
                    }
                    Err(e) => {
                        d.error = Some(e);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// What is missing or wrong in a VPN, and the page to show for it.
    fn check_vpn(&self, server: &str, password: &str, v: &VpnFields) -> Option<(Page, String)> {
        use rusty_vmm::vpn;
        let has_password = !password.is_empty() || self.effective_has_password();
        let pw_or_saved = if password.is_empty() && has_password {
            "x"
        } else {
            password
        };
        let on = |page: Page, r: Result<(), String>| r.err().map(|e| (page, format!("{}.", capitalize(e))));
        match self.kind {
            Kind::Openvpn => on(
                Page::Advanced,
                vpn::apply_openvpn_options("remote vpn.example 1194\n", &v.ovpn).map(drop),
            )
            .or_else(|| {
                on(
                    Page::Server,
                    vpn::openvpn_request_with(
                        "remote vpn.example 1194\n",
                        "",
                        "",
                        &OpenvpnOptions {
                            cert: v.ovpn.cert,
                            ..Default::default()
                        },
                        &v.secrets,
                    )
                    .map(drop),
                )
            }),
            Kind::Openconnect => {
                let login = if v.saml && v.protocol == "anyconnect" {
                    vpn::openconnect_request(v.protocol, server, &v.user, "", &v.extra).and_then(vpn::openconnect_saml)
                } else {
                    vpn::openconnect_request(v.protocol, server, &v.user, password, &v.extra)
                };
                match login {
                    Err(e) => on(
                        if e.contains("servidor") {
                            Page::Server
                        } else {
                            Page::Auth
                        },
                        Err(e),
                    ),
                    Ok(mut req) => {
                        let r = vpn::openconnect_options(&mut req, &v.oc, &v.secrets);
                        let page = match &r {
                            Err(e) if e.contains("token") || e.contains("certificado de cliente") => Page::Auth,
                            Err(e) if e.contains("certificado del servidor") => Page::Security,
                            Err(e) if e.contains("grupo") => Page::Server,
                            _ => Page::Advanced,
                        };
                        on(page, r)
                    }
                }
            }
            Kind::Fortivpn => match vpn::openfortivpn_request(server, &v.user, password, &v.extra) {
                Err(e) => on(
                    if e.contains("huella") {
                        Page::Security
                    } else {
                        Page::Server
                    },
                    Err(e),
                ),
                Ok(mut req) => {
                    let r = vpn::openfortivpn_options(&mut req, &v.forti, &v.secrets);
                    let page = match &r {
                        Err(e) if e.contains("realm") => Page::Server,
                        Err(e) if e.contains("certificado") => Page::Auth,
                        _ => Page::Security,
                    };
                    on(page, r)
                }
            },
            Kind::Ipsec => {
                let p12 = [0u8];
                let auth = if v.ipsec.ikev1 {
                    if v.ipsec.local_id.is_empty() {
                        return Some((Page::Auth, "Escribe el nombre del grupo.".into()));
                    }
                    if !has_password {
                        return Some((
                            Page::Auth,
                            "Escribe la contraseña (IPsec no la pregunta al conectar).".into(),
                        ));
                    }
                    vpn::IpsecAuth::Xauth {
                        psk: &v.secrets.psk,
                        user: &v.user,
                        password: pw_or_saved,
                    }
                } else if v.ipsec.psk {
                    vpn::IpsecAuth::Psk { secret: &v.secrets.psk }
                } else if v.cert && self.ipsec_files.p12.is_empty() {
                    return Some((Page::Auth, "Elige o importa el certificado.".into()));
                } else if v.cert && v.ipsec.cert_eap {
                    if v.user.is_empty() {
                        return Some((Page::Auth, "Escribe el usuario.".into()));
                    }
                    if !has_password {
                        return Some((
                            Page::Auth,
                            "Escribe la contraseña (IPsec no la pregunta al conectar).".into(),
                        ));
                    }
                    vpn::IpsecAuth::CertificateEap {
                        id: &v.ipsec.local_id,
                        p12: &p12,
                        p12_password: &v.secrets.key_password,
                        user: &v.user,
                        password: pw_or_saved,
                    }
                } else if v.cert {
                    vpn::IpsecAuth::Certificate {
                        id: &v.user,
                        p12: &p12,
                        password,
                    }
                } else {
                    if v.user.is_empty() {
                        return Some((Page::Auth, "Escribe el usuario.".into()));
                    }
                    if !has_password {
                        return Some((
                            Page::Auth,
                            "Escribe la contraseña (IPsec no la pregunta al conectar).".into(),
                        ));
                    }
                    vpn::IpsecAuth::Eap {
                        user: &v.user,
                        password: pw_or_saved,
                    }
                };
                match vpn::ipsec_request_with(server, &v.extra, &auth, None, &v.ipsec) {
                    Ok(_) => None,
                    Err(e) => {
                        let page = if e.contains("servidor") {
                            Page::Server
                        } else if e.contains("propuestas") || e.contains("red") || e.contains("prefijo") {
                            Page::Advanced
                        } else {
                            Page::Auth
                        };
                        on(page, Err(e))
                    }
                }
            }
            _ => None,
        }
    }

    /// Reads a certificate or key file off the UI thread.
    fn import_file_into(&mut self, target: FileTarget, cx: &mut Context<Self>) {
        if self.exporting {
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(target.prompt().into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(p) = paths.first().cloned()
            {
                let file_name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let read = cx
                    .background_executor()
                    .spawn(async move { std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display())) })
                    .await;
                let _ = this.update(cx, |d, cx| {
                    use base64::Engine;
                    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
                    let pem = |b: &[u8], marker: &str| std::str::from_utf8(b).is_ok_and(|s| s.contains(marker));
                    d.error = None;
                    match (target, read) {
                        (_, Err(e)) => d.error = Some(e),
                        (FileTarget::IpsecP12, Ok(bytes)) => {
                            if d.cert_from_keychain {
                                d.set_input("cert_password", "", cx);
                            }
                            d.cert_from_keychain = false;
                            d.secrets.cert_label = format!("Archivo {file_name}");
                            d.ipsec_files.p12 = b64(&bytes);
                        }
                        (FileTarget::IpsecCa, Ok(bytes)) => match String::from_utf8(bytes) {
                            Ok(pem) if pem.contains("BEGIN CERTIFICATE") => d.ipsec_files.ca = pem,
                            _ => d.error = Some("La CA debe ser un certificado PEM (.pem o .crt en texto).".into()),
                        },
                        (FileTarget::ClientCert, Ok(bytes))
                            if d.kind == Kind::Fortivpn && !pem(&bytes, "BEGIN CERTIFICATE") =>
                        {
                            d.error = Some(
                                "El certificado debe estar en PEM (.pem o .crt en texto), o elígelo del Llavero."
                                    .into(),
                            )
                        }
                        (FileTarget::ClientCert, Ok(bytes)) if d.kind == Kind::Openvpn && pem(&bytes, "-----BEGIN") => {
                            d.error = Some("Para OpenVPN el certificado debe ser .p12 o .pfx.".into())
                        }
                        (FileTarget::ClientCert, Ok(bytes)) => {
                            if d.cert_from_keychain {
                                match d.kind {
                                    Kind::Openvpn => d.set_input("key_password", "", cx),
                                    Kind::Openconnect => d.set_input("cert_password", "", cx),
                                    _ => {}
                                }
                            }
                            d.cert_from_keychain = false;
                            d.secrets.cert_label = format!("Archivo {file_name}");
                            d.secrets.cert = b64(&bytes);
                        }
                        (FileTarget::ClientKey, Ok(bytes)) if !pem(&bytes, "PRIVATE KEY") => {
                            d.error = Some("La clave privada debe estar en PEM (BEGIN … PRIVATE KEY).".into())
                        }
                        (FileTarget::ClientKey, Ok(bytes)) => d.secrets.key = b64(&bytes),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Opens (or closes) the Keychain certificate picker.
    fn toggle_keychain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.exporting {
            return;
        }
        if self.keychain.is_some() {
            self.keychain = None;
            window.focus(&self.focus);
            cx.notify();
            return;
        }
        self.keychain_filter.update(cx, |i, cx| {
            i.set_text("");
            cx.notify();
        });
        self.keychain = Some(None);
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let list = cx
                .background_executor()
                .spawn(async { crate::cert_store::list() })
                .await;
            let _ = this.update_in(cx, |d, window, cx| {
                if d.keychain.is_some() {
                    let focus_filter = list.as_ref().is_ok_and(|ids| ids.len() > 5);
                    d.keychain = Some(Some(list));
                    if focus_filter {
                        d.keychain_filter.read(cx).focus(window);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Exports a Keychain certificate and takes it as this gateway's.
    fn use_keychain_cert(&mut self, der: Vec<u8>, window: &mut Window, cx: &mut Context<Self>) {
        if self.exporting {
            return;
        }
        self.exporting = true;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { crate::cert_store::export(&der) })
                .await;
            let _ = this.update_in(cx, |d, window, cx| {
                use base64::Engine;
                let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
                d.exporting = false;
                match res {
                    Err(e) => d.error = Some(format!("{}.", capitalize(e))),
                    Ok(x) => match d.kind {
                        Kind::Fortivpn => match &x.key_pem {
                            Some(key) => {
                                d.secrets.cert = b64(x.cert_pem.as_bytes());
                                d.secrets.key = b64(key.as_bytes());
                                d.secrets.cert_label = x.label;
                                d.cert_from_keychain = true;
                                d.keychain = None;
                                window.focus(&d.focus);
                            }
                            None => {
                                d.error = Some(
                                    "macOS no deja sacar la clave de este certificado en el formato que necesita \
                                     openfortivpn (PEM). Expórtalo a .p12 desde Acceso a Llaveros y convierte \
                                     certificado y clave a PEM."
                                        .into(),
                                )
                            }
                        },
                        Kind::Ipsec => {
                            d.ipsec_files.p12 = b64(&x.p12);
                            d.set_input("cert_password", &x.password, cx);
                            d.secrets.cert_label = x.label;
                            d.cert_from_keychain = true;
                            d.keychain = None;
                            window.focus(&d.focus);
                        }
                        Kind::Openvpn => {
                            d.secrets.cert = b64(&x.p12);
                            d.set_input("key_password", &x.password, cx);
                            d.secrets.cert_label = x.label;
                            d.cert_from_keychain = true;
                            d.keychain = None;
                            window.focus(&d.focus);
                        }
                        _ => {
                            d.secrets.cert = b64(&x.p12);
                            d.set_input("cert_password", &x.password, cx);
                            d.secrets.cert_label = x.label;
                            d.cert_from_keychain = true;
                            d.keychain = None;
                            window.focus(&d.focus);
                        }
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Takes a VPN configuration (from a file in `dir`, or pasted when `dir` is `None`).
    fn take_config(
        &mut self,
        text: String,
        dir: Option<&std::path::Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let wg = self.kind == Kind::Wireguard;
        if wg {
            match rusty_vmm::vpn::validate(&text, true) {
                Ok(()) => {
                    self.set_wireguard(WgDoc::parse(&text), window, cx);
                    self.notice = Some(format!(
                        "Importada: {}. Revisa la interfaz y los pares, y guarda.",
                        rusty_vmm::vpn::summary(&text)
                    ));
                    self.error = None;
                }
                Err(e) => self.error = Some(format!("No se puede usar: {e}.")),
            }
            cx.notify();
            return;
        }
        let result = rusty_vmm::vpn::validate(&text, false).and_then(|()| {
            let (inlined, creds) = rusty_vmm::vpn::inline_ovpn(&text, dir)?;
            let clean = rusty_vmm::vpn::sanitize_ovpn(&inlined, false)?;
            Ok((clean, creds))
        });
        match result {
            Ok((config, creds)) => {
                if let Some((user, pass)) = creds {
                    self.value.update(cx, |i, cx| {
                        i.set_text(user);
                        cx.notify();
                    });
                    self.password.update(cx, |i, cx| {
                        i.set_text(pass);
                        cx.notify();
                    });
                    self.clear_password = false;
                }
                self.imported = Some((self.kind, config));
                self.notice = None;
                self.error = None;
            }
            Err(e) => self.error = Some(format!("No se puede usar: {e}.")),
        }
        cx.notify();
    }

    fn import_config_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                if self.kind == Kind::Wireguard {
                    "Importar .conf de WireGuard"
                } else {
                    "Importar .ovpn"
                }
                .into(),
            ),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(p) = paths.first().cloned()
            {
                let parent = p.parent().map(std::path::Path::to_path_buf);
                let read = cx
                    .background_executor()
                    .spawn(async move { std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display())) })
                    .await;
                let _ = this.update_in(cx, |d, window, cx| match read {
                    Ok(text) => d.take_config(text, parent.as_deref(), window, cx),
                    Err(e) => {
                        d.error = Some(e);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn paste_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match cx.read_from_clipboard().and_then(|c| c.text()) {
            Some(text) => self.take_config(text, None, window, cx),
            None => {
                self.error = Some("El portapapeles no tiene texto.".into());
                cx.notify();
            }
        }
    }
}

fn capitalize(mut e: String) -> String {
    if let Some(c) = e.get_mut(0..1) {
        c.make_ascii_uppercase();
    }
    e.trim_end_matches('.').to_string()
}

fn close(ws: &WeakEntity<Workspace>, window: &mut Window, cx: &mut App) {
    if let Some(ws) = ws.upgrade() {
        ws.update(cx, |ws, cx| ws.close_modal(window, cx));
    }
}

fn field(label: impl Into<SharedString>, child: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(to_hsla(theme().muted))
                .child(label.into()),
        )
        .child(child)
}

/// A field with a short explanation under it.
fn field_hint(label: impl Into<SharedString>, child: impl IntoElement, hint: &'static str) -> Div {
    field(
        label,
        div().flex().flex_col().gap(px(6.)).child(child).child(note(hint)),
    )
}

fn note(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(11.5))
        .text_color(to_hsla(theme().muted))
        .child(text.into())
}

/// A titled group of fields, like the cards of the settings sheet.
fn section(title: &'static str, body: Div) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(crate::ui::section_heading(title))
        .child(
            crate::ui::card()
                .p(px(14.))
                .gap(px(14.))
                .child(body.flex().flex_col().gap(px(14.))),
        )
}

impl Focusable for GatewayDialog {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

// ---- pages ---------------------------------------------------------------------

impl GatewayDialog {
    /// A row of chips to pick one of `choices` (value, label).
    fn choices(
        &self,
        id: &'static str,
        choices: &[(&'static str, &'static str)],
        current: &str,
        pick: fn(&mut Self, &'static str),
        cx: &mut Context<Self>,
    ) -> Div {
        choices
            .iter()
            .fold(div().flex().flex_wrap().gap(px(6.)), |d, &(value, label)| {
                d.child(
                    crate::ui::chip(SharedString::from(format!("{id}-{value}")), label, current == value).on_click(
                        cx.listener(move |d, _, _, cx| {
                            pick(d, value);
                            d.error = None;
                            cx.notify();
                        }),
                    ),
                )
            })
    }

    /// A switch row that flips one option.
    fn toggle(
        &self,
        id: &'static str,
        on: bool,
        title: &'static str,
        subtitle: &'static str,
        flip: fn(&mut Self),
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        crate::ui::switch_row(id, on, title, Some(subtitle)).on_click(cx.listener(move |d, _, _, cx| {
            flip(d);
            d.error = None;
            cx.notify();
        }))
    }

    /// "Disconnect when unused" choices.
    fn idle_field(&self, cx: &mut Context<Self>) -> Div {
        let mut choices = vec![0, 15, 60, 240, 480];
        if !choices.contains(&self.idle_minutes) {
            choices.push(self.idle_minutes);
            choices.sort_unstable();
        }
        let chips = choices.into_iter().fold(div().flex().flex_wrap().gap(px(6.)), |d, m| {
            let label = match m {
                0 => "Nunca".to_string(),
                m if m % 60 == 0 => format!("{} h", m / 60),
                m => format!("{m} min"),
            };
            d.child(
                crate::ui::chip(
                    SharedString::from(format!("gw-idle-{m}")),
                    label,
                    self.idle_minutes == m,
                )
                .on_click(cx.listener(move |d, _, _, cx| {
                    d.idle_minutes = m;
                    cx.notify();
                })),
            )
        });
        field_hint(
            "Desconectar si no se usa",
            chips,
            "Tiempo sin ninguna conexión abierta por la VPN. Vuelve a conectar sola al abrir un perfil que la use.",
        )
    }

    fn password_field(&self, label: &'static str, cx: &mut Context<Self>) -> Div {
        let has_saved = self.effective_has_password();
        field(
            label,
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().child(self.password.clone()))
                .when(has_saved, |d| {
                    d.child(
                        crate::ui::btn("gw-pw-clear", "Borrar", crate::ui::ButtonKind::Secondary)
                            .tooltip(crate::ui::tooltip("Borrar la contraseña guardada en el Llavero"))
                            .on_click(cx.listener(|d, _, _, cx| {
                                d.clear_password = true;
                                d.password.update(cx, |i, cx| {
                                    i.set_text("");
                                    i.set_placeholder("Contraseña");
                                    cx.notify();
                                });
                                cx.notify();
                            })),
                    )
                }),
        )
    }

    /// A button that imports a file, and what is there now.
    fn file_row(
        &self,
        id: &'static str,
        label: &'static str,
        target: FileTarget,
        status: String,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(
                crate::ui::btn(id, label, crate::ui::ButtonKind::Secondary)
                    .on_click(cx.listener(move |d, _, _, cx| d.import_file_into(target, cx))),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(to_hsla(theme().muted))
                    .child(status),
            )
    }

    /// The client certificate: where it comes from, and the buttons to choose
    /// one from the Keychain or import a file. `has` says whether there is one.
    fn client_cert(&self, has: bool, file_label: &'static str, file: FileTarget, cx: &mut Context<Self>) -> Div {
        let t = theme();
        let status = if self.exporting {
            "Exportando del Llavero… (macOS puede pedir permiso)".to_string()
        } else if !has {
            "Sin certificado".to_string()
        } else if self.secrets.cert_label.is_empty() {
            "Certificado guardado".to_string()
        } else {
            self.secrets.cert_label.clone()
        };
        let busy = self.exporting;
        let status_label = div()
            .id("cert-status-label")
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .text_ellipsis()
            .whitespace_nowrap()
            .text_size(px(12.5))
            .text_color(to_hsla(if has { t.foreground } else { t.muted }))
            .child(status.clone())
            .when(has, |d| d.tooltip(crate::ui::tooltip(status)));
        let keychain_btn = crate::ui::btn(
            "cert-keychain",
            if busy { "Exportando…" } else { "Elegir del Llavero…" },
            crate::ui::ButtonKind::Secondary,
        )
        .tooltip(crate::ui::tooltip(
            "Certificados electrónicos instalados en el Mac (FNMT, de la empresa…)",
        ))
        .when(busy, |d| d.opacity(0.55).cursor_default())
        .on_click(cx.listener(|d, _, window, cx| d.toggle_keychain(window, cx)));
        let file_btn = crate::ui::btn("cert-file", file_label, crate::ui::ButtonKind::Ghost)
            .when(busy, |d| d.opacity(0.55).cursor_default())
            .on_click(cx.listener(move |d, _, _, cx| d.import_file_into(file, cx)));
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(crate::ui::icon(
                        "key",
                        13.,
                        to_hsla(if has { t.accent } else { t.muted }),
                    ))
                    .child(status_label),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(keychain_btn)
                    .child(file_btn)
                    .when(has, |d| {
                        d.child(
                            crate::ui::btn("cert-clear", "Quitar", crate::ui::ButtonKind::Ghost)
                                .when(busy, |d| d.opacity(0.55).cursor_default())
                                .on_click(cx.listener(|d, _, _, cx| d.clear_client_cert(cx))),
                        )
                    }),
            )
    }

    /// Modal overlay listing the macOS Keychain's client certificates.
    fn render_keychain_picker(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let list = self.keychain.as_ref()?;
        let t = theme();
        let busy = self.exporting;
        let query = self.keychain_filter.read(cx).text().trim().to_lowercase();
        let show_filter = matches!(list, Some(Ok(ids)) if ids.len() > 5);

        let body: AnyElement = match list {
            None => div()
                .px(px(18.))
                .py(px(16.))
                .child(note("Leyendo el Llavero…"))
                .into_any_element(),
            Some(Err(e)) => div()
                .px(px(18.))
                .py(px(16.))
                .text_size(px(12.))
                .text_color(to_hsla(t.ansi[1]))
                .child(e.clone())
                .into_any_element(),
            Some(Ok(ids)) if ids.is_empty() => div()
                .px(px(18.))
                .py(px(16.))
                .child(note(
                    "No hay certificados con clave privada en el Llavero. Instala el tuyo (doble clic en el .p12) \
                     y vuelve a abrir la lista.",
                ))
                .into_any_element(),
            Some(Ok(ids)) => {
                let filtered: Vec<_> = ids
                    .iter()
                    .filter(|id| {
                        query.is_empty()
                            || id.label.to_lowercase().contains(&query)
                            || id.detail.to_lowercase().contains(&query)
                            || id.expires.contains(&query)
                    })
                    .collect();
                if filtered.is_empty() {
                    div()
                        .px(px(18.))
                        .py(px(16.))
                        .child(note("Ningún certificado coincide con el filtro."))
                        .into_any_element()
                } else {
                    filtered
                        .into_iter()
                        .enumerate()
                        .fold(
                            div()
                                .id("cert-picker-list")
                                .flex_1()
                                .min_h(px(120.))
                                .max_h(px(320.))
                                .overflow_y_scroll()
                                .py(px(6.))
                                .flex()
                                .flex_col(),
                            |d, (i, id)| {
                                let der = id.der.clone();
                                let expiry = if id.expires.is_empty() {
                                    None
                                } else if id.expired {
                                    Some((format!("Caducado · {}", id.expires), to_hsla(t.ansi[1])))
                                } else {
                                    Some((format!("Válido hasta {}", id.expires), to_hsla(t.muted)))
                                };
                                let subtitle = match (id.detail.is_empty(), expiry) {
                                    (false, Some((exp, color))) => Some(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .text_ellipsis()
                                                    .text_size(px(11.5))
                                                    .text_color(to_hsla(t.muted))
                                                    .child(id.detail.clone()),
                                            )
                                            .child(div().flex_none().text_size(px(11.)).text_color(color).child(exp)),
                                    ),
                                    (false, None) => Some(note(id.detail.clone())),
                                    (true, Some((exp, color))) => {
                                        Some(div().text_size(px(11.)).text_color(color).child(exp))
                                    }
                                    (true, None) => None,
                                };
                                d.when(i > 0, |d| d.child(crate::ui::divider())).child(
                                    div()
                                        .id(("cert-id", i))
                                        .px(px(18.))
                                        .py(px(9.))
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .when(!busy, |d| d.cursor_pointer().hover(|d| d.bg(to_hsla(t.surface_hover))))
                                        .when(busy, |d| d.opacity(0.55).cursor_default())
                                        .child(
                                            div()
                                                .w_full()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .text_size(px(12.5))
                                                .text_color(to_hsla(if id.expired { t.muted } else { t.foreground }))
                                                .child(id.label.clone()),
                                        )
                                        .when_some(subtitle, |d, sub| d.child(sub))
                                        .on_click(cx.listener(move |d, _, window, cx| {
                                            d.use_keychain_cert(der.clone(), window, cx);
                                        })),
                                )
                            },
                        )
                        .into_any_element()
                }
            }
        };

        let sheet = crate::ui::sheet_frame(460.)
            .id("cert-picker-dialog")
            .child(
                div()
                    .px(px(18.))
                    .pt(px(15.))
                    .pb(px(11.))
                    .border_b_1()
                    .border_color(crate::theme::hairline(t))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Certificados del Llavero"),
                            )
                            .child(note(if busy {
                                "Exportando del Llavero… (macOS puede pedir permiso)"
                            } else {
                                "Elige el certificado electrónico para esta VPN."
                            })),
                    )
                    .when(show_filter, |d| d.child(self.keychain_filter.clone())),
            )
            .child(body)
            .when_some(self.error.clone(), |d, e| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(18.))
                        .py(px(8.))
                        .border_t_1()
                        .border_color(to_hsla(t.ansi[1]).opacity(0.3))
                        .bg(to_hsla(t.ansi[1]).opacity(0.08))
                        .text_size(px(12.))
                        .text_color(to_hsla(t.ansi[1]))
                        .child(e),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(18.))
                    .py(px(12.))
                    .border_t_1()
                    .border_color(crate::theme::hairline(t))
                    .child(div().flex_1())
                    .child(
                        crate::ui::btn("cert-picker-cancel", "Cancelar", crate::ui::ButtonKind::Ghost)
                            .when(busy, |d| d.opacity(0.55).cursor_default())
                            .on_click(cx.listener(|d, _, window, cx| {
                                if !d.exporting {
                                    d.keychain = None;
                                    window.focus(&d.focus);
                                    cx.notify();
                                }
                            })),
                    ),
            );

        Some(
            div()
                .id("cert-picker-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(black().opacity(0.45))
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|d, _, window, cx| {
                        if !d.exporting {
                            d.keychain = None;
                            window.focus(&d.focus);
                            cx.notify();
                        }
                    }),
                )
                .child(sheet),
        )
    }

    fn page_general(&mut self, cx: &mut Context<Self>) -> Div {
        let t = theme();
        let mut colors = div().flex().items_center().gap(px(8.)).child(
            div()
                .id("gw-color-none")
                .size(px(22.))
                .rounded_full()
                .cursor_pointer()
                .border_1()
                .border_color(if self.color.is_none() {
                    to_hsla(t.foreground)
                } else {
                    crate::theme::hairline_strong(t)
                })
                .flex()
                .items_center()
                .justify_center()
                .child(crate::ui::icon("close", 11., to_hsla(t.muted)))
                .on_click(cx.listener(|d, _, _, cx| {
                    d.color = None;
                    cx.notify();
                })),
        );
        for c in COLORS {
            let on = self.color.as_deref() == Some(c);
            colors = colors.child(
                div()
                    .id(SharedString::from(format!("gw-color-{c}")))
                    .size(px(22.))
                    .rounded_full()
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(to_hsla(color_by_name(c)))
                    .when(on, |d| {
                        d.border_2().border_color(to_hsla(t.foreground)).child(crate::ui::icon(
                            "check",
                            11.,
                            to_hsla(t.background),
                        ))
                    })
                    .on_click(cx.listener(move |d, _, _, cx| {
                        d.color = Some(c.to_string());
                        cx.notify();
                    })),
            );
        }
        let folder = folder_selector_control(
            "gw-folder-picker",
            self.group.as_deref(),
            &self.groups,
            |d: &mut Self, window, cx| {
                d.folder_picker = Some(FolderPicker::new(d.group.clone()));
                d.keychain = None;
                window.focus(&d.focus);
                cx.notify();
            },
            |d: &mut Self, cx| {
                d.group = None;
                cx.notify();
            },
            cx,
        );
        let body = div()
            .child(field("Nombre", self.name.clone()))
            .child(field("Carpeta", folder))
            .when(!self.kind.is_vpn(), |d| {
                d.child(field_hint(self.kind.field(), self.value.clone(), self.kind.hint()))
            })
            .when(self.kind.is_vpn(), |d| d.child(self.idle_field(cx)))
            .child(field("Color", colors));
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(section("GENERAL", body))
            .when(self.kind.is_vpn(), |d| d.child(note(self.kind.hint())))
            .child(note(
                "Las claves de los servidores alcanzados por este gateway se guardan aparte, porque la misma dirección puede ser otra máquina en cada red.",
            ))
    }

    /// Import buttons and what was imported.
    fn config_import(&self, cx: &mut Context<Self>) -> Div {
        let t = theme();
        let summary = match &self.imported {
            Some((k, c)) if *k == self.kind => Some(format!("Importada: {}", rusty_vmm::vpn::summary(c))),
            _ => match &self.saved_config {
                Some((k, s)) if *k == self.kind => Some(format!("Guardada: {s}")),
                _ => None,
            },
        };
        let status = if self.loading_secrets {
            Some("Comprobando Llavero…".to_string())
        } else if self.kind == Kind::Wireguard {
            self.notice.clone()
        } else {
            Some(summary.unwrap_or_else(|| "Sin configuración todavía.".into()))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        crate::ui::btn("gw-import", "Importar archivo…", crate::ui::ButtonKind::Secondary)
                            .on_click(cx.listener(|d, _, window, cx| d.import_config_file(window, cx))),
                    )
                    .child(
                        crate::ui::btn("gw-paste", "Pegar", crate::ui::ButtonKind::Secondary)
                            .on_click(cx.listener(|d, _, window, cx| d.paste_config(window, cx))),
                    ),
            )
            .when_some(status, |d, s| {
                d.child(div().text_size(px(12.)).text_color(to_hsla(t.foreground)).child(s))
            })
    }

    // -- WireGuard

    fn page_wg_interface(&mut self, cx: &mut Context<Self>) -> Div {
        let t = theme();
        let public = rusty_vmm::vpn::wg_public_key(self.inputs["wg_private"].read(cx).text());
        let key_row = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().child(self.input("wg_private")))
            .child(
                crate::ui::btn("wg-genkey", "Generar", crate::ui::ButtonKind::Secondary)
                    .tooltip(crate::ui::tooltip("Crea un par de claves nuevo, como wg genkey"))
                    .on_click(cx.listener(|d, _, _, cx| match rusty_vmm::vpn::wg_generate_key() {
                        Ok(k) => {
                            d.copied_pub = false;
                            d.set_input("wg_private", &k, cx);
                            cx.notify();
                        }
                        Err(e) => {
                            d.error = Some(e);
                            cx.notify();
                        }
                    })),
            );
        let copied = self.copied_pub;
        let public_row = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .font_family(crate::theme::mono_font())
                    .text_size(px(12.))
                    .text_color(to_hsla(if public.is_some() { t.foreground } else { t.muted }))
                    .child(public.clone().unwrap_or_else(|| "—".into())),
            )
            .when_some(public, |d, k| {
                d.child(
                    crate::ui::btn(
                        "wg-copy-pub",
                        if copied { "Copiada" } else { "Copiar" },
                        crate::ui::ButtonKind::Ghost,
                    )
                    .when(copied, |d| d.text_color(to_hsla(t.accent)))
                    .tooltip(crate::ui::tooltip(
                        "Copia la clave pública para darla de alta en el servidor",
                    ))
                    .on_click(cx.listener(move |d, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(k.clone()));
                        d.copied_pub = true;
                        cx.notify();
                        cx.spawn(async move |this, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(1500))
                                .await;
                            let _ = this.update(cx, |d, cx| {
                                d.copied_pub = false;
                                cx.notify();
                            });
                        })
                        .detach();
                    })),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(section(
                "CONFIGURACIÓN",
                div().child(field_hint(
                    "Archivo .conf",
                    self.config_import(cx),
                    "Importar rellena estos campos y los pares. Lo que guardas es lo que ves aquí.",
                )),
            ))
            .child(section(
                "INTERFAZ",
                div()
                    .child(field("Clave privada", key_row))
                    .child(field_hint(
                        "Clave pública",
                        public_row,
                        "Se calcula de la privada: es la que hay que dar de alta en el servidor.",
                    ))
                    .child(field_hint(
                        "Direcciones",
                        self.input("wg_address"),
                        "Separadas por comas, con prefijo.",
                    ))
                    .child(field_hint(
                        "Servidores DNS",
                        self.input("wg_dns"),
                        "Direcciones IP y, si quieres, dominios de búsqueda.",
                    ))
                    .child(
                        div()
                            .flex()
                            .gap(px(12.))
                            .child(div().flex_1().child(field("MTU", self.input("wg_mtu"))))
                            .child(div().flex_1().child(field("Puerto de escucha", self.input("wg_port")))),
                    ),
            ))
    }

    fn page_wg_peers(&mut self, cx: &mut Context<Self>) -> Div {
        let t = theme();
        let mut col = div().flex().flex_col().gap(px(16.));
        if self.peers.is_empty() {
            col = col.child(note("Sin pares todavía. Importa una configuración o añade uno."));
        }
        for (i, p) in self.peers.iter().enumerate() {
            let card = crate::ui::card()
                .p(px(14.))
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_hsla(t.foreground))
                                .child(format!("Par {}", i + 1)),
                        )
                        .child(
                            crate::ui::btn(("wg-peer-del", i), "Quitar", crate::ui::ButtonKind::Ghost).on_click(
                                cx.listener(move |d, _, window, cx| {
                                    if i < d.peers.len() {
                                        d.peers.remove(i);
                                    }
                                    window.focus(&d.focus);
                                    cx.notify();
                                }),
                            ),
                        ),
                )
                .child(field("Clave pública", p.public_key.clone()))
                .child(field_hint(
                    "IP permitidas",
                    p.allowed_ips.clone(),
                    "Redes que van por este par. 0.0.0.0/0, ::/0 para todo.",
                ))
                .child(field("Endpoint", p.endpoint.clone()))
                .child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .child(field("Clave precompartida", p.preshared_key.clone())),
                        )
                        .child(div().w(px(150.)).child(field("Keepalive (s)", p.keepalive.clone()))),
                );
            col = col.child(card);
        }
        col.child(div().child(
            crate::ui::btn("wg-peer-add", "Añadir par", crate::ui::ButtonKind::Secondary).on_click(cx.listener(
                |d, _, window, cx| {
                    let peer = PeerInputs::new(&WgPeer::default(), cx);
                    d.subscribe_peer(&peer, window, cx);
                    peer.public_key.read(cx).focus(window);
                    d.peers.push(peer);
                    cx.notify();
                },
            )),
        ))
    }

    // -- OpenVPN

    fn page_ovpn_profile(&mut self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(section(
                "PERFIL",
                div().child(field_hint(
                    "Archivo .ovpn",
                    self.config_import(cx),
                    "Los certificados y claves que nombra se guardan dentro, en el Llavero.",
                )),
            ))
            .child(section(
                "CREDENCIALES",
                div()
                    .child(field("Usuario", self.value.clone()))
                    .child(self.password_field("Contraseña", cx))
                    .when(!(self.ovpn.cert && self.cert_from_keychain), |d| {
                        d.child(field_hint(
                            "Contraseña de la clave privada",
                            self.input("key_password"),
                            "Solo si la clave privada del perfil o del .p12 está cifrada.",
                        ))
                    }),
            ))
            .child(section("CERTIFICADO", {
                let mut cert = div().child(self.toggle(
                    "ovpn-cert",
                    self.ovpn.cert,
                    "Usar otro certificado de cliente",
                    "Sustituye al certificado y la clave del .ovpn: tu certificado electrónico del Llavero o un .p12.",
                    |d| {
                        d.ovpn.cert = !d.ovpn.cert;
                        if !d.ovpn.cert {
                            d.keychain = None;
                        }
                    },
                    cx,
                ));
                if self.ovpn.cert {
                    cert = cert.child(self.client_cert(
                        !self.secrets.cert.is_empty(),
                        "Importar archivo (.p12 o .pfx)…",
                        FileTarget::ClientCert,
                        cx,
                    ));
                    if self.cert_from_keychain && !self.secrets.cert.is_empty() {
                        cert = cert.child(note(
                            "La contraseña del certificado del Llavero se gestiona automáticamente.",
                        ));
                    }
                }
                cert
            }))
    }

    fn page_ovpn_connection(&mut self, cx: &mut Context<Self>) -> Div {
        let proto = self.choices(
            "ovpn-proto",
            &[("", "Del perfil"), ("udp", "UDP"), ("tcp", "TCP")],
            &self.ovpn.proto.clone(),
            |d, v| d.ovpn.proto = v.into(),
            cx,
        );
        let ipv6 = self.toggle(
            "ovpn-no-ipv6",
            self.ovpn.no_ipv6,
            "Ignorar IPv6 del servidor",
            "No usa las direcciones ni rutas IPv6 que envía el servidor.",
            |d| d.ovpn.no_ipv6 = !d.ovpn.no_ipv6,
            cx,
        );
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(section(
                "SERVIDOR",
                div()
                    .child(field_hint(
                        "Servidor",
                        self.input("ovpn_server"),
                        "Sustituye a los servidores (remote) del perfil.",
                    ))
                    .child(field("Protocolo", proto))
                    .child(field_hint(
                        "Tiempo de espera por servidor (s)",
                        self.input("ovpn_timeout"),
                        "Cuánto espera a cada servidor antes de probar el siguiente.",
                    )),
            ))
            .child(section(
                "TÚNEL",
                div().child(field("MTU del túnel", self.input("ovpn_mtu"))).child(ipv6),
            ))
    }

    fn page_ovpn_security(&mut self, cx: &mut Context<Self>) -> Div {
        let tls = self.choices(
            "ovpn-tls",
            &[
                ("", "Del perfil"),
                ("1.0", "1.0"),
                ("1.1", "1.1"),
                ("1.2", "1.2"),
                ("1.3", "1.3"),
            ],
            &self.ovpn.tls_min.clone(),
            |d, v| d.ovpn.tls_min = v.into(),
            cx,
        );
        let legacy = self.toggle(
            "ovpn-legacy",
            self.ovpn.legacy,
            "Permitir cifrados antiguos",
            "BF-CBC, canales CBC y certificados débiles, para servidores antiguos (nivel «inseguro» de OpenVPN Connect).",
            |d| d.ovpn.legacy = !d.ovpn.legacy,
            cx,
        );
        let compression = self.toggle(
            "ovpn-comp",
            self.ovpn.compression,
            "Permitir compresión",
            "Solo si el servidor la exige: la compresión con cifrado puede filtrar datos (VORACLE).",
            |d| d.ovpn.compression = !d.ovpn.compression,
            cx,
        );
        section(
            "TLS",
            div()
                .child(field("Versión mínima de TLS", tls))
                .child(legacy)
                .child(compression),
        )
    }

    // -- openconnect

    fn page_oc_server(&mut self, cx: &mut Context<Self>) -> Div {
        let protocols =
            rusty_vmm::vpn::OPENCONNECT_PROTOCOLS
                .iter()
                .fold(div().flex().flex_wrap().gap(px(6.)), |d, (p, label)| {
                    let p: &'static str = p;
                    d.child(
                        crate::ui::chip(SharedString::from(format!("gwp-{p}")), *label, self.protocol == p).on_click(
                            cx.listener(move |d, _, _, cx| {
                                d.protocol = p;
                                cx.notify();
                            }),
                        ),
                    )
                });
        section(
            "SERVIDOR",
            div()
                .child(field("Protocolo", protocols))
                .child(field("Servidor", self.value.clone()))
                .child(field("Grupo (opcional)", self.extra.clone()))
                .child(field_hint(
                    "Grupo de usuario (opcional)",
                    self.input("usergroup"),
                    "GlobalProtect: portal o gateway para conectar directamente a uno. AnyConnect: la ruta del grupo.",
                )),
        )
    }

    fn page_oc_auth(&mut self, cx: &mut Context<Self>) -> Div {
        let saml_capable = self.protocol == "anyconnect";
        let saml = saml_capable && self.saml;
        let mut login = div();
        if saml_capable {
            login = login.child(field(
                "Método",
                self.choices(
                    "oc-auth",
                    &[("password", "Usuario y contraseña"), ("saml", "SAML (navegador)")],
                    if self.saml { "saml" } else { "password" },
                    |d, v| d.saml = v == "saml",
                    cx,
                ),
            ));
        }
        login = login.child(field("Usuario", self.user.clone()));
        if saml {
            login = login.child(note(
                "Al conectar se abre el inicio de sesión en tu navegador (passkey, YubiKey…). \
                 El ASA debe tener activado el navegador externo para SAML (saml external-browser).",
            ));
        } else {
            login = login.child(self.password_field("Contraseña", cx));
        }
        let token_mode = self.choices(
            "oc-token",
            &[("", "Preguntar al conectar"), ("totp", "TOTP"), ("hotp", "HOTP")],
            &self.oc.token.clone(),
            |d, v| d.oc.token = v.into(),
            cx,
        );
        let mut otp = div().child(field_hint(
            "Códigos de un solo uso",
            token_mode,
            "Con la semilla del token, Rusty genera los códigos como el autenticador del móvil. Sin ella, los códigos y las aprobaciones push se piden en la pestaña al conectar.",
        ));
        if !self.oc.token.is_empty() {
            otp = otp.child(field("Semilla del token", self.input("token")));
        }
        let cert_switch = self.toggle(
            "oc-cert",
            self.oc.cert,
            "Usar certificado de cliente",
            "Para servidores que autentican el equipo o el usuario con certificado.",
            |d| {
                d.oc.cert = !d.oc.cert;
                if !d.oc.cert {
                    d.keychain = None;
                }
            },
            cx,
        );
        let mut cert = div().child(cert_switch);
        if self.oc.cert {
            let has_cert = !self.secrets.cert.is_empty();
            cert = cert.child(self.client_cert(
                has_cert,
                "Importar archivo (.p12, .pfx o .pem)…",
                FileTarget::ClientCert,
                cx,
            ));
            if self.cert_from_keychain && has_cert {
                cert = cert.child(note(
                    "La contraseña del certificado del Llavero se gestiona automáticamente. \
                     El usuario y la contraseña siguen pidiéndose si el servidor los usa.",
                ));
            } else {
                cert = cert.child(field_hint(
                    "Contraseña del certificado",
                    self.input("cert_password"),
                    "Solo si el archivo está cifrado. El usuario y la contraseña siguen pidiéndose si el servidor los usa.",
                ));
            }
        }
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(section("INICIO DE SESIÓN", login))
            .child(section("TOKEN OTP", otp))
            .child(section("CERTIFICADO", cert))
    }

    fn page_oc_security(&mut self, cx: &mut Context<Self>) -> Div {
        let insecure = self.toggle(
            "oc-insecure",
            self.oc.insecure_crypto,
            "Permitir cifrados antiguos",
            "3DES, RC4 y TLS antiguos, para concentradores viejos.",
            |d| d.oc.insecure_crypto = !d.oc.insecure_crypto,
            cx,
        );
        section(
            "CERTIFICADO DEL SERVIDOR",
            div()
                .child(field_hint(
                    "Certificado de confianza",
                    self.input("servercert"),
                    "La huella que muestra openconnect cuando el certificado no es de una CA conocida (pin-sha256:…).",
                ))
                .child(insecure),
        )
    }

    fn page_oc_advanced(&mut self, cx: &mut Context<Self>) -> Div {
        let mut os_choices: Vec<(&'static str, &'static str)> = vec![("", "Linux (predeterminado)")];
        os_choices.extend(
            rusty_vmm::vpn::OPENCONNECT_OS
                .iter()
                .filter(|(o, _)| *o != "linux-64")
                .copied(),
        );
        let os = self.choices("oc-os", &os_choices, &self.oc.os.clone(), |d, v| d.oc.os = v.into(), cx);
        let dtls = self.toggle(
            "oc-no-dtls",
            self.oc.no_dtls,
            "Solo TLS (sin DTLS/UDP)",
            "Para redes que bloquean UDP o lo pierden: más lento pero más fiable.",
            |d| d.oc.no_dtls = !d.oc.no_dtls,
            cx,
        );
        let ipv6 = self.toggle(
            "oc-no-ipv6",
            self.oc.no_ipv6,
            "Sin IPv6 en el túnel",
            "No pide direcciones IPv6 al servidor.",
            |d| d.oc.no_ipv6 = !d.oc.no_ipv6,
            cx,
        );
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(section(
                "IDENTIDAD DEL CLIENTE",
                div()
                    .child(field_hint(
                        "Sistema operativo",
                        os,
                        "El que se comunica al servidor, para políticas HIP/posture que solo aceptan ciertos sistemas.",
                    ))
                    .child(field("Versión del cliente", self.input("version_string")))
                    .child(field_hint(
                        "User-Agent",
                        self.input("useragent"),
                        "Para servidores que solo aceptan el cliente oficial (p. ej. «AnyConnect Darwin_i386 5.1.04052»).",
                    ))
                    .child(field("Nombre del equipo", self.input("local_hostname"))),
            ))
            .child(section(
                "TÚNEL",
                div().child(dtls).child(field("MTU", self.input("oc_mtu"))).child(ipv6),
            ))
    }

    // -- FortiGate

    fn page_forti_server(&mut self, _cx: &mut Context<Self>) -> Div {
        section(
            "SERVIDOR",
            div()
                .child(field_hint(
                    "Servidor",
                    self.value.clone(),
                    "Con el puerto si no es el 443, como en FortiClient.",
                ))
                .child(field_hint(
                    "Realm (opcional)",
                    self.input("realm"),
                    "La parte final de la URL de FortiClient (vpn.empresa.com:10443/realm).",
                )),
        )
    }

    fn page_forti_auth(&mut self, cx: &mut Context<Self>) -> Div {
        let mut login = div().child(field(
            "Método",
            self.choices(
                "forti-auth",
                &[("password", "Usuario y contraseña"), ("saml", "SAML (navegador)")],
                if self.saml { "saml" } else { "password" },
                |d, v| d.saml = v == "saml",
                cx,
            ),
        ));
        if self.saml {
            login = login.child(note(
                "Al conectar se abre el inicio de sesión en tu navegador (passkey, YubiKey…). \
                 El FortiGate debe redirigir a 127.0.0.1:8020, como para FortiClient.",
            ));
        } else {
            let push = self.toggle(
                "forti-no-push",
                self.forti.no_ftm_push,
                "Escribir el código de FortiToken",
                "En vez de esperar la aprobación push en el móvil. Los códigos se piden en la pestaña al conectar.",
                |d| d.forti.no_ftm_push = !d.forti.no_ftm_push,
                cx,
            );
            login = login
                .child(field("Usuario", self.user.clone()))
                .child(self.password_field("Contraseña", cx))
                .child(push);
        }
        let cert_switch = self.toggle(
            "forti-cert",
            self.forti.cert,
            "Usar certificado de cliente",
            "Si el FortiGate pide certificado además de (o en vez de) la contraseña.",
            |d| {
                d.forti.cert = !d.forti.cert;
                if !d.forti.cert {
                    d.keychain = None;
                }
            },
            cx,
        );
        let mut cert = div().child(cert_switch);
        if self.forti.cert {
            let has_cert = !self.secrets.cert.is_empty();
            let has_key = !self.secrets.key.is_empty();
            let key_status = if has_key {
                "Clave privada guardada"
            } else if has_cert {
                "Falta importar la clave privada"
            } else {
                "Sin clave privada"
            };
            let busy = self.exporting;
            cert = cert
                .child(self.client_cert(has_cert, "Certificado (.pem o .crt)…", FileTarget::ClientCert, cx))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            crate::ui::btn(
                                "forti-key-import",
                                "Clave privada (.key o .pem)…",
                                crate::ui::ButtonKind::Ghost,
                            )
                            .when(busy, |d| d.opacity(0.55).cursor_default())
                            .on_click(cx.listener(|d, _, _, cx| d.import_file_into(FileTarget::ClientKey, cx))),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(to_hsla(if has_cert && !has_key {
                                    theme().ansi[1]
                                } else {
                                    theme().muted
                                }))
                                .child(key_status),
                        ),
                )
                .child(note(
                    "Del Llavero se toman certificado y clave a la vez. Desde archivos, en PEM \
                     (de un .p12: openssl pkcs12 -in cert.p12 -nokeys / -nocerts -nodes).",
                ));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(section("INICIO DE SESIÓN", login))
            .child(section("CERTIFICADO", cert))
    }

    fn page_forti_security(&mut self, cx: &mut Context<Self>) -> Div {
        let tls = self.choices(
            "forti-tls",
            &[
                ("", "Predeterminada"),
                ("1.0", "1.0"),
                ("1.1", "1.1"),
                ("1.2", "1.2"),
                ("1.3", "1.3"),
            ],
            &self.forti.min_tls.clone(),
            |d, v| d.forti.min_tls = v.into(),
            cx,
        );
        let seclevel = self.toggle(
            "forti-seclevel",
            self.forti.seclevel1,
            "Nivel de seguridad 1 de OpenSSL",
            "Para FortiGates con claves o firmas antiguas (SHA-1, RSA de 1024 bits).",
            |d| d.forti.seclevel1 = !d.forti.seclevel1,
            cx,
        );
        let insecure = self.toggle(
            "forti-insecure",
            self.forti.insecure_ssl,
            "Permitir protocolos inseguros",
            "SSLv3/TLS antiguos y cifrados débiles, para FortiOS anteriores a 5.6.",
            |d| d.forti.insecure_ssl = !d.forti.insecure_ssl,
            cx,
        );
        section(
            "CERTIFICADO Y TLS",
            div()
                .child(field_hint(
                    "Certificado de confianza (opcional)",
                    self.extra.clone(),
                    "Huellas SHA-256 que muestra openfortivpn si el certificado no es de una CA, separadas por comas.",
                ))
                .child(field("Versión mínima de TLS", tls))
                .child(seclevel)
                .child(insecure),
        )
    }

    // -- IPsec

    fn page_ipsec_server(&mut self, cx: &mut Context<Self>) -> Div {
        let version = [("2", "IKEv2"), ("1", "IKEv1 · Cisco IPSec (XAuth)")].iter().fold(
            div().flex().flex_wrap().gap(px(6.)),
            |d, &(value, label)| {
                let current = if self.ipsec.ikev1 { "1" } else { "2" };
                d.child(
                    crate::ui::chip(
                        SharedString::from(format!("ipsec-ver-{value}")),
                        label,
                        current == value,
                    )
                    .on_click(cx.listener(move |d, _, _, cx| {
                        d.ipsec.ikev1 = value == "1";
                        d.keychain = None;
                        d.error = None;
                        d.sync_user_placeholder(cx);
                        cx.notify();
                    })),
                )
            },
        );
        section(
            "SERVIDOR",
            div()
                .child(field_hint(
                    "Tipo",
                    version,
                    if self.ipsec.ikev1 {
                        "Lo que macOS llama «Cisco IPSec»: clave de grupo más usuario y contraseña (ASA, Meraki, muchos firewalls)."
                    } else {
                        "IKEv2, como la VPN «IKEv2» de macOS y la app de strongSwan."
                    },
                ))
                .child(field("Servidor", self.value.clone()))
                .child(field_hint(
                    "Identidad del servidor (opcional)",
                    self.extra.clone(),
                    "Remote ID. Vacío: el nombre del servidor (cualquiera, con clave compartida).",
                )),
        )
    }

    fn page_ipsec_auth(&mut self, cx: &mut Context<Self>) -> Div {
        let files = &self.ipsec_files;
        let ca_status = if files.ca.is_empty() {
            "CA del sistema"
        } else {
            "CA propia"
        }
        .to_string();
        let ca = self
            .file_row("gw-ca", "Importar CA…", FileTarget::IpsecCa, ca_status, cx)
            .when(!files.ca.is_empty(), |d| {
                d.child(
                    crate::ui::btn("gw-ca-clear", "Usar CA del sistema", crate::ui::ButtonKind::Ghost).on_click(
                        cx.listener(|d, _, _, cx| {
                            d.ipsec_files.ca.clear();
                            cx.notify();
                        }),
                    ),
                )
            });
        if self.ipsec.ikev1 {
            return div().flex().flex_col().gap(px(16.)).child(section(
                "GRUPO Y USUARIO",
                div()
                    .child(field_hint(
                        "Nombre del grupo",
                        self.input("local_id"),
                        "El «Group Name» de la configuración de Cisco IPSec.",
                    ))
                    .child(field("Clave compartida del grupo", self.input("psk")))
                    .child(field("Usuario", self.user.clone()))
                    .child(self.password_field("Contraseña", cx)),
            ));
        }
        let mode = if self.ipsec.psk {
            "psk"
        } else if self.cert && self.ipsec.cert_eap {
            "certeap"
        } else if self.cert {
            "cert"
        } else {
            "eap"
        };
        let method = [
            ("eap", "Usuario y contraseña (EAP)"),
            ("cert", "Certificado"),
            ("certeap", "Certificado + usuario"),
            ("psk", "Clave compartida"),
        ]
        .iter()
        .fold(div().flex().flex_wrap().gap(px(6.)), |d, &(value, label)| {
            d.child(
                crate::ui::chip(SharedString::from(format!("ipsec-auth-{value}")), label, mode == value).on_click(
                    cx.listener(move |d, _, _, cx| {
                        d.cert = value == "cert" || value == "certeap";
                        d.ipsec.cert_eap = value == "certeap";
                        d.ipsec.psk = value == "psk";
                        d.keychain = None;
                        d.error = None;
                        d.sync_user_placeholder(cx);
                        cx.notify();
                    }),
                ),
            )
        });
        let mut creds = div().child(field("Método", method));
        match mode {
            "psk" => {
                creds = creds
                    .child(field("Clave compartida", self.input("psk")))
                    .child(field_hint(
                        "Identidad local (opcional)",
                        self.input("local_id"),
                        "Local ID. Vacío: la dirección de la VM.",
                    ));
            }
            "cert" | "certeap" => {
                let has_p12 = !files.p12.is_empty();
                creds = creds.child(field(
                    "Certificado",
                    self.client_cert(has_p12, "Importar archivo (.p12)…", FileTarget::IpsecP12, cx),
                ));
                if self.cert_from_keychain && has_p12 {
                    creds = creds.child(note(
                        "La contraseña del certificado del Llavero se gestiona automáticamente.",
                    ));
                } else {
                    creds = creds.child(field_hint(
                        "Contraseña del certificado (opcional)",
                        self.input("cert_password"),
                        "Solo si el archivo .p12 está cifrado.",
                    ));
                }
                if mode == "certeap" {
                    creds = creds
                        .child(field_hint(
                            "Identidad del certificado (opcional)",
                            self.input("local_id"),
                            "Vacío: la del certificado.",
                        ))
                        .child(field("Usuario", self.user.clone()))
                        .child(self.password_field("Contraseña", cx));
                } else {
                    creds = creds.child(field("Identidad del certificado", self.user.clone()));
                }
            }
            _ => {
                creds = creds
                    .child(field("Usuario", self.user.clone()))
                    .child(self.password_field("Contraseña", cx))
                    .child(field_hint(
                        "Identidad local (opcional)",
                        self.input("local_id"),
                        "Local ID, si el servidor espera una distinta del usuario.",
                    ));
            }
        }
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(section("CREDENCIALES", creds));
        if mode != "psk" {
            col = col.child(section(
                "CERTIFICADO DEL SERVIDOR",
                div().child(field_hint(
                    "Autoridad de certificación",
                    ca,
                    "Vacío: las CA del sistema, como un navegador.",
                )),
            ));
        }
        col
    }

    fn page_ipsec_advanced(&mut self, cx: &mut Context<Self>) -> Div {
        let mut tunnel = div()
            .child(field_hint(
                "Redes por el túnel",
                self.input("routes"),
                "Solo estas redes; el resto no sale. Vacío: todo.",
            ))
            .child(field("Intervalo DPD (s)", self.input("dpd")));
        if !self.ipsec.ikev1 {
            tunnel = tunnel.child(self.toggle(
                "ipsec-no-mobike",
                self.ipsec.no_mobike,
                "Desactivar MOBIKE",
                "Para servidores que fallan cuando cambia la dirección del cliente.",
                |d| d.ipsec.no_mobike = !d.ipsec.no_mobike,
                cx,
            ));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(section(
                "CIFRADO",
                div()
                    .child(field_hint(
                        "Propuestas IKE",
                        self.input("ike"),
                        "Cifrado-integridad-grupo DH, separadas por comas. Vacío: las de strongSwan.",
                    ))
                    .child(field_hint(
                        "Propuestas ESP",
                        self.input("esp"),
                        "Las del túnel de datos (aes256gcm16, aes256-sha256…).",
                    )),
            ))
            .child(section("TÚNEL", tunnel))
    }

    /// How many non-default options (or peers) are configured on `page`, for its tab label.
    fn page_count(&self, page: Page, cx: &App) -> usize {
        let non_empty = |k: &str| usize::from(!self.text(k, cx).is_empty());
        match (self.kind, page) {
            (Kind::Wireguard, Page::Peers) => self.peers.len(),
            (Kind::Openvpn, Page::Advanced) => {
                non_empty("ovpn_server")
                    + usize::from(!self.ovpn.proto.is_empty())
                    + non_empty("ovpn_timeout")
                    + non_empty("ovpn_mtu")
                    + usize::from(self.ovpn.no_ipv6)
            }
            (Kind::Openvpn, Page::Security) => {
                usize::from(!self.ovpn.tls_min.is_empty())
                    + usize::from(self.ovpn.legacy)
                    + usize::from(self.ovpn.compression)
            }
            (Kind::Openconnect, Page::Security) => non_empty("servercert") + usize::from(self.oc.insecure_crypto),
            (Kind::Openconnect, Page::Advanced) => {
                usize::from(!self.oc.os.is_empty())
                    + non_empty("version_string")
                    + non_empty("useragent")
                    + non_empty("local_hostname")
                    + non_empty("oc_mtu")
                    + usize::from(self.oc.no_dtls)
                    + usize::from(self.oc.no_ipv6)
            }
            (Kind::Fortivpn, Page::Security) => {
                usize::from(!self.extra.read(cx).text().trim().is_empty())
                    + usize::from(!self.forti.min_tls.is_empty())
                    + usize::from(self.forti.seclevel1)
                    + usize::from(self.forti.insecure_ssl)
            }
            (Kind::Ipsec, Page::Advanced) => {
                non_empty("ike")
                    + non_empty("esp")
                    + non_empty("routes")
                    + non_empty("dpd")
                    + usize::from(!self.ipsec.ikev1 && self.ipsec.no_mobike)
            }
            _ => 0,
        }
    }

    fn render_page(&mut self, page: Page, cx: &mut Context<Self>) -> Div {
        match (self.kind, page) {
            (_, Page::General) => self.page_general(cx),
            (Kind::Wireguard, Page::Server) => self.page_wg_interface(cx),
            (Kind::Wireguard, Page::Peers) => self.page_wg_peers(cx),
            (Kind::Openvpn, Page::Server) => self.page_ovpn_profile(cx),
            (Kind::Openvpn, Page::Advanced) => self.page_ovpn_connection(cx),
            (Kind::Openvpn, Page::Security) => self.page_ovpn_security(cx),
            (Kind::Openconnect, Page::Server) => self.page_oc_server(cx),
            (Kind::Openconnect, Page::Auth) => self.page_oc_auth(cx),
            (Kind::Openconnect, Page::Security) => self.page_oc_security(cx),
            (Kind::Openconnect, Page::Advanced) => self.page_oc_advanced(cx),
            (Kind::Fortivpn, Page::Server) => self.page_forti_server(cx),
            (Kind::Fortivpn, Page::Auth) => self.page_forti_auth(cx),
            (Kind::Fortivpn, Page::Security) => self.page_forti_security(cx),
            (Kind::Ipsec, Page::Server) => self.page_ipsec_server(cx),
            (Kind::Ipsec, Page::Auth) => self.page_ipsec_auth(cx),
            (Kind::Ipsec, Page::Advanced) => self.page_ipsec_advanced(cx),
            _ => div(),
        }
    }
}

impl Render for GatewayDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        let is_vpn = self.kind.is_vpn();
        // First the family (VPN or jump), then the types of that family.
        let family = |id: &'static str, icon: &'static str, title: &'static str, sub: &'static str, on: bool| {
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .px(px(12.))
                .py(px(9.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(8.))
                .border_1()
                .cursor_pointer()
                .when(on, |d| {
                    d.border_color(to_hsla(t.accent).opacity(0.75))
                        .bg(to_hsla(t.accent).opacity(0.12))
                })
                .when(!on, |d| {
                    d.border_color(crate::theme::hairline(t))
                        .bg(crate::theme::surface_elevated(t))
                        .hover(|d| d.bg(to_hsla(t.surface_hover)))
                })
                .child(crate::ui::icon(
                    icon,
                    16.,
                    if on { to_hsla(t.accent) } else { to_hsla(t.muted) },
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if on { to_hsla(t.foreground) } else { to_hsla(t.muted) })
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(to_hsla(t.muted))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(sub),
                        ),
                )
        };
        let families = div()
            .flex()
            .gap(px(8.))
            .child(
                family("gw-family-vpn", "key", "VPN", "Aislada en la micro-VM", is_vpn).on_click(cx.listener(
                    |d, _, window, cx| {
                        let k = d.last_vpn;
                        d.switch_kind(k, window, cx)
                    },
                )),
            )
            .child(
                family("gw-family-jump", "link", "Salto", "Proxy o servidor SSH", !is_vpn).on_click(cx.listener(
                    |d, _, window, cx| {
                        let k = d.last_jump;
                        d.switch_kind(k, window, cx)
                    },
                )),
            );
        let items: &[Kind] = if is_vpn { &Kind::VPN_KINDS } else { &Kind::PROXY_KINDS };
        let kinds = items
            .iter()
            .copied()
            .fold(div().flex().flex_wrap().gap(px(6.)), |d, k| {
                d.child(
                    crate::ui::chip(
                        SharedString::from(format!("gwk-{}", k.label())),
                        k.label(),
                        self.kind == k,
                    )
                    .when_some(k.tooltip(), |c, tip| c.tooltip(crate::ui::tooltip(tip)))
                    .on_click(cx.listener(move |d, _, window, cx| d.switch_kind(k, window, cx))),
                )
            });

        let pages = self.kind.pages();
        let page = if pages.contains(&self.page) {
            self.page
        } else {
            Page::General
        };
        let kind = self.kind;
        let tab_bar = (pages.len() > 1).then(|| {
            pages.iter().copied().fold(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .p(px(3.))
                    .rounded(px(8.))
                    .bg(to_hsla(t.background))
                    .border_1()
                    .border_color(crate::theme::hairline(t)),
                |d, p| {
                    let count = self.page_count(p, cx);
                    let label = if count > 0 {
                        format!("{} ({count})", kind.page_label(p))
                    } else {
                        kind.page_label(p).to_string()
                    };
                    d.child(
                        crate::ui::chip(("gw-page", p as usize), label, p == page)
                            .h(px(24.))
                            .on_click(cx.listener(move |d, _, window, cx| {
                                d.page = p;
                                d.keychain = None;
                                window.focus(&d.focus);
                                cx.notify();
                            })),
                    )
                },
            )
        });

        let delete_gw = self.original_gateway.clone();
        let body = self.render_page(page, cx);
        let save_busy = self.saving || self.loading_secrets || self.exporting;
        let save_label = if self.saving {
            "Guardando…"
        } else if self.loading_secrets {
            "Cargando…"
        } else if self.exporting {
            "Exportando…"
        } else {
            "Guardar"
        };
        let picker_overlay = self.render_keychain_picker(cx);
        let show_main_error = picker_overlay.is_none();
        let folder_overlay = self.folder_picker.as_ref().map(|picker| {
            render_folder_picker(
                "Elegir carpeta",
                &self.groups,
                None,
                picker,
                |d: &mut GatewayDialog| &mut d.folder_picker,
                |d: &mut GatewayDialog, chosen| d.group = chosen,
                cx,
            )
        });

        let main_dialog = crate::ui::sheet_frame(560.)
            .id("gateway-dialog")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|d, ev: &KeyDownEvent, window, cx| {
                if d.folder_picker.is_some() {
                    match ev.keystroke.key.as_str() {
                        "escape" => d.folder_picker = None,
                        "enter" => {
                            if let Some(p) = d.folder_picker.take() {
                                d.group = p.selected;
                            }
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if ev.keystroke.key == "escape" {
                    if d.keychain.is_some() {
                        if !d.exporting {
                            d.keychain = None;
                            window.focus(&d.focus);
                            cx.notify();
                        }
                    } else {
                        d.request_close(window, cx);
                    }
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex_none()
                    .px(px(18.))
                    .pt(px(16.))
                    .pb(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .border_b_1()
                    .border_color(crate::theme::hairline(t))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if self.existing {
                                "Editar gateway"
                            } else {
                                "Nuevo gateway"
                            }),
                    )
                    .child(field("Tipo", families))
                    .child(crate::ui::divider())
                    .child(field(if is_vpn { "Cliente VPN" } else { "Tipo de salto" }, kinds)),
            )
            // The pages of the chosen type, under the header's separator.
            .when_some(tab_bar, |d, bar| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(18.))
                        .py(px(8.))
                        .border_b_1()
                        .border_color(crate::theme::hairline(t))
                        .bg(to_hsla(t.background).opacity(0.35))
                        .child(bar),
                )
            })
            .child(
                div()
                    .id(("gw-dialog-body", (self.kind as usize) * 16 + page as usize))
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(18.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(body),
            )
            .when(show_main_error, |d| {
                d.when_some(self.error.clone(), |d, e| {
                    d.child(
                        div()
                            .flex_none()
                            .px(px(18.))
                            .py(px(8.))
                            .border_t_1()
                            .border_color(to_hsla(t.ansi[1]).opacity(0.3))
                            .bg(to_hsla(t.ansi[1]).opacity(0.08))
                            .text_size(px(12.))
                            .text_color(to_hsla(t.ansi[1]))
                            .child(e),
                    )
                })
            })
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(18.))
                    .py(px(12.))
                    .border_t_1()
                    .border_color(crate::theme::hairline(t))
                    .when_some(delete_gw, |d, g| {
                        d.child(
                            crate::ui::btn("gw-delete", "Borrar…", crate::ui::ButtonKind::Danger).on_click(
                                cx.listener(move |d, _, window, cx| {
                                    let g = g.clone();
                                    if let Some(ws) = d.workspace.upgrade() {
                                        ws.update(cx, |ws, cx| {
                                            ws.close_modal(window, cx);
                                            ws.delete_gateway(g, window, cx);
                                        });
                                    }
                                }),
                            ),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        crate::ui::btn("gw-cancel", "Cancelar", crate::ui::ButtonKind::Ghost)
                            .when(self.saving, |d| d.opacity(0.55).cursor_default())
                            .on_click(cx.listener(|d, _, window, cx| d.request_close(window, cx))),
                    )
                    .child(
                        crate::ui::btn("gw-save", save_label, crate::ui::ButtonKind::Primary)
                            .when(save_busy, |d| d.opacity(0.55).cursor_default())
                            .on_click(cx.listener(|d, _, window, cx| d.save(window, cx))),
                    ),
            );

        div()
            .size_full()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .child(main_dialog)
            .children(picker_overlay)
            .children(folder_overlay)
    }
}

/// Chips to choose a gateway: inherit (naming what that gives), direct, or
/// one of `gateways`. `chosen` is `None` to inherit, `gateway::DIRECT`, or an id.
pub fn gateway_chips<V: 'static>(
    id: &'static str,
    chosen: Option<&str>,
    inherited: Option<&Gateway>,
    gateways: &[Gateway],
    pick: fn(&mut V, Option<String>),
    cx: &mut Context<V>,
) -> Div {
    let t = theme();
    let inherit_label = match inherited {
        Some(g) => format!("Heredar · {}", g.name),
        None => "Heredar · directo".to_string(),
    };
    let mut row = div().flex().flex_wrap().gap(px(6.));
    row = row.child(
        crate::ui::chip(
            SharedString::from(format!("{id}-inherit")),
            inherit_label,
            chosen.is_none(),
        )
        .max_w(px(200.))
        .overflow_hidden()
        .on_click(cx.listener(move |v, _, _, cx| {
            pick(v, None);
            cx.notify();
        })),
    );
    row = row.child(
        crate::ui::chip(
            SharedString::from(format!("{id}-direct")),
            "Directo",
            chosen == Some(DIRECT),
        )
        .on_click(cx.listener(move |v, _, _, cx| {
            pick(v, Some(DIRECT.to_string()));
            cx.notify();
        })),
    );
    for g in gateways {
        let gid = g.id.clone();
        let on = chosen == Some(g.id.as_str());
        let dot = div()
            .flex_none()
            .size(px(7.))
            .rounded_full()
            .bg(to_hsla(g.color.as_deref().map(color_by_name).unwrap_or(t.accent)));
        let label = div()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(g.name.clone());
        row = row.child(
            div()
                .id(SharedString::from(format!("{id}-gw-{}", g.id)))
                .flex_none()
                .max_w(px(190.))
                .px(px(10.))
                .h(px(26.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(5.))
                .text_size(px(12.))
                .cursor_pointer()
                .border_1()
                .when(on, |d| {
                    d.border_color(to_hsla(t.accent).opacity(0.75))
                        .bg(to_hsla(t.accent).opacity(0.12))
                        .text_color(to_hsla(t.foreground))
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!on, |d| {
                    d.border_color(crate::theme::hairline(t))
                        .bg(crate::theme::surface_elevated(t))
                        .text_color(to_hsla(t.muted))
                        .hover(|d| d.bg(to_hsla(t.surface_hover)).text_color(to_hsla(t.foreground)))
                })
                .child(dot)
                .child(label)
                .on_click(cx.listener(move |v, _, _, cx| {
                    pick(v, Some(gid.clone()));
                    cx.notify();
                })),
        );
    }
    // A choice that names a gateway that is gone (edited by hand, say).
    if let Some(c) = chosen.filter(|c| *c != DIRECT && !gateways.iter().any(|g| g.id == *c)) {
        row = row.child(
            crate::ui::chip(
                SharedString::from(format!("{id}-missing")),
                format!("{c} (no existe)"),
                true,
            )
            .border_color(to_hsla(t.ansi[1]).opacity(0.7))
            .bg(to_hsla(t.ansi[1]).opacity(0.12))
            .text_color(to_hsla(t.ansi[1])),
        );
    }
    if gateways.is_empty() {
        row = row.child(
            div()
                .w_full()
                .text_size(px(11.5))
                .text_color(to_hsla(t.muted))
                .child("Crea gateways desde la barra lateral (botón Gateway)."),
        );
    }
    row
}
