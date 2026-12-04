//! Gateway editor sheet (name, type, address, color) and the chip row that
//! profiles and folders use to choose their gateway.
//!
//! VPN gateways run in the micro-VM. WireGuard and OpenVPN take their
//! configuration from a file or the clipboard; openconnect (Cisco,
//! GlobalProtect, Ivanti, Fortinet…), FortiGate (openfortivpn) and IPsec are
//! a server and credentials. Configurations, passwords and certificates go
//! to the Keychain, never to `profiles.toml`.

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::gateway::{DIRECT, Gateway, GatewayKind};
use crate::profiles::{COLORS, Store};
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

    fn label(self) -> &'static str {
        match self {
            Kind::Socks5 => "SOCKS5",
            Kind::Http => "HTTP CONNECT",
            Kind::Command => "Comando",
            Kind::Ssh => "Salto SSH",
            Kind::Wireguard => "WireGuard",
            Kind::Openvpn => "OpenVPN",
            Kind::Openconnect => "Cisco · GlobalProtect · Ivanti…",
            Kind::Fortivpn => "FortiGate",
            Kind::Ipsec => "IPsec IKEv2",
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
            GatewayKind::Openvpn { user } => (Kind::Openvpn, user.clone()),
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
            Kind::Openvpn => GatewayKind::Openvpn { user: value },
            Kind::Openconnect => GatewayKind::Openconnect {
                protocol: v.protocol.to_string(),
                server: value,
                user: v.user.clone(),
                authgroup: v.extra.clone(),
                saml: v.saml && v.protocol == "anyconnect",
            },
            Kind::Fortivpn => GatewayKind::Fortivpn {
                server: value,
                user: v.user.clone(),
                trusted_cert: v.extra.clone(),
                saml: v.saml,
            },
            Kind::Ipsec => GatewayKind::Ipsec {
                server: value,
                remote_id: v.extra.clone(),
                user: v.user.clone(),
                cert: v.cert,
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
            Kind::Ipsec => ("Usuario", "Usuario EAP"),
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

/// The fields of the server-and-credentials VPNs, read when saving.
struct VpnFields {
    protocol: &'static str,
    user: String,
    extra: String,
    cert: bool,
    /// Single sign-on in the browser (FortiGate, Cisco AnyConnect).
    saml: bool,
}

pub struct GatewayDialog {
    workspace: WeakEntity<Workspace>,
    id: String,
    existing: bool,
    original_gateway: Option<Gateway>,
    initial_was_vpn: bool,
    kind: Kind,
    color: Option<String>,
    name: Entity<TextInput>,
    value: Entity<TextInput>,
    /// VPN password (the certificate's for IPsec with a certificate); empty
    /// keeps the saved one unless `clear_password` is set.
    password: Entity<TextInput>,
    /// User of openconnect, FortiGate and IPsec.
    user: Entity<TextInput>,
    /// Group (openconnect), trusted certificate (FortiGate) or server identity (IPsec).
    extra: Entity<TextInput>,
    /// openconnect protocol.
    protocol: &'static str,
    /// IPsec with a client certificate instead of EAP.
    cert: bool,
    /// FortiGate and Cisco AnyConnect: SAML login in the browser.
    saml: bool,
    /// VPNs: minutes without connections before it disconnects (0: never).
    idle_minutes: u32,
    /// IPsec CA and certificate (saved on Guardar).
    ipsec_files: crate::vmd::IpsecFiles,
    /// A VPN configuration imported in this session (saved on Guardar).
    imported: Option<(Kind, String)>,
    /// Summary of the configuration already in the Keychain, tagged by its Kind.
    saved_config: Option<(Kind, String)>,
    has_password: bool,
    clear_password: bool,
    loading_secrets: bool,
    saving: bool,
    initial_fp: String,
    error: Option<String>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl GatewayDialog {
    pub fn new(
        workspace: WeakEntity<Workspace>,
        existing: Option<Gateway>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let is_existing = existing.is_some();
        let original_gateway = existing.clone();
        let gw = existing.unwrap_or_else(|| Gateway {
            kind: GatewayKind::Wireguard {},
            ..Gateway::new_socks5()
        });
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
        let user_hint = kind.user_field(cert).1;
        let user = cx.new(|cx| TextInput::new(user_hint, cx).with_text(user));
        let extra = cx.new(|cx| TextInput::new(kind.extra_field().map_or("", |(_, p)| p), cx).with_text(extra));
        let subs = vec![
            cx.subscribe_in(&name, window, on_event),
            cx.subscribe_in(&value, window, on_event),
            cx.subscribe_in(&password, window, on_event),
            cx.subscribe_in(&user, window, on_event),
            cx.subscribe_in(&extra, window, on_event),
        ];
        name.read(cx).focus(window);

        let loading_secrets = initial_was_vpn;
        if loading_secrets {
            let gid = gw.id.clone();
            let orig_kind = kind;
            let load_cfg = matches!(orig_kind, Kind::Wireguard | Kind::Openvpn);
            let load_ipsec = orig_kind == Kind::Ipsec;
            cx.spawn(async move |this, cx| {
                let (saved_cfg, has_pw, ipsec_files) = cx
                    .background_executor()
                    .spawn(async move {
                        let cfg = load_cfg
                            .then(|| crate::keychain::get(&crate::vmd::config_account(&gid)))
                            .flatten()
                            .map(|c| (orig_kind, rusty_vmm::vpn::summary(&c)));
                        let has_pw = crate::keychain::get(&crate::vmd::password_account(&gid)).is_some();
                        let ipsec = if load_ipsec {
                            crate::vmd::IpsecFiles::load(&gid)
                        } else {
                            Default::default()
                        };
                        (cfg, has_pw, ipsec)
                    })
                    .await;
                let _ = this.update(cx, |d, cx| {
                    d.loading_secrets = false;
                    d.saved_config = saved_cfg;
                    d.has_password = has_pw;
                    if d.ipsec_files.ca.is_empty() && d.ipsec_files.p12.is_empty() {
                        d.ipsec_files = ipsec_files;
                    }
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
            color: gw.color,
            name,
            value,
            password,
            user,
            extra,
            protocol,
            cert,
            saml,
            idle_minutes: gw.idle_minutes,
            ipsec_files: Default::default(),
            imported: None,
            saved_config: None,
            has_password: false,
            clear_password: false,
            loading_secrets,
            saving: false,
            initial_fp: String::new(),
            error: None,
            focus: cx.focus_handle(),
            _subs: subs,
        };
        this.initial_fp = this.fingerprint(cx);
        this
    }

    fn fingerprint(&self, cx: &App) -> String {
        format!(
            "{:?}|{:?}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            self.kind,
            self.color,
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
        self.error = None;
        if prev.value_bucket() != next.value_bucket() {
            self.value.update(cx, |i, cx| {
                i.set_text("");
                cx.notify();
            });
        }
        // `extra` has incompatible semantics across Openconnect / Fortivpn / Ipsec.
        self.extra.update(cx, |i, cx| {
            i.set_text("");
            cx.notify();
        });
        self.value.update(cx, |i, cx| {
            i.set_placeholder(next.placeholder());
            cx.notify();
        });
        let user_hint = next.user_field(self.cert).1;
        self.user.update(cx, |i, cx| {
            i.set_placeholder(user_hint);
            cx.notify();
        });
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

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving || self.loading_secrets {
            return;
        }
        let name = self.name.read(cx).text().trim().to_string();
        let value = self.value.read(cx).text().trim().to_string();
        if name.is_empty() {
            self.error = Some("Escribe un nombre para el gateway.".into());
            cx.notify();
            return;
        }
        if value.is_empty() && (!self.kind.is_vpn() || !self.kind.has_config()) {
            self.error = Some(format!("Falta: {}.", self.kind.field().to_lowercase()));
            cx.notify();
            return;
        }
        let imported = self
            .imported
            .as_ref()
            .filter(|(k, _)| *k == self.kind)
            .map(|(_, c)| c.clone());
        let password = self.password.read(cx).text().to_string();
        let fields = VpnFields {
            protocol: self.protocol,
            user: self.user.read(cx).text().trim().to_string(),
            extra: self.extra.read(cx).text().trim().to_string(),
            cert: self.cert,
            saml: self.saml,
        };
        if let Some(e) = self.check_vpn(&value, &password, &fields) {
            self.error = Some(e);
            cx.notify();
            return;
        }
        if name == DIRECT {
            self.error = Some(format!("«{DIRECT}» está reservado."));
            cx.notify();
            return;
        }
        let kind = self.kind;
        let has_saved_for_kind = self.saved_config.as_ref().is_some_and(|(k, _)| *k == kind);
        if kind.has_config() && imported.is_none() && !has_saved_for_kind {
            self.error = Some("Importa la configuración de la VPN (archivo o portapapeles).".into());
            cx.notify();
            return;
        }
        let gw = Gateway {
            id: self.id.clone(),
            name: name.clone(),
            color: self.color.clone(),
            idle_minutes: if kind.is_vpn() { self.idle_minutes } else { 0 },
            kind: kind.build(value.clone(), &fields),
        };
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
                        if kind == Kind::Openvpn {
                            rusty_vmm::vpn::sanitize_ovpn(&config, false)?;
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
                    }
                    Store::load().and_then(|mut s| {
                        if s.gateways.iter().any(|g| g.name == name && g.id != gw.id) {
                            return Err(format!("Ya existe un gateway «{name}»."));
                        }
                        s.upsert_gateway(gw.clone());
                        s.save()
                    })?;
                    if forget_old_vpn
                        && let Some(old) = old_gw
                    {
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
}

impl GatewayDialog {
    /// "Disconnect when unused" choices.
    fn idle_field(&self, cx: &mut Context<Self>) -> Div {
        let t = theme();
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
        field(
            "Desconectar si no se usa",
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(chips)
                .child(div().text_size(px(11.5)).text_color(to_hsla(t.muted)).child(
                "Tiempo sin ninguna conexión abierta por la VPN. Vuelve a conectar sola al abrir un perfil que la use.",
            )),
        )
    }

    /// What is missing for a server-and-credentials VPN, if anything.
    fn check_vpn(&self, server: &str, password: &str, v: &VpnFields) -> Option<String> {
        let has_password = !password.is_empty() || self.effective_has_password();
        let r = match self.kind {
            Kind::Openconnect if v.saml && v.protocol == "anyconnect" => {
                rusty_vmm::vpn::openconnect_request(v.protocol, server, &v.user, "", &v.extra)
                    .and_then(rusty_vmm::vpn::openconnect_saml)
                    .map(drop)
            }
            Kind::Openconnect => {
                rusty_vmm::vpn::openconnect_request(v.protocol, server, &v.user, password, &v.extra).map(drop)
            }
            Kind::Fortivpn => rusty_vmm::vpn::openfortivpn_request(server, &v.user, password, &v.extra).map(drop),
            Kind::Ipsec if v.cert && self.ipsec_files.p12.is_empty() => Err("importa el certificado (.p12)".into()),
            Kind::Ipsec if !v.cert && v.user.is_empty() => Err("escribe el usuario".into()),
            Kind::Ipsec if !v.cert && !has_password => {
                Err("escribe la contraseña (IPsec no la pregunta al conectar)".into())
            }
            Kind::Ipsec => {
                let auth = rusty_vmm::vpn::IpsecAuth::Eap {
                    user: if v.user.is_empty() { "x" } else { &v.user },
                    password,
                };
                rusty_vmm::vpn::ipsec_request(server, &v.extra, &auth, None).map(drop)
            }
            _ => Ok(()),
        };
        r.err().map(|e| {
            let mut e = e;
            if let Some(c) = e.get_mut(0..1) {
                c.make_ascii_uppercase();
            }
            format!("{e}.")
        })
    }

    /// Reads a CA (.pem/.crt) or a client certificate (.p12) for IPsec off the UI thread.
    fn import_ipsec_file(&mut self, p12: bool, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                if p12 {
                    "Importar certificado (.p12)"
                } else {
                    "Importar CA (.pem o .crt)"
                }
                .into(),
            ),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(p) = paths.first().cloned()
            {
                let read = cx
                    .background_executor()
                    .spawn(async move { std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display())) })
                    .await;
                let _ = this.update(cx, |d, cx| {
                    match read {
                        Ok(bytes) if p12 => {
                            use base64::Engine;
                            d.ipsec_files.p12 = base64::engine::general_purpose::STANDARD.encode(bytes);
                            d.error = None;
                        }
                        Ok(bytes) => match String::from_utf8(bytes) {
                            Ok(pem) if pem.contains("BEGIN CERTIFICATE") => {
                                d.ipsec_files.ca = pem;
                                d.error = None;
                            }
                            _ => d.error = Some("La CA debe ser un certificado PEM (.pem o .crt en texto).".into()),
                        },
                        Err(e) => d.error = Some(e),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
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

    /// Fields of openconnect, FortiGate and IPsec.
    fn server_vpn_fields(&mut self, cx: &mut Context<Self>) -> Div {
        let t = theme();
        let mut col = div().flex().flex_col().gap(px(14.));
        if self.kind == Kind::Openconnect {
            let protocols = rusty_vmm::vpn::OPENCONNECT_PROTOCOLS.iter().fold(
                div().flex().flex_wrap().gap(px(6.)),
                |d, (p, label)| {
                    let p: &'static str = p;
                    d.child(
                        crate::ui::chip(SharedString::from(format!("gwp-{p}")), *label, self.protocol == p).on_click(
                            cx.listener(move |d, _, _, cx| {
                                d.protocol = p;
                                cx.notify();
                            }),
                        ),
                    )
                },
            );
            col = col.child(field("Protocolo", protocols));
        }
        col = col.child(field(
            "Servidor",
            div().flex().flex_col().gap(px(6.)).child(self.value.clone()).child(
                div()
                    .text_size(px(11.5))
                    .text_color(to_hsla(t.muted))
                    .child(self.kind.hint()),
            ),
        ));
        if self.kind == Kind::Ipsec {
            let auth = div()
                .flex()
                .gap(px(6.))
                .child(
                    crate::ui::chip("gw-ipsec-eap", "Usuario y contraseña (EAP)", !self.cert).on_click(cx.listener(
                        |d, _, _, cx| {
                            d.cert = false;
                            let hint = d.kind.user_field(false).1;
                            d.user.update(cx, |i, cx| {
                                i.set_placeholder(hint);
                                cx.notify();
                            });
                            cx.notify();
                        },
                    )),
                )
                .child(
                    crate::ui::chip("gw-ipsec-cert", "Certificado", self.cert).on_click(cx.listener(|d, _, _, cx| {
                        d.cert = true;
                        let hint = d.kind.user_field(true).1;
                        d.user.update(cx, |i, cx| {
                            i.set_placeholder(hint);
                            cx.notify();
                        });
                        cx.notify();
                    })),
                );
            col = col.child(field("Autenticación", auth));
        }
        // FortiGate and Cisco AnyConnect: password, or SAML in the browser.
        let saml_capable =
            self.kind == Kind::Fortivpn || (self.kind == Kind::Openconnect && self.protocol == "anyconnect");
        if saml_capable {
            let auth = div()
                .flex()
                .gap(px(6.))
                .child(
                    crate::ui::chip("gw-auth-password", "Usuario y contraseña", !self.saml).on_click(cx.listener(
                        |d, _, _, cx| {
                            d.saml = false;
                            cx.notify();
                        },
                    )),
                )
                .child(
                    crate::ui::chip("gw-auth-saml", "SAML (navegador)", self.saml).on_click(cx.listener(
                        |d, _, _, cx| {
                            d.saml = true;
                            cx.notify();
                        },
                    )),
                );
            col = col.child(field("Autenticación", auth));
        }
        let saml = saml_capable && self.saml;
        let (user_label, _) = self.kind.user_field(self.cert);
        if !(saml && self.kind == Kind::Fortivpn) {
            col = col.child(field(user_label, self.user.clone()));
        }
        let password_label = if self.kind == Kind::Ipsec && self.cert {
            "Contraseña del certificado (opcional)"
        } else {
            "Contraseña"
        };
        if !saml {
            col = col.child(self.password_field(password_label, cx));
        }
        if self.kind == Kind::Ipsec {
            let files = &self.ipsec_files;
            let mut certs = div().flex().flex_col().gap(px(6.));
            if self.cert {
                certs = certs.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            crate::ui::btn(
                                "gw-p12",
                                "Importar certificado (.p12)…",
                                crate::ui::ButtonKind::Secondary,
                            )
                            .on_click(cx.listener(|d, _, _, cx| d.import_ipsec_file(true, cx))),
                        )
                        .child(div().text_size(px(12.)).text_color(to_hsla(t.muted)).child(
                            if files.p12.is_empty() {
                                "Sin certificado"
                            } else {
                                "Certificado guardado"
                            },
                        )),
                );
            }
            certs = certs.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        crate::ui::btn("gw-ca", "Importar CA…", crate::ui::ButtonKind::Secondary)
                            .on_click(cx.listener(|d, _, _, cx| d.import_ipsec_file(false, cx))),
                    )
                    .when(!files.ca.is_empty(), |d| {
                        d.child(
                            crate::ui::btn("gw-ca-clear", "Usar CA del sistema", crate::ui::ButtonKind::Ghost)
                                .on_click(cx.listener(|d, _, _, cx| {
                                    d.ipsec_files.ca.clear();
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(to_hsla(t.muted))
                            .child(if files.ca.is_empty() {
                                "CA del sistema"
                            } else {
                                "CA propia"
                            }),
                    ),
            );
            col = col.child(field("Certificados", certs));
        }
        if let Some((label, _)) = self.kind.extra_field() {
            col = col.child(field(label, self.extra.clone()));
        }
        if saml {
            col = col.child(div().text_size(px(11.5)).text_color(to_hsla(t.muted)).child(
                if self.kind == Kind::Fortivpn {
                    "Al conectar se abre el inicio de sesión en tu navegador (passkey, YubiKey…). \
                     El FortiGate debe redirigir a 127.0.0.1:8020, como para FortiClient."
                } else {
                    "Al conectar se abre el inicio de sesión en tu navegador (passkey, YubiKey…). \
                     El ASA debe tener activado el navegador externo para SAML (saml external-browser)."
                },
            ));
        } else if matches!(self.kind, Kind::Openconnect | Kind::Fortivpn) {
            col = col.child(
                div()
                    .text_size(px(11.5))
                    .text_color(to_hsla(t.muted))
                    .child("Los códigos OTP y las aprobaciones push se piden en la pestaña al conectar."),
            );
        }
        col
    }

    /// Takes a VPN configuration (from a file in `dir`, or pasted when `dir` is `None`).
    fn take_config(&mut self, text: String, dir: Option<&std::path::Path>, cx: &mut Context<Self>) {
        let wg = self.kind == Kind::Wireguard;
        let result = rusty_vmm::vpn::validate(&text, wg).and_then(|()| {
            if wg {
                Ok((text.clone(), None))
            } else {
                let (inlined, creds) = rusty_vmm::vpn::inline_ovpn(&text, dir)?;
                let clean = rusty_vmm::vpn::sanitize_ovpn(&inlined, false)?;
                Ok((clean, creds))
            }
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
                self.error = None;
            }
            Err(e) => self.error = Some(format!("No se puede usar: {e}.")),
        }
        cx.notify();
    }

    fn import_file(&mut self, cx: &mut Context<Self>) {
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
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(p) = paths.first().cloned()
            {
                let parent = p.parent().map(std::path::Path::to_path_buf);
                let read = cx
                    .background_executor()
                    .spawn(async move { std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display())) })
                    .await;
                let _ = this.update(cx, |d, cx| match read {
                    Ok(text) => d.take_config(text, parent.as_deref(), cx),
                    Err(e) => {
                        d.error = Some(e);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn paste_config(&mut self, cx: &mut Context<Self>) {
        match cx.read_from_clipboard().and_then(|c| c.text()) {
            Some(text) => self.take_config(text, None, cx),
            None => {
                self.error = Some("El portapapeles no tiene texto.".into());
                cx.notify();
            }
        }
    }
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

impl Focusable for GatewayDialog {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl GatewayDialog {
    fn vpn_fields(&mut self, cx: &mut Context<Self>) -> Div {
        let t = theme();
        let summary = match &self.imported {
            Some((k, c)) if *k == self.kind => Some(format!("Importada: {}", rusty_vmm::vpn::summary(c))),
            _ => match &self.saved_config {
                Some((k, s)) if *k == self.kind => Some(format!("Guardada: {s}")),
                _ => None,
            },
        };
        let config = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        crate::ui::btn("gw-import", "Importar archivo…", crate::ui::ButtonKind::Secondary)
                            .on_click(cx.listener(|d, _, _, cx| d.import_file(cx))),
                    )
                    .child(
                        crate::ui::btn("gw-paste", "Pegar", crate::ui::ButtonKind::Secondary)
                            .on_click(cx.listener(|d, _, _, cx| d.paste_config(cx))),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(to_hsla(if summary.is_some() { t.foreground } else { t.muted }))
                    .child(if self.loading_secrets {
                        "Comprobando Llavero…".into()
                    } else {
                        summary.unwrap_or_else(|| "Sin configuración todavía.".into())
                    }),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(to_hsla(t.muted))
                    .child(self.kind.hint()),
            );
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(field("Configuración", config));
        if self.kind == Kind::Openvpn {
            col = col
                .child(field("Usuario", self.value.clone()))
                .child(self.password_field("Contraseña", cx));
        }
        col
    }
}

impl Render for GatewayDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        let make_chips = |items: &[Kind], cx: &mut Context<Self>| {
            items.iter().copied().fold(div().flex().flex_wrap().gap(px(6.)), |d, k| {
                d.child(
                    crate::ui::chip(
                        SharedString::from(format!("gwk-{}", k.label())),
                        k.label(),
                        self.kind == k,
                    )
                    .on_click(cx.listener(move |d, _, window, cx| d.switch_kind(k, window, cx))),
                )
            })
        };
        let kinds = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(to_hsla(t.muted))
                            .child("VPN aislada (micro-VM)"),
                    )
                    .child(make_chips(&Kind::VPN_KINDS, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(to_hsla(t.muted))
                            .child("Proxy y salto"),
                    )
                    .child(make_chips(&Kind::PROXY_KINDS, cx)),
            );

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

        let hint = div()
            .text_size(px(11.5))
            .text_color(to_hsla(t.muted))
            .child(self.kind.hint());

        let delete_gw = self.original_gateway.clone();

        crate::ui::sheet_frame(500.)
            .id("gateway-dialog")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|d, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    d.request_close(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex_none()
                    .px(px(18.))
                    .pt(px(16.))
                    .pb(px(12.))
                    .border_b_1()
                    .border_color(crate::theme::hairline(t))
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if self.existing { "Editar gateway" } else { "Nuevo gateway" }),
            )
            .child(
                div()
                    .id("gw-dialog-body")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(18.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(field("Nombre", self.name.clone()))
                    .child(field("Tipo", kinds))
                    .when(!self.kind.is_vpn(), |d| {
                        d.child(field(
                            self.kind.field(),
                            div().flex().flex_col().gap(px(6.)).child(self.value.clone()).child(hint),
                        ))
                    })
                    .when(self.kind.has_config(), |d| d.child(self.vpn_fields(cx)))
                    .when(self.kind.is_vpn() && !self.kind.has_config(), |d| {
                        d.child(self.server_vpn_fields(cx))
                    })
                    .when(self.kind.is_vpn(), |d| d.child(self.idle_field(cx)))
                    .child(field("Color", colors))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(to_hsla(t.muted))
                            .child("Las claves de los servidores alcanzados por este gateway se guardan aparte, porque la misma dirección puede ser otra máquina en cada red."),
                    )
                    .when_some(self.error.clone(), |d, e| {
                        d.child(div().text_size(px(12.)).text_color(to_hsla(t.ansi[1])).child(e))
                    }),
            )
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
                            .on_click(cx.listener(|d, _, window, cx| d.request_close(window, cx))),
                    )
                    .child(
                        crate::ui::btn(
                            "gw-save",
                            if self.saving { "Guardando…" } else { "Guardar" },
                            crate::ui::ButtonKind::Primary,
                        )
                        .on_click(cx.listener(|d, _, window, cx| d.save(window, cx))),
                    ),
            )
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
