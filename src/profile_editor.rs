//! Modal dialogs: profile editor and group name dialog.

use std::collections::BTreeMap;

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::forward::{Forward, ForwardKind};
use crate::profiles::{
    COLORS, Group, KindTag, Profile, ProfileKind, Store, available_shells, new_id, serial_devices, shell_chip_label,
    shell_short_name,
};
use crate::proxy::{Proxy, ProxyKind};
use crate::script::Step;
use crate::ssh::AuthMethod;

fn fwd_placeholder(k: ForwardKind) -> &'static str {
    match k {
        ForwardKind::Local => "8080:localhost:80",
        ForwardKind::Remote => "9000:localhost:3000",
        ForwardKind::Dynamic => "1080",
    }
}
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{color_by_name, theme, to_hsla};
use crate::workspace::Workspace;

const BAUDS: [u32; 8] = [9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600];

// ---- small building blocks ---------------------------------------------------

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, primary: bool) -> Stateful<Div> {
    crate::ui::btn(
        id,
        label,
        if primary {
            crate::ui::ButtonKind::Primary
        } else {
            crate::ui::ButtonKind::Secondary
        },
    )
}

fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    crate::ui::chip(id, label, on)
}

fn field(label: &'static str, child: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(to_hsla(theme().muted))
                .child(label),
        )
        .child(child)
}

pub fn dialog_frame(width: f32) -> Div {
    crate::ui::sheet_frame(width)
}

fn close_modal(ws: &WeakEntity<Workspace>, window: &mut Window, cx: &mut App) {
    if let Some(ws) = ws.upgrade() {
        ws.update(cx, |ws, cx| ws.close_modal(window, cx));
    }
}

// ---- profile editor -------------------------------------------------------------

pub struct ProfileEditor {
    workspace: WeakEntity<Workspace>,
    id: String,
    existing: bool,
    kind: KindTag,
    group: Option<String>,
    color: Option<String>,
    auth: AuthMethod,
    save_password: bool,
    groups: Vec<Group>,
    devices: Vec<String>,
    shells: Vec<String>,
    error: Option<String>,
    focus: FocusHandle,
    name: Entity<TextInput>,
    shell: Entity<TextInput>,
    args: Entity<TextInput>,
    cwd: Entity<TextInput>,
    env: Entity<TextInput>,
    host: Entity<TextInput>,
    port: Entity<TextInput>,
    user: Entity<TextInput>,
    identity: Entity<TextInput>,
    jump: Entity<TextInput>,
    device: Entity<TextInput>,
    baud: Entity<TextInput>,
    domain: Entity<TextInput>,
    forwards: Vec<(ForwardKind, Entity<TextInput>)>,
    agent_forward: bool,
    x11: bool,
    proxy_kind: ProxyKind,
    proxy: Entity<TextInput>,
    /// Login script rows: (expect, send).
    script: Vec<(Entity<TextInput>, Entity<TextInput>)>,
    show_advanced: bool,
    _subs: Vec<Subscription>,
}

fn checkbox(id: &'static str, on: bool, label: &'static str) -> Stateful<Div> {
    let t = theme();
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(9.))
        .cursor_pointer()
        .text_size(px(12.5))
        .child(
            div()
                .flex_none()
                .size(px(17.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .border_1()
                .border_color(if on {
                    to_hsla(t.accent)
                } else {
                    crate::theme::hairline_strong(t)
                })
                .when(on, |d| {
                    d.bg(to_hsla(t.accent))
                        .child(crate::ui::icon("check", 11., crate::theme::on_accent(t)))
                }),
        )
        .child(label)
}

fn small_x(id: impl Into<ElementId>) -> Stateful<Div> {
    crate::ui::icon_btn(id, "trash", 26., false)
}

fn proxy_placeholder(k: ProxyKind) -> &'static str {
    match k {
        ProxyKind::Command => "nc -X connect -x proxy:3128 %h %p",
        _ => "[usuario:clave@]proxy.lan:1080",
    }
}

