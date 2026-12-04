//! Logs of the gateway micro-VM shown inside the app: what a VPN client
//! logged for one gateway, the daemon that runs the VM, the VM's console and
//! its network helper. Refreshed every two seconds while open.

use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::theme::{theme, to_hsla};
use crate::ui::ButtonKind;
use crate::workspace::Workspace;

/// Lines kept from each log file.
const MAX_LINES: usize = 2000;

#[derive(Clone, PartialEq)]
enum Source {
    /// The VPN client of a gateway: (id, name).
    Tunnel(String, String),
    Daemon,
    Console,
    Network,
}

impl Source {
    fn label(&self) -> SharedString {
        match self {
            Source::Tunnel(_, name) => name.clone().into(),
            Source::Daemon => tr!("VM").into(),
            Source::Console => tr!("Console").into(),
            Source::Network => tr!("Network").into(),
        }
    }

    /// Read in the background: the VM answers over a socket.
    fn read(&self) -> Option<Vec<String>> {
        match self {
            Source::Tunnel(id, _) => crate::vmd::tunnel_log(id),
            Source::Daemon => crate::vmd::log_tail("vmd.log", MAX_LINES),
            Source::Console => crate::vmd::log_tail("console.log", MAX_LINES),
            Source::Network => crate::vmd::log_tail("gvproxy.log", MAX_LINES),
        }
    }

    /// Shown when there is nothing to read.
    fn empty(&self) -> &'static str {
        match self {
            Source::Tunnel(..) => tr!("This VPN isn't running in the VM, so it has no log now."),
            _ => tr!("Nothing logged yet."),
        }
    }
}

pub struct LogsDialog {
    sources: Vec<Source>,
    current: usize,
    /// `None` until the first read, then `Some(None)` when there is no log.
    lines: Option<Option<Vec<String>>>,
    scroll: ScrollHandle,
    /// Follow new lines while the view is at the bottom.
    follow: bool,
    /// The log was just copied: the button says so for a moment.
    copied: bool,
    /// Holds the keyboard while the logs are open, so Esc closes them and
    /// nothing typed reaches the terminal behind.
    focus: FocusHandle,
    _poll: Task<()>,
}

/// Open the logs over this window's workspace, on the log of gateway
/// `(id, name)` when one is given.
pub fn open(gateway: Option<(String, String)>, window: &mut Window, cx: &mut App) {
    let Some(Some(ws)) = window.root::<Workspace>() else {
        return;
    };
    let dialog = cx.new(|cx| {
        let mut sources: Vec<Source> = gateway.map(|(id, name)| Source::Tunnel(id, name)).into_iter().collect();
        sources.extend([Source::Daemon, Source::Console, Source::Network]);
        let poll = cx.spawn(async move |this, cx| {
            loop {
                let Ok(source) = this.update(cx, |d: &mut LogsDialog, _| d.sources[d.current].clone()) else {
                    break;
                };
                let lines = cx.background_executor().spawn(async move { source.read() }).await;
                if this.update(cx, |d: &mut LogsDialog, cx| d.show(lines, cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        });
        let focus = cx.focus_handle();
        window.focus(&focus);
        LogsDialog {
            sources,
            current: 0,
            lines: None,
            scroll: ScrollHandle::new(),
            follow: true,
            copied: false,
            focus,
            _poll: poll,
        }
    });
    ws.update(cx, |ws, cx| ws.open_modal(dialog.into(), cx));
}

impl LogsDialog {
    fn show(&mut self, lines: Option<Vec<String>>, cx: &mut Context<Self>) {
        // Still at the bottom (or never scrolled): keep following.
        let offset = self.scroll.offset().y;
        let max = self.scroll.max_offset().height;
        self.follow = self.lines.is_none() || -offset >= max - px(4.);
        if self.lines.as_ref() != Some(&lines) {
            self.lines = Some(lines);
            if self.follow {
                self.scroll.scroll_to_bottom();
            }
            cx.notify();
        }
    }

    fn select(&mut self, i: usize, cx: &mut Context<Self>) {
        if i == self.current {
            return;
        }
        self.current = i;
        self.lines = None;
        self.copied = false;
        let source = self.sources[i].clone();
        cx.spawn(async move |this, cx| {
            let lines = cx.background_executor().spawn(async move { source.read() }).await;
            let _ = this.update(cx, |d, cx| {
                if d.current == i {
                    d.show(lines, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let _ = this.update(cx, |d, cx| {
                d.copied = false;
                cx.notify();
            });
        })
        .detach();
    }
}

impl Focusable for LogsDialog {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for LogsDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        let tabs = self
            .sources
            .iter()
            .enumerate()
            .fold(div().flex().flex_wrap().gap(px(6.)), |d, (i, s)| {
                d.child(
                    crate::ui::chip(("log-src", i), s.label(), i == self.current)
                        .on_click(cx.listener(move |d, _, _, cx| d.select(i, cx))),
                )
            });

        let body = match &self.lines {
            None => div().text_color(to_hsla(t.muted)).child(tr!("Loading…")),
            Some(None) => div()
                .text_color(to_hsla(t.muted))
                .child(self.sources[self.current].empty()),
            Some(Some(lines)) if lines.is_empty() => {
                div().text_color(to_hsla(t.muted)).child(tr!("Nothing logged yet."))
            }
            Some(Some(lines)) => lines.iter().fold(div().flex().flex_col(), |d, l| {
                d.child(div().whitespace_nowrap().child(SharedString::from(l.clone())))
            }),
        };
        let text = match &self.lines {
            Some(Some(lines)) if !lines.is_empty() => Some(lines.join("\n")),
            _ => None,
        };

        let copied = self.copied;
        crate::ui::sheet_frame(760.)
            .id("logs-dialog")
            .track_focus(&self.focus)
            .on_key_down(|ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    crate::ui::close_active_modal(window, cx);
                    cx.stop_propagation();
                }
            })
            .child(
                div()
                    .flex_none()
                    .px(px(16.))
                    .pt(px(14.))
                    .pb(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr!("Logs")),
                    )
                    .child(tabs),
            )
            .child(
                div()
                    .id("log-lines")
                    .track_scroll(&self.scroll)
                    .overflow_scroll()
                    .mx(px(16.))
                    .mb(px(12.))
                    // Shrinks in a small window, so the buttons below stay in view.
                    .h(px(420.))
                    .min_h(px(120.))
                    .p(px(10.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(crate::theme::hairline(t))
                    .bg(to_hsla(t.background))
                    .font_family(crate::theme::mono_font())
                    .text_size(px(11.5))
                    .line_height(px(17.))
                    .child(body),
            )
            .child(
                crate::ui::sheet_footer()
                    .when_some(text, |d, text| {
                        d.child(
                            crate::ui::btn(
                                "log-copy",
                                if copied { tr!("Copied!") } else { tr!("Copy") },
                                ButtonKind::Ghost,
                            )
                            .when(copied, |b| b.text_color(to_hsla(t.accent)))
                            .on_click(cx.listener(move |d, _, _, cx| d.copy(text.clone(), cx))),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        crate::ui::btn("log-close", tr!("Close"), ButtonKind::Secondary)
                            .on_click(|_, window, cx| crate::ui::close_active_modal(window, cx)),
                    ),
            )
    }
}
