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
#[derive(Clone, Copy, PartialEq, Eq)]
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
    const ALL: [Kind; 9] = [
        Kind::Wireguard,
        Kind::Openvpn,
        Kind::Openconnect,
        Kind::Fortivpn,
        Kind::Ipsec,
        Kind::Socks5,
        Kind::Http,
        Kind::Command,
        Kind::Ssh,
    ];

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
            },
            Kind::Fortivpn => GatewayKind::Fortivpn {
                server: value,
                user: v.user.clone(),
                trusted_cert: v.extra.clone(),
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
}

pub struct GatewayDialog {
    workspace: WeakEntity<Workspace>,
    id: String,
    existing: bool,
    kind: Kind,
    color: Option<String>,
    name: Entity<TextInput>,
    value: Entity<TextInput>,
    /// VPN password (the certificate's for IPsec with a certificate); empty
    /// keeps the saved one.
    password: Entity<TextInput>,
    /// User of openconnect, FortiGate and IPsec.
    user: Entity<TextInput>,
    /// Group (openconnect), trusted certificate (FortiGate) or server identity (IPsec).
    extra: Entity<TextInput>,
    /// openconnect protocol.
    protocol: &'static str,
    /// IPsec with a client certificate instead of EAP.
    cert: bool,
    /// VPNs: minutes without connections before it disconnects (0: never).
    idle_minutes: u32,
    /// IPsec CA and certificate (saved on Guardar).
    ipsec_files: crate::vmd::IpsecFiles,
    /// A VPN configuration imported in this session (saved on Guardar).
    imported: Option<(Kind, String)>,
    /// Summary of the configuration already in the Keychain.
    saved_config: Option<String>,
    has_password: bool,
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
        let gw = existing.unwrap_or_else(Gateway::new_socks5);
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
                InputEvent::Cancel => close(&d.workspace, window, cx),
                InputEvent::Changed if d.error.take().is_some() => cx.notify(),
                _ => {}
            }
        };
        let (saved_config, has_password) = if gw.kind.in_vm() && is_existing {
            (
                matches!(gw.kind, GatewayKind::Wireguard {} | GatewayKind::Openvpn { .. })
                    .then(|| crate::keychain::get(&crate::vmd::config_account(&gw.id)))
                    .flatten()
                    .map(|c| rusty_vmm::vpn::summary(&c)),
                crate::keychain::get(&crate::vmd::password_account(&gw.id)).is_some(),
            )
        } else {
            (None, false)
        };
        let password = cx.new(|cx| {
            TextInput::new(
                if has_password {
                    "•••••• (guardada)"
                } else {
                    "Contraseña"
                },
                cx,
            )
            .masked()
        });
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
        let ipsec_files = if matches!(gw.kind, GatewayKind::Ipsec { .. }) && is_existing {
            crate::vmd::IpsecFiles::load(&gw.id)
        } else {
            Default::default()
        };
        let subs = vec![
            cx.subscribe_in(&name, window, on_event),
            cx.subscribe_in(&value, window, on_event),
            cx.subscribe_in(&password, window, on_event),
            cx.subscribe_in(&user, window, on_event),
            cx.subscribe_in(&extra, window, on_event),
        ];
        name.read(cx).focus(window);
        Self {
            workspace,
            id: gw.id,
            existing: is_existing,
            kind,
            color: gw.color,
            name,
            value,
            password,
            user,
            extra,
            protocol,
            cert,
            idle_minutes: gw.idle_minutes,
            ipsec_files,
            imported: None,
            saved_config,
            has_password,
            error: None,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        };
        if let Some(e) = self.check_vpn(&value, &password, &fields) {
            self.error = Some(e);
            cx.notify();
            return;
        }
        if self.kind.has_config() {
            let config = imported.clone().or_else(|| {
                self.saved_config
                    .as_ref()
                    .and_then(|_| crate::keychain::get(&crate::vmd::config_account(&self.id)))
            });
            let Some(config) = config else {
                self.error = Some("Importa la configuración de la VPN (archivo o portapapeles).".into());
                cx.notify();
                return;
            };
            if self.kind == Kind::Openvpn
                && rusty_vmm::vpn::ovpn_needs_password(&config)
                && (value.is_empty() || (password.is_empty() && !self.has_password))
            {
                self.error = Some("Este servidor OpenVPN pide usuario y contraseña.".into());
                cx.notify();
                return;
            }
        }
        if name == DIRECT {
            self.error = Some(format!("«{DIRECT}» está reservado."));
            cx.notify();
            return;
        }
        let gw = Gateway {
            id: self.id.clone(),
            name: name.clone(),
            color: self.color.clone(),
            idle_minutes: if self.kind.is_vpn() { self.idle_minutes } else { 0 },
            kind: self.kind.build(value, &fields),
        };
        let res = Store::load().and_then(|mut s| {
            if s.gateways.iter().any(|g| g.name == name && g.id != gw.id) {
                return Err(format!("Ya existe un gateway «{name}»."));
            }
            s.upsert_gateway(gw.clone());
            s.save()
        });
        if res.is_ok() && self.kind.is_vpn() {
            if let Some(c) = &imported {
                crate::keychain::set(&crate::vmd::config_account(&gw.id), c);
            }
            if self.kind == Kind::Ipsec {
                self.ipsec_files.save(&gw.id);
            }
            if !password.is_empty() {
                crate::keychain::set(&crate::vmd::password_account(&gw.id), &password);
            }
        }
        match res {
            Ok(()) => {
                if let Some(ws) = self.workspace.upgrade() {
                    ws.update(cx, |ws, cx| {
                        ws.profiles_changed(cx);
                        ws.close_modal(window, cx);
                    });
                }
            }
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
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
        let has_password = !password.is_empty() || self.has_password;
        let r = match self.kind {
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

    /// Reads a CA (.pem/.crt) or a client certificate (.p12) for IPsec.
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
                let read = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()));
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
                            cx.notify();
                        },
                    )),
                )
                .child(
                    crate::ui::chip("gw-ipsec-cert", "Certificado", self.cert).on_click(cx.listener(|d, _, _, cx| {
                        d.cert = true;
                        cx.notify();
                    })),
                );
            col = col.child(field("Autenticación", auth));
        }
        let (user_label, _) = self.kind.user_field(self.cert);
        col = col.child(field(user_label, self.user.clone()));
        let password_label = if self.kind == Kind::Ipsec && self.cert {
            "Contraseña del certificado"
        } else {
            "Contraseña"
        };
        col = col.child(field(password_label, self.password.clone()));
        if self.kind == Kind::Ipsec {
            let files = &self.ipsec_files;
            let mut certs = div().flex().flex_col().gap(px(6.));
            if self.cert {
                certs =
                    certs.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                crate::ui::btn("gw-p12", "Importar certificado (.p12)…", crate::ui::ButtonKind::Ghost)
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
                    .items_center()
                    .gap(px(8.))
                    .child(
                        crate::ui::btn("gw-ca", "Importar CA…", crate::ui::ButtonKind::Ghost)
                            .on_click(cx.listener(|d, _, _, cx| d.import_ipsec_file(false, cx))),
                    )
                    .when(!files.ca.is_empty(), |d| {
                        d.child(
                            crate::ui::btn("gw-ca-clear", "Usar las CA del sistema", crate::ui::ButtonKind::Ghost)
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
        if matches!(self.kind, Kind::Openconnect | Kind::Fortivpn) {
            col = col.child(
                div()
                    .text_size(px(11.5))
                    .text_color(to_hsla(t.muted))
                    .child("Los códigos OTP y las aprobaciones push se piden en la pestaña al conectar."),
            );
        }
        col
    }

    /// Takes a VPN configuration (from a file in `dir`, or pasted).
    fn take_config(&mut self, text: String, dir: Option<&std::path::Path>, cx: &mut Context<Self>) {
        let wg = self.kind == Kind::Wireguard;
        let result = rusty_vmm::vpn::validate(&text, wg).and_then(|()| {
            if wg {
                Ok((text.clone(), None))
            } else {
                rusty_vmm::vpn::inline_ovpn(&text, dir.unwrap_or(std::path::Path::new(".")))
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
                let read = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()));
                let _ = this.update(cx, |d, cx| match read {
                    Ok(text) => d.take_config(text, p.parent(), cx),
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
            _ => self.saved_config.clone().map(|s| format!("Guardada: {s}")),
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
                        crate::ui::btn("gw-import", "Importar archivo…", crate::ui::ButtonKind::Ghost)
                            .on_click(cx.listener(|d, _, _, cx| d.import_file(cx))),
                    )
                    .child(
                        crate::ui::btn("gw-paste", "Pegar", crate::ui::ButtonKind::Ghost)
                            .on_click(cx.listener(|d, _, _, cx| d.paste_config(cx))),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(to_hsla(if summary.is_some() { t.foreground } else { t.muted }))
                    .child(summary.unwrap_or_else(|| "Sin configuración todavía.".into())),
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
                .child(field("Contraseña", self.password.clone()));
        }
        col
    }
}

impl Render for GatewayDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        let kinds = Kind::ALL
            .into_iter()
            .fold(div().flex().flex_wrap().gap(px(6.)), |d, k| {
                d.child(
                    crate::ui::chip(
                        SharedString::from(format!("gwk-{}", k.label())),
                        k.label(),
                        self.kind == k,
                    )
                    .on_click(cx.listener(move |d, _, _, cx| {
                        d.kind = k;
                        d.value.update(cx, |i, cx| {
                            i.set_placeholder(k.placeholder());
                            cx.notify();
                        });
                        let user_hint = k.user_field(d.cert).1;
                        d.user.update(cx, |i, cx| {
                            i.set_placeholder(user_hint);
                            cx.notify();
                        });
                        d.extra.update(cx, |i, cx| {
                            i.set_placeholder(k.extra_field().map_or("", |(_, p)| p));
                            cx.notify();
                        });
                        cx.notify();
                    })),
                )
            });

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

        crate::ui::sheet_frame(480.)
            .id("gateway-dialog")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|d, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    close(&d.workspace, window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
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
                    .flex()
                    .gap(px(8.))
                    .px(px(18.))
                    .py(px(12.))
                    .border_t_1()
                    .border_color(crate::theme::hairline(t))
                    .child(div().flex_1())
                    .child(
                        crate::ui::btn("gw-cancel", "Cancelar", crate::ui::ButtonKind::Ghost)
                            .on_click(cx.listener(|d, _, window, cx| close(&d.workspace, window, cx))),
                    )
                    .child(
                        crate::ui::btn("gw-save", "Guardar", crate::ui::ButtonKind::Primary)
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
            .size(px(7.))
            .rounded_full()
            .bg(to_hsla(g.color.as_deref().map(color_by_name).unwrap_or(t.accent)));
        row = row.child(
            crate::ui::chip(SharedString::from(format!("{id}-gw-{}", g.id)), g.name.clone(), on)
                .gap(px(6.))
                .child(dot)
                .on_click(cx.listener(move |v, _, _, cx| {
                    pick(v, Some(gid.clone()));
                    cx.notify();
                })),
        );
    }
    // A choice that names a gateway that is gone (edited by hand, say).
    if let Some(c) = chosen.filter(|c| *c != DIRECT && !gateways.iter().any(|g| g.id == *c)) {
        row = row.child(crate::ui::chip(
            SharedString::from(format!("{id}-missing")),
            format!("{c} (no existe)"),
            true,
        ));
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