impl ProfileEditor {
    /// `profile`: the profile to edit (or a pre-filled new one).
    /// `existing`: whether it is already saved (enables Delete/Duplicate).
    pub fn new(
        workspace: WeakEntity<Workspace>,
        profile: Profile,
        existing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let groups = Store::load().map(|s| s.groups).unwrap_or_default();
        let mk = |ph: &str, text: String, cx: &mut Context<Self>| {
            cx.new(|cx| TextInput::new(ph.to_string(), cx).with_text(text))
        };
        let default_shell = crate::settings::effective_default_shell();

        let (mut shell, mut args, mut cwd, mut env) = (String::new(), String::new(), String::new(), String::new());
        let (mut host, mut port, mut user, mut identity, mut jump) = (
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        );
        let (mut device, mut baud, mut domain) = (String::new(), String::new(), String::new());
        let (mut auth, mut save_password) = (AuthMethod::Auto, false);
        let (mut fwds, mut agent_forward, mut x11, mut proxy) = (Vec::new(), false, false, Proxy::default());
        match &profile.kind {
            ProfileKind::Local {
                shell: s,
                args: a,
                cwd: c,
                env: e,
            } => {
                shell = s.clone();
                args = a.join(" ");
                cwd = c.clone();
                env = e.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ");
            }
            ProfileKind::Ssh {
                host: h,
                port: p,
                user: u,
                auth: a,
                identity_file,
                proxy_jump,
                save_password: sp,
                forwards: f,
                agent_forward: ag,
                x11: xx,
                proxy: pr,
            } => {
                fwds = f.clone();
                agent_forward = *ag;
                x11 = *xx;
                proxy = pr.clone();
                host = h.clone();
                port = if *p == 22 { String::new() } else { p.to_string() };
                user = u.clone();
                auth = *a;
                identity = identity_file.clone();
                jump = proxy_jump.clone();
                save_password = *sp;
            }
            ProfileKind::Telnet { host: h, port: p } => {
                host = h.clone();
                port = if *p == 23 { String::new() } else { p.to_string() };
            }
            ProfileKind::Serial { device: d, baud: b } => {
                device = d.clone();
                baud = b.to_string();
            }
            ProfileKind::Vnc {
                host: h,
                port: p,
                user: u,
                save_password: sp,
            } => {
                host = h.clone();
                port = if *p == 5900 { String::new() } else { p.to_string() };
                user = u.clone();
                save_password = *sp;
            }
            ProfileKind::Rdp {
                host: h,
                port: p,
                user: u,
                domain: d,
                save_password: sp,
            } => {
                host = h.clone();
                port = if *p == 3389 { String::new() } else { p.to_string() };
                user = u.clone();
                domain = d.clone();
                save_password = *sp;
            }
        }

        let this = Self {
            workspace,
            id: profile.id.clone(),
            existing,
            kind: profile.kind.tag(),
            group: profile.group.clone(),
            color: profile.color.clone(),
            auth,
            save_password,
            groups,
            devices: serial_devices(),
            shells: available_shells(),
            error: None,
            focus: cx.focus_handle(),
            name: mk("Mi servidor", profile.name.clone(), cx),
            shell: mk(&default_shell, shell, cx),
            args: mk("-l (automático en shells)", args, cx),
            cwd: mk("~ (carpeta personal)", cwd, cx),
            env: mk("CLAVE=valor OTRA=valor", env, cx),
            host: mk("servidor.com, IP o alias de ~/.ssh/config", host, cx),
            port: mk("22", port, cx),
            user: mk(&std::env::var("USER").unwrap_or_default(), user, cx),
            identity: mk("~/.ssh/id_ed25519", identity, cx),
            jump: mk("bastion o user@bastion:22", jump, cx),
            device: mk("/dev/cu.usbserial-…", device, cx),
            baud: mk("115200", baud, cx),
            domain: mk("(opcional) EMPRESA", domain, cx),
            forwards: fwds
                .iter()
                .map(|f| (f.kind, mk(fwd_placeholder(f.kind), f.spec.clone(), cx)))
                .collect(),
            agent_forward,
            x11,
            proxy_kind: proxy.kind,
            proxy: mk(proxy_placeholder(proxy.kind), proxy.value.clone(), cx),
            script: profile
                .login_script
                .iter()
                .map(|st| {
                    (
                        mk("login: o /regex/", st.expect.clone(), cx),
                        mk("lo que se escribe", st.send.clone(), cx),
                    )
                })
                .collect(),
            show_advanced: false,
            _subs: Vec::new(),
        };
        let mut this = this;
        for input in this.inputs() {
            this.watch(&input, window, cx);
        }
        this.update_port_placeholder(cx);
        this.name.read(cx).focus(window);
        this
    }

