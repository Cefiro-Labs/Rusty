//! Port forwards of an open SSH tab, editable while connected: each one with
//! its live state (and its error right under it), and whether it came with
//! the connection or was added in this tab only.

use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::forward::{Forward, ForwardKind, Forwards, Status};
use crate::ssh::HandleSlot;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{hairline, hairline_strong, mono_font, theme, to_hsla};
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
                InputEvent::Cancel => crate::ui::close_active_modal(window, cx),
                InputEvent::Changed if d.error.take().is_some() => cx.notify(),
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
        let muted = to_hsla(t.muted);
        let connected = self.slot.lock().unwrap_or_else(|e| e.into_inner()).is_some();
        // Scrolls by itself, so many forwards never push the buttons out.
        let mut list = div()
            .id("fw-list")
            .flex()
            .flex_col()
            .max_h(px(260.))
            .overflow_y_scroll();
        let entries = self.forwards.list();
        if entries.is_empty() {
            list = list.child(div().text_size(px(12.)).text_color(muted).child(tr!("No forwarding.")));
        } else {
            list = list.border_t_1().border_color(hairline(t));
        }
        for e in entries {
            // A dot and a short word; a failure says why on its own line.
            let (dot, label, error) = match &e.status {
                Status::Active => (Some(to_hsla(t.ansi[2])), Some(tr!("active")), None),
                Status::Pending if connected => (Some(to_hsla(t.ansi[3])), Some(tr!("starting…")), None),
                Status::Pending => (None, Some(tr!("on connect")), None),
                Status::Failed(err) => (Some(to_hsla(t.ansi[1])), None, Some(tr!("error: {err}", err = err))),
            };
            let (tag, tag_tip) = if e.saved {
                (tr!("Saved"), tr!("Part of the connection: every tab of it starts it."))
            } else {
                (
                    tr!("This tab only"),
                    tr!("Added in this tab: it goes away when the tab closes."),
                )
            };
            let id = e.id;
            list = list.child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .py(px(6.))
                    .border_b_1()
                    .border_color(hairline(t))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(54.))
                                    .text_size(px(11.))
                                    .text_color(muted)
                                    .child(e.forward.kind.label()),
                            )
                            .child(
                                // Wraps rather than truncates: for a forward added
                                // only in this tab, this is the one place it shows.
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(mono_font())
                                    .text_size(px(12.))
                                    .child(e.forward.describe()),
                            )
                            .child(
                                div()
                                    .id(("fw-tag", id as usize))
                                    .flex_none()
                                    .px(px(6.))
                                    .py(px(1.))
                                    .rounded(px(4.))
                                    .border_1()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .when(e.saved, |d| d.border_color(hairline_strong(t)).text_color(muted))
                                    .when(!e.saved, |d| {
                                        d.border_color(to_hsla(t.accent).opacity(0.45))
                                            .bg(to_hsla(t.accent).opacity(0.10))
                                            .text_color(to_hsla(t.foreground))
                                    })
                                    .tooltip(crate::ui::tooltip(tag_tip))
                                    .child(tag),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .text_size(px(11.))
                                    .text_color(muted)
                                    .child(crate::ui::status_dot(dot, 7.))
                                    .when_some(label, |d, l| d.child(l)),
                            )
                            .child(
                                crate::ui::icon_btn(("fw-del", id as usize), "trash", 24., false)
                                    .tooltip(crate::ui::tooltip(tr!("Remove from this tab")))
                                    .on_click(cx.listener(move |d, _, window, cx| {
                                        let handle = d.slot.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                        d.forwards.remove(id, handle);
                                        // Back to the field, so Return and Escape keep working.
                                        d.input.read(cx).focus(window);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .when_some(error, |d, err| {
                        d.child(
                            div()
                                .pl(px(62.))
                                .text_size(px(11.5))
                                .text_color(to_hsla(t.ansi[1]))
                                .child(err),
                        )
                    }),
            );
        }

        let kinds = [ForwardKind::Local, ForwardKind::Remote, ForwardKind::Dynamic]
            .into_iter()
            .fold(div().flex().flex_none().gap(px(4.)), |d, k| {
                let on = self.kind == k;
                d.child(
                    crate::ui::chip(("fw-kind", k as usize), k.label(), on).on_click(cx.listener(
                        move |d, _, window, cx| {
                            d.kind = k;
                            d.error = None;
                            d.input.update(cx, |i, cx| {
                                i.set_placeholder(placeholder(k));
                                cx.notify();
                            });
                            // Back to the field, so typing and Return keep working.
                            d.input.read(cx).focus(window);
                            cx.notify();
                        },
                    )),
                )
            });

        crate::ui::sheet_frame(560.)
            .id("forwards-dialog")
            .child(crate::ui::sheet_title_bar(
                "link",
                tr!("Forwarding · {}", self.title),
                crate::ui::sheet_close_btn("fw-x").on_click(|_, window, cx| crate::ui::close_active_modal(window, cx)),
            ))
            .child(
                div()
                    .px(px(16.))
                    .pt(px(12.))
                    .pb(px(10.))
                    .text_size(px(11.5))
                    .text_color(muted)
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
            .when_some(self.error.clone(), |d, e| d.child(crate::ui::error_bar(e)))
            .child(
                crate::ui::sheet_footer().child(div().flex_1()).child(
                    crate::ui::btn("fw-close", tr!("Close"), crate::ui::ButtonKind::Secondary)
                        .on_click(|_, window, cx| crate::ui::close_active_modal(window, cx)),
                ),
            )
    }
}
