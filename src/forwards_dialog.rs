//! Port forwards of an open SSH tab, editable while connected.

use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::forward::{Forward, ForwardKind, Forwards, Status};
use crate::ssh::HandleSlot;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{theme, to_hsla};
use crate::workspace::Workspace;

pub struct ForwardsDialog {
    title: String,
    forwards: Arc<Forwards>,
    slot: HandleSlot,
    kind: ForwardKind,
    input: Entity<TextInput>,
    error: Option<String>,
    _sub: Subscription,
    _poll: Task<()>,
}

fn close(window: &mut Window, cx: &mut App) {
    if let Some(Some(ws)) = window.root::<Workspace>() {
        ws.update(cx, |ws, cx| ws.close_modal(window, cx));
    }
}

fn placeholder(k: ForwardKind) -> &'static str {
    match k {
        ForwardKind::Local => tr!("local port:destination:port  (8080:localhost:80)"),
        ForwardKind::Remote => tr!("remote port:local destination:port  (9000:localhost:3000)"),
        ForwardKind::Dynamic => tr!("local SOCKS port  (1080)"),
    }
}

/// Open the dialog over this window's workspace.
pub fn open(title: String, forwards: Arc<Forwards>, slot: HandleSlot, window: &mut Window, cx: &mut App) {
    let Some(Some(ws)) = window.root::<Workspace>() else {
        return;
    };
    let dialog = cx.new(|cx| {
        let input = cx.new(|cx| TextInput::new(placeholder(ForwardKind::Local), cx));
        let sub = cx.subscribe_in(
            &input,
            window,
            |d: &mut ForwardsDialog, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Submit => d.add(cx),
                InputEvent::Cancel => close(window, cx),
                _ => {}
            },
        );
        input.read(cx).focus(window);
        // Statuses change in the background (listening, errors).
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        ForwardsDialog {
            title,
            forwards,
            slot,
            kind: ForwardKind::Local,
            input,
            error: None,
            _sub: sub,
            _poll: poll,
        }
    });
    ws.update(cx, |ws, cx| ws.open_modal(dialog.into(), cx));
}

impl ForwardsDialog {
    fn add(&mut self, cx: &mut Context<Self>) {
        let spec = self.input.read(cx).text().trim().to_string();
        if spec.is_empty() {
            return;
        }
        let handle = self.slot.lock().unwrap_or_else(|e| e.into_inner()).clone();
        match self.forwards.add(Forward { kind: self.kind, spec }, handle) {
            Ok(()) => {
                self.error = None;
                self.input.update(cx, |i, cx| {
                    i.set_text("");
                    cx.notify();
                });
            }
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }
}

impl Render for ForwardsDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        let connected = self.slot.lock().unwrap_or_else(|e| e.into_inner()).is_some();
        let mut list = div().flex().flex_col().gap(px(6.));
        let entries = self.forwards.list();
        if entries.is_empty() {
            list = list.child(
                div()
                    .text_size(px(12.))
                    .text_color(to_hsla(t.muted))
                    .child(tr!("No forwarding.")),
            );
        }
        for e in entries {
            let (label, color) = match &e.status {
                Status::Active => (tr!("active").to_string(), t.ansi[2]),
                Status::Pending if connected => (tr!("starting…").into(), t.muted),
                Status::Pending => (tr!("on connect").into(), t.muted),
                Status::Failed(err) => (format!("error: {err}"), t.ansi[1]),
            };
            let id = e.id;
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.5))
                    .child(
                        div()
                            .flex_none()
                            .w(px(54.))
                            .text_size(px(11.))
                            .text_color(to_hsla(t.muted))
                            .child(e.forward.kind.label()),
                    )
                    .child(div().flex_1().min_w_0().child(e.forward.describe()))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(11.))
                            .text_color(to_hsla(color))
                            .child(label),
                    )
                    .child(
                        crate::ui::icon_btn(("fw-del", id as usize), "trash", 24., false).on_click(cx.listener(
                            move |d, _, _, cx| {
                                let handle = d.slot.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                d.forwards.remove(id, handle);
                                cx.notify();
                            },
                        )),
                    ),
            );
        }

        let kinds = [ForwardKind::Local, ForwardKind::Remote, ForwardKind::Dynamic]
            .into_iter()
            .fold(div().flex().flex_none().gap(px(4.)), |d, k| {
                let on = self.kind == k;
                d.child(
                    div()
                        .id(SharedString::from(format!("k-{}", k.label())))
                        .px(px(9.))
                        .h(px(24.))
                        .flex()
                        .items_center()
                        .rounded(px(6.))
                        .text_size(px(12.))
                        .border_1()
                        .border_color(to_hsla(if on { t.accent } else { t.border }))
                        .when(on, |d| d.bg(to_hsla(t.accent).opacity(0.15)))
                        .when(!on, |d| d.text_color(to_hsla(t.muted)))
                        .child(k.label())
                        .on_click(cx.listener(move |d, _, _, cx| {
                            d.kind = k;
                            d.input.update(cx, |i, cx| {
                                i.set_placeholder(placeholder(k));
                                cx.notify();
                            });
                            cx.notify();
                        })),
                )
            });

        crate::ui::sheet_frame(560.)
            .id("forwards-dialog")
            .child(
                div()
                    .px(px(16.))
                    .pt(px(14.))
                    .pb(px(4.))
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr!("Forwarding · {}", self.title)),
            )
            .child(
                div()
                    .px(px(16.))
                    .pb(px(10.))
                    .text_size(px(11.5))
                    .text_color(to_hsla(t.muted))
                    .child(tr!("Only for this tab; to keep them, add them to the connection.")),
            )
            .child(div().px(px(16.)).pb(px(12.)).child(list))
            .child(
                div()
                    .px(px(16.))
                    .pb(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(kinds)
                    .child(div().flex_1().min_w_0().child(self.input.clone()))
                    .child(
                        crate::ui::btn("fw-add", tr!("Add"), crate::ui::ButtonKind::Primary)
                            .on_click(cx.listener(|d, _, _, cx| d.add(cx))),
                    ),
            )
            .when_some(self.error.clone(), |d, e| {
                d.child(
                    div()
                        .px(px(16.))
                        .pb(px(10.))
                        .text_size(px(12.))
                        .text_color(to_hsla(t.ansi[1]))
                        .child(e),
                )
            })
            .child(
                div()
                    .flex()
                    .px(px(18.))
                    .py(px(12.))
                    .border_t_1()
                    .border_color(crate::theme::hairline(t))
                    .child(div().flex_1())
                    .child(
                        crate::ui::btn("fw-close", tr!("Close"), crate::ui::ButtonKind::Secondary)
                            .on_click(|_, window, cx| close(window, cx)),
                    ),
            )
    }
}