    /// Enter saves, Esc closes, typing clears the error.
    fn watch(&mut self, input: &Entity<TextInput>, window: &mut Window, cx: &mut Context<Self>) {
        let sub = cx.subscribe_in(input, window, |ed, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Submit => ed.save(false, window, cx),
            InputEvent::Cancel => close_modal(&ed.workspace, window, cx),
            InputEvent::Changed
                if ed.error.take().is_some() => {
                    cx.notify();
                }
            _ => {}
        });
        self._subs.push(sub);
    }

    fn add_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kind = ForwardKind::Local;
        let input = cx.new(|cx| TextInput::new(fwd_placeholder(kind), cx));
        self.watch(&input, window, cx);
        input.read(cx).focus(window);
        self.forwards.push((kind, input));
        cx.notify();
    }

    fn add_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let e = cx.new(|cx| TextInput::new("login: o /regex/", cx));
        let s = cx.new(|cx| TextInput::new("lo que se escribe", cx));
        self.watch(&e, window, cx);
        self.watch(&s, window, cx);
        e.read(cx).focus(window);
        self.script.push((e, s));
        cx.notify();
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        let mut v = vec![
            self.proxy.clone(),
            self.name.clone(),
            self.shell.clone(),
            self.args.clone(),
            self.cwd.clone(),
            self.env.clone(),
            self.host.clone(),
            self.port.clone(),
            self.user.clone(),
            self.identity.clone(),
            self.jump.clone(),
            self.device.clone(),
            self.baud.clone(),
            self.domain.clone(),
        ];
        v.extend(self.forwards.iter().map(|(_, i)| i.clone()));
        for (e, s) in &self.script {
            v.push(e.clone());
            v.push(s.clone());
        }
        v
    }

    fn update_port_placeholder(&mut self, cx: &mut Context<Self>) {
        let ph = match self.kind {
            KindTag::Telnet => "23",
            KindTag::Vnc => "5900",
            KindTag::Rdp => "3389",
            _ => "22",
        };
        self.port.update(cx, |i, cx| {
            i.set_placeholder(ph);
            cx.notify();
        });
        let name_ph = match self.kind {
            KindTag::Local => "zsh, sh, Proyecto…",
            _ => "Mi servidor",
        };
        self.name.update(cx, |i, cx| {
            i.set_placeholder(name_ph);
            cx.notify();
        });
    }

    fn text(&self, e: &Entity<TextInput>, cx: &App) -> String {
        e.read(cx).text().trim().to_string()
    }

    fn build(&self, cx: &App) -> Result<Profile, String> {
        let parse_port = |s: String, default: u16| -> Result<u16, String> {
            if s.is_empty() {
                Ok(default)
            } else {
                s.parse().map_err(|_| format!("Puerto no válido: «{s}»"))
            }
        };
        let kind = match self.kind {
            KindTag::Local => {
                let mut env = BTreeMap::new();
                for pair in self.text(&self.env, cx).split_whitespace() {
                    let (k, v) = pair
                        .split_once('=')
                        .ok_or_else(|| format!("Variable sin «=»: «{pair}»"))?;
                    env.insert(k.to_string(), v.to_string());
                }
                ProfileKind::Local {
                    shell: self.text(&self.shell, cx),
                    args: self.text(&self.args, cx).split_whitespace().map(String::from).collect(),
                    cwd: self.text(&self.cwd, cx),
                    env,
                }
            }
            KindTag::Ssh => {
                let host = self.text(&self.host, cx);
                if host.is_empty() {
                    return Err("Falta el host.".into());
                }
                let mut forwards = Vec::new();
                for (kind, input) in &self.forwards {
                    let spec = self.text(input, cx);
                    if spec.is_empty() {
                        continue;
                    }
                    let f = Forward { kind: *kind, spec };
                    f.parse().map_err(|e| format!("Redirección «{}»: {e}", f.spec))?;
                    forwards.push(f);
                }
                let proxy = Proxy {
                    kind: self.proxy_kind,
                    value: self.text(&self.proxy, cx),
                };
                if proxy.kind != ProxyKind::None && proxy.value.is_empty() {
                    return Err("Falta la dirección o el comando del proxy.".into());
                }
                ProfileKind::Ssh {
                    host,
                    port: parse_port(self.text(&self.port, cx), 22)?,
                    user: self.text(&self.user, cx),
                    auth: self.auth,
                    identity_file: self.text(&self.identity, cx),
                    proxy_jump: self.text(&self.jump, cx),
                    save_password: self.save_password && matches!(self.auth, AuthMethod::Auto | AuthMethod::Password),
                    forwards,
                    agent_forward: self.agent_forward,
                    x11: self.x11,
                    proxy,
                }
            }
            KindTag::Telnet => {
                let host = self.text(&self.host, cx);
                if host.is_empty() {
                    return Err("Falta el host.".into());
                }
                ProfileKind::Telnet {
                    host,
                    port: parse_port(self.text(&self.port, cx), 23)?,
                }
            }
            KindTag::Serial => {
                let device = self.text(&self.device, cx);
                if device.is_empty() {
                    return Err("Falta el dispositivo.".into());
                }
                let b = self.text(&self.baud, cx);
                let baud = if b.is_empty() {
                    115_200
                } else {
                    b.parse().map_err(|_| format!("Baudios no válidos: «{b}»"))?
                };
                ProfileKind::Serial { device, baud }
            }
            KindTag::Vnc => {
                let host = self.text(&self.host, cx);
                if host.is_empty() {
                    return Err("Falta el host.".into());
                }
                ProfileKind::Vnc {
                    host,
                    port: parse_port(self.text(&self.port, cx), 5900)?,
                    user: self.text(&self.user, cx),
                    save_password: self.save_password,
                }
            }
            KindTag::Rdp => {
                let host = self.text(&self.host, cx);
                if host.is_empty() {
                    return Err("Falta el host.".into());
                }
                ProfileKind::Rdp {
                    host,
                    port: parse_port(self.text(&self.port, cx), 3389)?,
                    user: self.text(&self.user, cx),
                    domain: self.text(&self.domain, cx),
                    save_password: self.save_password,
                }
            }
        };
        let mut name = self.text(&self.name, cx);
        if name.is_empty() {
            name = match &kind {
                ProfileKind::Local { shell, .. } => {
                    if shell.is_empty() {
                        "Terminal local".into()
                    } else {
                        shell_short_name(shell)
                    }
                }
                ProfileKind::Ssh { host, .. }
                | ProfileKind::Telnet { host, .. }
                | ProfileKind::Vnc { host, .. }
                | ProfileKind::Rdp { host, .. } => host.clone(),
                ProfileKind::Serial { device, .. } => device.trim_start_matches("/dev/").into(),
            };
        }
        let login_script: Vec<Step> = self
            .script
            .iter()
            .map(|(e, s)| Step {
                expect: e.read(cx).text().to_string(),
                send: s.read(cx).text().to_string(),
            })
            .filter(|st| !st.expect.is_empty() || !st.send.is_empty())
            .collect();
        crate::script::Runner::new(&login_script).map_err(|e| format!("Script de inicio: {e}"))?;
        Ok(Profile {
            id: self.id.clone(),
            name,
            group: self.group.clone(),
            color: self.color.clone(),
            login_script,
            kind,
        })
    }

    fn save(&mut self, connect: bool, window: &mut Window, cx: &mut Context<Self>) {
        let profile = match self.build(cx) {
            Ok(p) => p,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        fn auth_target(k: &ProfileKind) -> (&'static str, &str, &str) {
            match k {
                ProfileKind::Ssh { host, user, .. } => ("ssh", host.as_str(), user.as_str()),
                ProfileKind::Rdp { host, user, .. } => ("rdp", host.as_str(), user.as_str()),
                ProfileKind::Vnc { host, user, .. } => ("vnc", host.as_str(), user.as_str()),
                ProfileKind::Telnet { host, .. } => ("telnet", host.as_str(), ""),
                ProfileKind::Serial { device, .. } => ("serial", device.as_str(), ""),
                ProfileKind::Local { .. } => ("local", "", ""),
            }
        }
        let mut target_changed = false;
        let res = Store::load().and_then(|mut s| {
            if let Some(prev) = s.profiles.iter().find(|p| p.id == profile.id) {
                target_changed = auth_target(&prev.kind) != auth_target(&profile.kind);
            }
            s.upsert(profile.clone());
            s.save()
        });
        if let Err(e) = res {
            self.error = Some(format!("No se pudo guardar: {e}"));
            cx.notify();
            return;
        }
        // Forget stored password if disabled OR if protocol/host/user changed (prevents credential leak).
        let keep_password = matches!(
            profile.kind,
            ProfileKind::Ssh {
                save_password: true,
                ..
            } | ProfileKind::Vnc {
                save_password: true,
                ..
            } | ProfileKind::Rdp {
                save_password: true,
                ..
            }
        );
        if !keep_password || target_changed {
            crate::keychain::forget(&profile.id);
        }
        let ws = self.workspace.clone();
        if let Some(ws) = ws.upgrade() {
            ws.update(cx, |ws, cx| {
                ws.profiles_changed(cx);
                ws.close_modal(window, cx);
                if connect {
                    ws.open_profile(&profile, window, cx);
                }
            });
        }
    }

    fn duplicate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut p = match self.build(cx) {
            Ok(p) => p,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        p.id = new_id("p");
        p.name = format!("{} (copia)", p.name);
        let ws = self.workspace.clone();
        let res = Store::load().and_then(|mut s| {
            s.upsert(p.clone());
            s.save()
        });
        if let Err(e) = res {
            self.error = Some(e);
            cx.notify();
            return;
        }
        if let Some(ws) = ws.upgrade() {
            ws.update(cx, |ws, cx| {
                ws.profiles_changed(cx);
                ws.edit_profile(p, true, window, cx);
            });
        }
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.text(&self.name, cx);
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("¿Borrar el perfil «{name}»?"),
            Some("No se puede deshacer."),
            &["Borrar", "Cancelar"],
            cx,
        );
        let id = self.id.clone();
        let ws = self.workspace.clone();
        cx.spawn_in(window, async move |_, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let _ = Store::load().and_then(|mut s| {
                s.remove_profile(&id);
                s.save()
            });
            let _ = cx.update(|window, cx| {
                if let Some(ws) = ws.upgrade() {
                    ws.update(cx, |ws, cx| {
                        ws.profiles_changed(cx);
                        ws.close_modal(window, cx);
                    });
                }
            });
        })
        .detach();
    }

    fn pick_cwd(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Elegir carpeta inicial".into()),
        });
        let cwd = self.cwd.clone();
        cx.spawn(async move |_, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(p) = paths.first()
            {
                let home = dirs::home_dir().unwrap_or_default();
                let shown = match p.strip_prefix(&home) {
                    Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
                    Ok(rest) => format!("~/{}", rest.display()),
                    Err(_) => p.display().to_string(),
                };
                let _ = cwd.update(cx, |i, cx| {
                    i.set_text(shown);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn pick_key(&mut self, cx: &mut Context<Self>) {
        // Tip: ⇧⌘. in the panel shows hidden folders such as ~/.ssh.
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Elegir clave".into()),
        });
        let identity = self.identity.clone();
        cx.spawn(async move |_, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(p) = paths.first() {
                    let home = dirs::home_dir().unwrap_or_default();
                    let shown = match p.strip_prefix(&home) {
                        Ok(rest) => format!("~/{}", rest.display()),
                        Err(_) => p.display().to_string(),
                    };
                    let _ = identity.update(cx, |i, cx| {
                        i.set_text(shown);
                        cx.notify();
                    });
                }
        })
        .detach();
    }

    fn render_forwards(&self, cx: &mut Context<Self>) -> Div {
        let t = theme();
        let mut col = div().flex().flex_col().gap(px(6.));
        for (i, (kind, input)) in self.forwards.iter().enumerate() {
            let kinds = [ForwardKind::Local, ForwardKind::Remote, ForwardKind::Dynamic]
                .into_iter()
                .fold(div().flex().flex_none().gap(px(4.)), |d, k| {
                    d.child(
                        chip(
                            SharedString::from(format!("fk-{i}-{}", k.label())),
                            k.label(),
                            *kind == k,
                        )
                        .on_click(cx.listener(move |ed, _, _, cx| {
                            if let Some((kk, input)) = ed.forwards.get_mut(i) {
                                *kk = k;
                                input.update(cx, |inp, cx| {
                                    inp.set_placeholder(fwd_placeholder(k));
                                    cx.notify();
                                });
                            }
                            cx.notify();
                        })),
                    )
                });
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(kinds)
                    .child(div().flex_1().min_w_0().child(input.clone()))
                    .child(small_x(("fwd-del", i)).on_click(cx.listener(move |ed, _, _, cx| {
                        if i < ed.forwards.len() {
                            ed.forwards.remove(i);
                        }
                        cx.notify();
                    }))),
            );
        }
        col.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(button("fwd-add", "+ Añadir", false).on_click(cx.listener(|ed, _, w, cx| ed.add_forward(w, cx))))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(to_hsla(t.muted))
                        .child("Local 8080:db:5432 · Remota 9000:localhost:3000 · SOCKS 1080"),
                ),
        )
    }

    fn render_proxy(&self, cx: &mut Context<Self>) -> Div {
        let chips = ProxyKind::ALL.into_iter().fold(div().flex().gap(px(6.)), |d, k| {
            d.child(
                chip(
                    SharedString::from(format!("px-{}", k.label())),
                    k.label(),
                    self.proxy_kind == k,
                )
                .on_click(cx.listener(move |ed, _, _, cx| {
                    ed.proxy_kind = k;
                    ed.proxy.update(cx, |i, cx| {
                        i.set_placeholder(proxy_placeholder(k));
                        cx.notify();
                    });
                    cx.notify();
                })),
            )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(chips)
            .when(self.proxy_kind != ProxyKind::None, |d| d.child(self.proxy.clone()))
    }

    fn render_script(&self, cx: &mut Context<Self>) -> Div {
        let t = theme();
        let mut col = div().flex().flex_col().gap(px(6.));
        for (i, (e, s)) in self.script.iter().enumerate() {
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_none()
                            .w(px(46.))
                            .text_size(px(11.5))
                            .text_color(to_hsla(t.muted))
                            .child("Espera"),
                    )
                    .child(div().flex_1().min_w_0().child(e.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(11.5))
                            .text_color(to_hsla(t.muted))
                            .child("escribe"),
                    )
                    .child(div().flex_1().min_w_0().child(s.clone()))
                    .child(small_x(("step-del", i)).on_click(cx.listener(move |ed, _, _, cx| {
                        if i < ed.script.len() {
                            ed.script.remove(i);
                        }
                        cx.notify();
                    }))),
            );
        }
        col.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(button("step-add", "+ Paso", false).on_click(cx.listener(|ed, _, w, cx| ed.add_step(w, cx))))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(to_hsla(t.muted))
                        .child("Se pulsa Intro tras cada respuesta · \\n \\t \\e valen · se guarda en texto plano"),
                ),
        )
    }

    fn render_kind_fields(&self, cx: &mut Context<Self>) -> Div {
        let t = theme();
        let col = div().flex().flex_col().gap(px(12.));
        match self.kind {
            KindTag::Local => {
                let cur_shell = self.shell.read(cx).text().trim().to_string();
                let mut shell_chips = div().flex().flex_wrap().gap(px(6.)).child(
                    chip("shell-default", "Por defecto", cur_shell.is_empty()).on_click(cx.listener(
                        |ed, _, _, cx| {
                            ed.shell.update(cx, |i, cx| {
                                i.set_text("");
                                cx.notify();
                            });
                            cx.notify();
                        },
                    )),
                );
                for (i, path) in self.shells.iter().enumerate() {
                    let label = shell_chip_label(path, &self.shells);
                    let short = shell_short_name(path);
                    let path_c = path.clone();
                    shell_chips = shell_chips.child(
                        chip(("shell-opt", i), label, cur_shell == *path).on_click(cx.listener(
                            move |ed, _, _, cx| {
                                ed.shell.update(cx, |inp, cx| {
                                    inp.set_text(path_c.clone());
                                    cx.notify();
                                });
                                let cur_name = ed.name.read(cx).text().trim().to_string();
                                let auto_name = cur_name.is_empty()
                                    || cur_name == "Terminal local"
                                    || ed.shells.iter().any(|s| shell_short_name(s) == cur_name);
                                if auto_name {
                                    ed.name.update(cx, |inp, cx| {
                                        inp.set_text(short.clone());
                                        cx.notify();
                                    });
                                }
                                cx.notify();
                            },
                        )),
                    );
                }
                col.child(field(
                    "Shell",
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(self.shell.clone())
                        .child(shell_chips),
                ))
                .child(field(
                    "Carpeta inicial",
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(div().flex_1().child(self.cwd.clone()))
                        .child(
                            button("pick-cwd", "Elegir…", false)
                                .on_click(cx.listener(|ed, _, _, cx| ed.pick_cwd(cx))),
                        ),
                ))
                .child(field("Argumentos", self.args.clone()))
                .child(field("Variables de entorno", self.env.clone()))
            }
            KindTag::Ssh => {
                let auth_row = AuthMethod::ALL
                    .iter()
                    .fold(div().flex().flex_wrap().gap(px(6.)), |d, &m| {
                        d.child(
                            chip(
                                SharedString::from(format!("auth-{}", m.label())),
                                m.label(),
                                self.auth == m,
                            )
                            .on_click(cx.listener(move |ed, _, _, cx| {
                                ed.auth = m;
                                cx.notify();
                            })),
                        )
                    });
                let show_key = matches!(self.auth, AuthMethod::Auto | AuthMethod::Key);
                let show_pw = matches!(self.auth, AuthMethod::Auto | AuthMethod::Password);
                if self.show_advanced {
                    col.child(field("Saltar por (ProxyJump)", self.jump.clone()))
                        .child(field("Conectar a través de", self.render_proxy(cx)))
                        .child(crate::ui::divider())
                        .child(field("Redirecciones de puertos", self.render_forwards(cx)))
                        .child(
                            div()
                                .flex()
                                .gap(px(18.))
                                .child(
                                    checkbox("agent", self.agent_forward, "Reenviar el agente SSH").on_click(
                                        cx.listener(|ed, _, _, cx| {
                                            ed.agent_forward = !ed.agent_forward;
                                            cx.notify();
                                        }),
                                    ),
                                )
                                .child(
                                    checkbox("x11", self.x11, "Reenviar X11 (XQuartz)").on_click(cx.listener(
                                        |ed, _, _, cx| {
                                            ed.x11 = !ed.x11;
                                            cx.notify();
                                        },
                                    )),
                                ),
                        )
                        .child(crate::ui::divider())
                        .child(field("Script de inicio de sesión", self.render_script(cx)))
                } else {
                    col.child(field("Host", self.host.clone()))
                        .child(
                            div()
                                .flex()
                                .gap(px(10.))
                                .child(div().w(px(96.)).child(field("Puerto", self.port.clone())))
                                .child(div().flex_1().child(field("Usuario", self.user.clone()))),
                        )
                        .child(field("Autenticación", auth_row))
                        .when(show_key, |d| {
                            d.child(field(
                                "Clave privada",
                                div()
                                    .flex()
                                    .gap(px(6.))
                                    .child(div().flex_1().child(self.identity.clone()))
                                    .child(
                                        button("pick-key", "Elegir…", false)
                                            .on_click(cx.listener(|ed, _, _, cx| ed.pick_key(cx))),
                                    ),
                            ))
                        })
                        .when(show_pw, |d| {
                            d.child(
                                checkbox(
                                    "save-pw",
                                    self.save_password,
                                    "Guardar la contraseña en el Llavero de macOS",
                                )
                                .on_click(cx.listener(|ed, _, _, cx| {
                                    ed.save_password = !ed.save_password;
                                    cx.notify();
                                })),
                            )
                        })
                }
            }
            KindTag::Vnc | KindTag::Rdp => {
                let rdp = self.kind == KindTag::Rdp;
                let user_label = if rdp {
                    "Usuario"
                } else {
                    "Usuario de macOS (vacío = contraseña VNC)"
                };
                col.child(field("Host", self.host.clone()))
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .child(div().w(px(90.)).child(field("Puerto", self.port.clone())))
                            .child(div().flex_1().child(field(user_label, self.user.clone()))),
                    )
                    .when(rdp, |d| d.child(field("Dominio", self.domain.clone())))
                    .child(
                        checkbox(
                            "save-pw-remote",
                            self.save_password,
                            "Guardar la contraseña en el Llavero de macOS",
                        )
                        .on_click(cx.listener(|ed, _, _, cx| {
                            ed.save_password = !ed.save_password;
                            cx.notify();
                        })),
                    )
                    .child(div().text_size(px(11.5)).text_color(to_hsla(t.muted)).child(if rdp {
                        "El escritorio se ajusta al tamaño del panel al conectar (nítido en pantallas Retina)."
                    } else {
                        "Para otro Mac: activa «Compartir pantalla» y pon tu usuario de macOS."
                    }))
            }
            KindTag::Telnet => col
                .child(field("Host", self.host.clone()))
                .child(div().w(px(120.)).child(field("Puerto", self.port.clone()))),
            KindTag::Serial => {
                let devs = self
                    .devices
                    .iter()
                    .enumerate()
                    .fold(div().flex().flex_wrap().gap(px(6.)), |d, (i, dev)| {
                        let dev = dev.clone();
                        let input = self.device.clone();
                        d.child(
                            chip(("dev", i), dev.trim_start_matches("/dev/").to_string(), false).on_click(cx.listener(
                                move |_, _, _, cx| {
                                    input.update(cx, |i, cx| {
                                        i.set_text(dev.clone());
                                        cx.notify();
                                    })
                                },
                            )),
                        )
                    });
                let bauds = BAUDS.iter().fold(div().flex().flex_wrap().gap(px(6.)), |d, &b| {
                    let input = self.baud.clone();
                    let current = self.baud.read(cx).text() == b.to_string()
                        || (self.baud.read(cx).text().is_empty() && b == 115_200);
                    d.child(chip(("baud", b as usize), b.to_string(), current).on_click(cx.listener(
                        move |_, _, _, cx| {
                            input.update(cx, |i, cx| {
                                i.set_text(b.to_string());
                                cx.notify();
                            })
                        },
                    )))
                });
                col.child(field("Dispositivo", self.device.clone()))
                    .when(!self.devices.is_empty(), |d| d.child(devs))
                    .when(self.devices.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(to_hsla(t.muted))
                                .child("No se ha detectado ningún puerto serie."),
                        )
                    })
                    .child(field("Baudios", self.baud.clone()))
                    .child(bauds)
            }
        }
    }
}

