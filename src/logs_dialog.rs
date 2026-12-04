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
        LogsDialog {
            sources,
            current: 0,
            lines: None,
            scroll: ScrollHandle::new(),
            follow: true,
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

        crate::ui::sheet_frame(760.)
            .id("logs-dialog")
            .child(
                div()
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
                    .h(px(420.))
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
                div()
                    .flex()
                    .gap(px(8.))
                    .px(px(18.))
                    .py(px(12.))
                    .mt(px(12.))
                    .border_t_1()
                    .border_color(crate::theme::hairline(t))
                    .when_some(text, |d, text| {
                        d.child(
                            crate::ui::btn("log-copy", tr!("Copy"), ButtonKind::Ghost).on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                            }),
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
