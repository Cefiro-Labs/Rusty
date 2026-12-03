//! Gateway editor sheet (name, type, address, color) and the chip row that
//! profiles and folders use to choose their gateway.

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
}

impl Kind {
    const ALL: [Kind; 4] = [Kind::Socks5, Kind::Http, Kind::Command, Kind::Ssh];

    fn label(self) -> &'static str {
        match self {
            Kind::Socks5 => "SOCKS5",
            Kind::Http => "HTTP CONNECT",
            Kind::Command => "Comando",
            Kind::Ssh => "Salto SSH",
        }
    }

    fn field(self) -> &'static str {
        match self {
            Kind::Socks5 | Kind::Http => "Dirección del proxy",
            Kind::Command => "Comando",
            Kind::Ssh => "Servidor SSH",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Kind::Socks5 => "127.0.0.1:1080 o usuario:clave@proxy:1080",
            Kind::Http => "proxy.empresa.lan:3128",
            Kind::Command => "nc -X 5 -x 127.0.0.1:1080 %h %p",
            Kind::Ssh => "bastion, usuario@salto.empresa.com:22 o a,b",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Kind::Socks5 => "Los nombres se resuelven en el proxy, no en el Mac.",
            Kind::Http => "El proxy debe permitir CONNECT al puerto de cada protocolo.",
            Kind::Command => "Debe conectar su entrada y salida con %h:%p (%r es el usuario).",
            Kind::Ssh => "Un alias de ~/.ssh/config o usuario@host[:puerto]. Abre un túnel por conexión, como ssh -J.",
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
            GatewayKind::Missing => (Kind::Socks5, String::new()),
        }
    }

    fn build(self, value: String) -> GatewayKind {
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
        }
    }
}

pub struct GatewayDialog {
    workspace: WeakEntity<Workspace>,
    id: String,
    existing: bool,
    kind: Kind,
    color: Option<String>,
    name: Entity<TextInput>,
    value: Entity<TextInput>,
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
        let subs = vec![
            cx.subscribe_in(&name, window, on_event),
            cx.subscribe_in(&value, window, on_event),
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
        if value.is_empty() {
            self.error = Some(format!("Falta: {}.", self.kind.field().to_lowercase()));
            cx.notify();
            return;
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
            kind: self.kind.build(value),
        };
        let res = Store::load().and_then(|mut s| {
            if s.gateways.iter().any(|g| g.name == name && g.id != gw.id) {
                return Err(format!("Ya existe un gateway «{name}»."));
            }
            s.upsert_gateway(gw);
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
                    .child(field(
                        self.kind.field(),
                        div().flex().flex_col().gap(px(6.)).child(self.value.clone()).child(hint),
                    ))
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