impl Focusable for ProfileEditor {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ProfileEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        let kinds = KindTag::ALL.iter().fold(div().flex().gap(px(6.)), |d, &k| {
            d.child(
                chip(
                    SharedString::from(format!("kind-{}", k.label())),
                    k.label(),
                    self.kind == k,
                )
                .on_click(cx.listener(move |ed, _, _, cx| {
                    ed.kind = k;
                    ed.error = None;
                    ed.update_port_placeholder(cx);
                    cx.notify();
                })),
            )
        });

        let folder_store = Store {
            groups: self.groups.clone(),
            profiles: Vec::new(),
        };
        let mut groups = div().flex().flex_wrap().gap(px(6.)).child(
            chip("grp-none", "Raíz", self.group.is_none()).on_click(cx.listener(|ed, _, _, cx| {
                ed.group = None;
                cx.notify();
            })),
        );
        for (i, (g, _depth)) in folder_store.ordered_folders().into_iter().enumerate() {
            let id = g.id.clone();
            let path_label = folder_store.folder_path(&g.id);
            groups = groups.child(
                chip(("grp", i), path_label, self.group.as_ref() == Some(&g.id)).on_click(cx.listener(
                    move |ed, _, _, cx| {
                        ed.group = Some(id.clone());
                        cx.notify();
                    },
                )),
            );
        }

        let mut colors = div().flex().items_center().gap(px(8.)).child(
            div()
                .id("color-none")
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
                .on_click(cx.listener(|ed, _, _, cx| {
                    ed.color = None;
                    cx.notify();
                })),
        );
        for c in COLORS {
            let on = self.color.as_deref() == Some(c);
            colors = colors.child(
                div()
                    .id(SharedString::from(format!("color-{c}")))
                    .size(px(22.))
                    .rounded_full()
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(to_hsla(color_by_name(c)))
                    .when(on, |d| {
                        d.border_2()
                            .border_color(to_hsla(t.foreground))
                            .child(crate::ui::icon("check", 11., to_hsla(t.background)))
                    })
                    .on_click(cx.listener(move |ed, _, _, cx| {
                        ed.color = Some(c.to_string());
                        cx.notify();
                    })),
            );
        }

        let adv_count = usize::from(!self.jump.read(cx).text().trim().is_empty())
            + usize::from(self.proxy_kind != ProxyKind::None)
            + usize::from(!self.forwards.is_empty())
            + usize::from(self.agent_forward)
            + usize::from(self.x11)
            + usize::from(!self.script.is_empty());
        let adv_label = if adv_count > 0 {
            format!("Avanzado ({adv_count})")
        } else {
            "Avanzado".to_string()
        };

        let footer = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(18.))
            .py(px(12.))
            .border_t_1()
            .border_color(crate::theme::hairline(t))
            .when(self.existing, |d| {
                d.child(
                    crate::ui::btn("delete", "Borrar", crate::ui::ButtonKind::Danger)
                        .on_click(cx.listener(|ed, _, window, cx| ed.delete(window, cx))),
                )
                .child(
                    crate::ui::btn("duplicate", "Duplicar", crate::ui::ButtonKind::Ghost)
                        .on_click(cx.listener(|ed, _, window, cx| ed.duplicate(window, cx))),
                )
            })
            .child(div().flex_1())
            .child(
                crate::ui::btn("cancel", "Cancelar", crate::ui::ButtonKind::Ghost)
                    .on_click(cx.listener(|ed, _, window, cx| close_modal(&ed.workspace, window, cx))),
            )
            .child(
                button("save", "Guardar", false).on_click(cx.listener(|ed, _, window, cx| ed.save(false, window, cx))),
            )
            .child(
                button(
                    "save-connect",
                    if self.kind == KindTag::Local { "Abrir" } else { "Conectar" },
                    true,
                )
                .on_click(cx.listener(|ed, _, window, cx| ed.save(true, window, cx))),
            );

        dialog_frame(560.)
            .id("profile-editor")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|ed, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    close_modal(&ed.workspace, window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .px(px(18.))
                    .pt(px(16.))
                    .pb(px(12.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(crate::theme::hairline(t))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if self.existing { "Editar perfil" } else { "Nuevo perfil" }),
                    )
                    .when(self.kind == KindTag::Ssh, |d| {
                        d.child(
                            div()
                                .flex()
                                .gap(px(4.))
                                .p(px(3.))
                                .rounded(px(8.))
                                .bg(to_hsla(t.background))
                                .border_1()
                                .border_color(crate::theme::hairline(t))
                                .child(
                                    chip("ssh-tab-conn", "Conexión", !self.show_advanced).h(px(24.)).on_click(
                                        cx.listener(|ed, _, _, cx| {
                                            ed.show_advanced = false;
                                            cx.notify();
                                        }),
                                    ),
                                )
                                .child(
                                    chip("ssh-tab-adv", adv_label, self.show_advanced).h(px(24.)).on_click(
                                        cx.listener(|ed, _, _, cx| {
                                            ed.show_advanced = true;
                                            cx.notify();
                                        }),
                                    ),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .id("editor-body")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .p(px(18.))
                    .overflow_y_scroll()
                    .when(!(self.kind == KindTag::Ssh && self.show_advanced), |d| {
                        d.child(field("Protocolo", kinds))
                            .child(field("Nombre", self.name.clone()))
                            .child(field("Carpeta", groups))
                            .child(field("Color", colors))
                            .child(crate::ui::divider())
                    })
                    .child(self.render_kind_fields(cx))
                    .when(self.kind != KindTag::Ssh, |d| {
                        d.child(crate::ui::divider())
                            .child(field("Script de inicio de sesión", self.render_script(cx)))
                    })
                    .when_some(self.error.clone(), |d, e| {
                        d.child(div().text_size(px(12.5)).text_color(to_hsla(t.ansi[1])).child(e))
                    }),
            )
            .child(footer)
    }
}

// ---- folder dialog ------------------------------------------------------------------

pub struct GroupDialog {
    workspace: WeakEntity<Workspace>,
    /// Some(id) when editing an existing folder.
    id: Option<String>,
    parent: Option<String>,
    /// Valid parent choices as (folder_id, full_path).
    parent_choices: Vec<(String, String)>,
    name: Entity<TextInput>,
    error: Option<String>,
    focus: FocusHandle,
    _sub: Subscription,
}

impl GroupDialog {
    pub fn new(
        workspace: WeakEntity<Workspace>,
        existing: Option<Group>,
        default_parent: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let store = Store::load().unwrap_or_default();
        let text = existing.as_ref().map(|g| g.name.clone()).unwrap_or_default();
        let parent = existing
            .as_ref()
            .map(|g| g.parent.clone())
            .unwrap_or(default_parent);
        let id = existing.map(|g| g.id);
        let parent_choices: Vec<(String, String)> = store
            .ordered_folders()
            .into_iter()
            .filter(|(g, _)| {
                id.as_deref()
                    .is_none_or(|self_id| !store.is_descendant(&g.id, self_id))
            })
            .map(|(g, _)| {
                let path = store.folder_path(&g.id);
                (g.id, path)
            })
            .collect();
        let name = cx.new(|cx| TextInput::new("Producción, Europa, Clientes…", cx).with_text(text));
        let sub = cx.subscribe_in(&name, window, |d, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Submit => d.save(window, cx),
            InputEvent::Cancel => close_modal(&d.workspace, window, cx),
            InputEvent::Changed if d.error.take().is_some() => cx.notify(),
            _ => {}
        });
        name.read(cx).focus(window);
        Self {
            workspace,
            id,
            parent,
            parent_choices,
            name,
            error: None,
            focus: cx.focus_handle(),
            _sub: sub,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim().to_string();
        if name.is_empty() {
            self.error = Some("Escribe un nombre para la carpeta.".into());
            cx.notify();
            return;
        }
        let id = self.id.clone();
        let parent = self.parent.clone();
        let res = Store::load().and_then(|mut s| {
            let valid_parent = parent.filter(|pid| s.groups.iter().any(|g| &g.id == pid));
            if let (Some(self_id), Some(pid)) = (&id, &valid_parent)
                && s.is_descendant(pid, self_id)
            {
                return Err("No puedes mover una carpeta dentro de sí misma.".into());
            }
            if s.groups
                .iter()
                .any(|g| g.name == name && g.parent == valid_parent && Some(&g.id) != id.as_ref())
            {
                return Err(format!("Ya existe una carpeta «{name}» en esta ubicación."));
            }
            match &id {
                Some(id) => {
                    if let Some(g) = s.groups.iter_mut().find(|g| &g.id == id) {
                        g.name = name.clone();
                        g.parent = valid_parent;
                    }
                }
                None => {
                    s.create_folder(&name, valid_parent);
                }
            }
            s.save()
        });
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

impl Render for GroupDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        let title = if self.id.is_some() {
            "Editar carpeta"
        } else if self.parent.is_some() {
            "Nueva subcarpeta"
        } else {
            "Nueva carpeta"
        };

        let mut parents = div().flex().flex_wrap().gap(px(6.)).child(
            chip("parent-root", "Raíz", self.parent.is_none()).on_click(cx.listener(|d, _, _, cx| {
                d.parent = None;
                cx.notify();
            })),
        );
        for (i, (pid, path)) in self.parent_choices.iter().enumerate() {
            let pid = pid.clone();
            let on = self.parent.as_deref() == Some(pid.as_str());
            parents = parents.child(
                chip(("parent", i), path.clone(), on).on_click(cx.listener(move |d, _, _, cx| {
                    d.parent = Some(pid.clone());
                    cx.notify();
                })),
            );
        }

        dialog_frame(440.)
            .id("group-dialog")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|d, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    close_modal(&d.workspace, window, cx);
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
                    .child(title),
            )
            .child(
                div()
                    .p(px(18.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(field("Nombre", self.name.clone()))
                    .when(!self.parent_choices.is_empty(), |d| {
                        d.child(field(
                            "Ubicación",
                            div().id("parent-list").max_h(px(140.)).overflow_y_scroll().child(parents),
                        ))
                    })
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
                        crate::ui::btn("g-cancel", "Cancelar", crate::ui::ButtonKind::Ghost)
                            .on_click(cx.listener(|d, _, window, cx| close_modal(&d.workspace, window, cx))),
                    )
                    .child(
                        button("g-save", "Guardar", true).on_click(cx.listener(|d, _, window, cx| d.save(window, cx))),
                    ),
            )
    }
}
