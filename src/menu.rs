//! Popup context menus and a one-field text prompt dialog.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::profiles::COLORS;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{color_by_name, theme, to_hsla};
use crate::workspace::Workspace;

pub type Callback = Rc<dyn Fn(&mut Window, &mut App)>;

pub enum Entry {
    Item {
        label: SharedString,
        shortcut: Option<&'static str>,
        danger: bool,
        enabled: bool,
        action: Callback,
    },
    Separator,
    /// A row of color dots; None = no color.
    Colors(Rc<dyn Fn(Option<&'static str>, &mut Window, &mut App)>),
}

impl Entry {
    pub fn item(label: impl Into<SharedString>, action: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Entry::Item {
            label: label.into(),
            shortcut: None,
            danger: false,
            enabled: true,
            action: Rc::new(action),
        }
    }

    pub fn shortcut(mut self, s: &'static str) -> Self {
        if let Entry::Item { shortcut, .. } = &mut self {
            *shortcut = Some(s);
        }
        self
    }

    pub fn danger(mut self) -> Self {
        if let Entry::Item { danger, .. } = &mut self {
            *danger = true;
        }
        self
    }

    pub fn enabled(mut self, on: bool) -> Self {
        if let Entry::Item { enabled, .. } = &mut self {
            *enabled = on;
        }
        self
    }
}

// ---- keyboard navigation -------------------------------------------------------
//
// Menus are plain elements drawn by whichever view owns them, so they never
// hold the focus. Instead, the open menu registers itself here while it is
// on screen and a keystroke interceptor (installed once at startup) steers it
// with ↑ ↓ Intro Esc. `alive` dies with the frame that last drew the menu, so
// a menu that simply stops being drawn never keeps eating keys.

struct Nav {
    alive: Weak<()>,
    /// Enabled items, in order: (index among entries, action).
    items: Vec<(usize, Callback)>,
    on_close: Callback,
    highlighted: Option<usize>,
    /// Where the menu opened: a menu at another spot is a new menu.
    position: Point<Pixels>,
}

thread_local! {
    static NAV: RefCell<Option<Nav>> = const { RefCell::new(None) };
}

/// Entry index under keyboard focus in the menu being drawn now.
fn highlighted_entry() -> Option<usize> {
    NAV.with(|n| {
        let n = n.borrow();
        let n = n.as_ref()?;
        n.alive.upgrade()?;
        n.items.get(n.highlighted?).map(|(i, _)| *i)
    })
}

/// Install once: routes arrow keys, Intro and Esc to the open menu.
pub fn install_keyboard(cx: &mut App) {
    cx.intercept_keystrokes(|ev, window, cx| {
        let key = ev.keystroke.key.as_str();
        if !matches!(key, "up" | "down" | "enter" | "escape") || ev.keystroke.modifiers.modified() {
            return;
        }
        let choice = NAV.with(|n| {
            let mut n = n.borrow_mut();
            let nav = n.as_mut()?;
            nav.alive.upgrade()?;
            let len = nav.items.len();
            match key {
                "down" | "up" if len > 0 => {
                    let next = match (nav.highlighted, key) {
                        (None, "down") => 0,
                        (None, _) => len - 1,
                        (Some(i), "down") => (i + 1) % len,
                        (Some(i), _) => (i + len - 1) % len,
                    };
                    nav.highlighted = Some(next);
                    Some(None)
                }
                "enter" => {
                    let action = nav.highlighted.and_then(|i| nav.items.get(i)).map(|(_, a)| a.clone());
                    Some(Some((nav.on_close.clone(), action)))
                }
                "escape" => Some(Some((nav.on_close.clone(), None))),
                _ => Some(None),
            }
        });
        let Some(choice) = choice else { return };
        cx.stop_propagation();
        match choice {
            None => window.refresh(),
            Some((close, action)) => {
                NAV.with(|n| n.borrow_mut().take());
                close(window, cx);
                if let Some(action) = action {
                    action(window, cx);
                }
                window.refresh();
            }
        }
    })
    .detach();
}

/// A menu at `position` (window coordinates). `on_close` runs after any
/// choice and on a click outside.
pub fn context_menu(position: Point<Pixels>, entries: Vec<Entry>, on_close: Callback) -> impl IntoElement {
    let t = theme();
    // Keep the keyboard highlight while the same menu is redrawn.
    let alive = Rc::new(());
    let highlighted = NAV.with(|n| {
        n.borrow()
            .as_ref()
            .filter(|n| n.alive.upgrade().is_some() && n.position == position)
            .and_then(|n| n.highlighted)
    });
    let nav_items: Vec<(usize, Callback)> = entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| match e {
            Entry::Item {
                enabled: true, action, ..
            } => Some((i, action.clone())),
            _ => None,
        })
        .collect();
    let highlighted = highlighted.filter(|h| *h < nav_items.len());
    NAV.with(|n| {
        *n.borrow_mut() = Some(Nav {
            alive: Rc::downgrade(&alive),
            items: nav_items,
            on_close: on_close.clone(),
            highlighted,
            position,
        })
    });
    let current = highlighted_entry();
    let mut menu = div()
        .id("context-menu")
        .min_w(px(200.))
        .py(px(4.))
        .flex()
        .flex_col()
        .rounded(px(10.))
        .bg(crate::theme::surface_elevated(t))
        .border_1()
        .border_color(crate::theme::hairline_strong(t))
        .shadow_lg()
        .text_size(px(13.))
        .text_color(to_hsla(t.foreground))
        .font_family(".SystemUIFont")
        .occlude()
        .on_mouse_down_out({
            let close = on_close.clone();
            move |_, window, cx| {
                // Holding `alive` here ties the keyboard routing to this frame.
                let _ = &alive;
                close(window, cx)
            }
        });
    for (i, e) in entries.into_iter().enumerate() {
        match e {
            Entry::Separator => menu = menu.child(div().my(px(4.)).h(px(1.)).bg(crate::theme::hairline(t))),
            Entry::Item {
                label,
                shortcut,
                danger,
                enabled,
                action,
            } => {
                let close = on_close.clone();
                let group = SharedString::from(format!("menu-item-{i}"));
                let hot_bg = if danger { to_hsla(t.ansi[1]) } else { to_hsla(t.accent) };
                let hot_fg = if danger { white() } else { crate::theme::on_accent(t) };
                let lit = enabled && current == Some(i);
                menu = menu.child(
                    div()
                        .id(("menu-item", i))
                        .group(group.clone())
                        .mx(px(4.))
                        .px(px(10.))
                        .h(px(26.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(20.))
                        .rounded(px(5.))
                        .when(danger, |d| d.text_color(to_hsla(t.ansi[1])))
                        .when(!enabled, |d| d.text_color(to_hsla(t.muted)).opacity(0.6))
                        .when(lit, |d| d.bg(hot_bg).text_color(hot_fg))
                        .when(enabled, |d| d.hover(move |d| d.bg(hot_bg).text_color(hot_fg)))
                        .child(label)
                        .when_some(shortcut, |d, s| {
                            d.child(
                                div()
                                    .text_color(if lit { hot_fg.opacity(0.8) } else { to_hsla(t.muted) })
                                    .when(enabled, |d| {
                                        d.group_hover(group, move |d| d.text_color(hot_fg.opacity(0.8)))
                                    })
                                    .child(s),
                            )
                        })
                        .when(enabled, |d| {
                            d.on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                close(window, cx);
                                action(window, cx);
                            })
                        }),
                );
            }
            Entry::Colors(pick) => {
                let mut row = div().flex().items_center().gap(px(7.)).px(px(14.)).py(px(6.));
                let none = {
                    let (pick, close) = (pick.clone(), on_close.clone());
                    div()
                        .id(("menu-color-none", i))
                        .size(px(18.))
                        .rounded_full()
                        .cursor_pointer()
                        .border_1()
                        .border_color(crate::theme::hairline_strong(t))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::ui::icon("close", 10., to_hsla(t.muted)))
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            close(window, cx);
                            pick(None, window, cx);
                        })
                };
                row = row.child(none);
                for c in COLORS {
                    let (pick, close) = (pick.clone(), on_close.clone());
                    row = row.child(
                        div()
                            .id(SharedString::from(format!("menu-color-{c}-{i}")))
                            .size(px(16.))
                            .rounded_full()
                            .bg(to_hsla(color_by_name(c)))
                            .hover(|d| d.border_2().border_color(to_hsla(t.foreground)))
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                close(window, cx);
                                pick(Some(c), window, cx);
                            }),
                    );
                }
                menu = menu.child(row);
            }
        }
    }
    deferred(
        anchored()
            .position(position)
            .snap_to_window_with_margin(px(8.))
            .child(menu),
    )
    .with_priority(2)
}

// ---- text prompt ---------------------------------------------------------------

type PromptSubmit = Rc<dyn Fn(String, &mut Window, &mut App) -> Result<(), String>>;

pub struct PromptDialog {
    title: SharedString,
    confirm: SharedString,
    input: Entity<TextInput>,
    error: Option<String>,
    /// Returns Err(message) to keep the dialog open.
    on_submit: PromptSubmit,
    _sub: Subscription,
}

impl PromptDialog {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().to_string();
        let cb = self.on_submit.clone();
        match cb(text, window, cx) {
            Ok(()) => close_modal(window, cx),
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }
}

fn close_modal(window: &mut Window, cx: &mut App) {
    if let Some(Some(ws)) = window.root::<Workspace>() {
        ws.update(cx, |ws, cx| ws.close_modal(window, cx));
    }
}

/// Ask for one line of text in a modal over this window's workspace.
pub fn prompt_text(
    window: &mut Window,
    cx: &mut App,
    title: impl Into<SharedString>,
    initial: impl Into<String>,
    confirm: impl Into<SharedString>,
    on_submit: impl Fn(String, &mut Window, &mut App) -> Result<(), String> + 'static,
) {
    let Some(Some(ws)) = window.root::<Workspace>() else {
        return;
    };
    let (title, initial, confirm) = (title.into(), initial.into(), confirm.into());
    let dialog = cx.new(|cx| {
        let input = cx.new(|cx| TextInput::new("", cx).with_text(initial));
        let sub = cx.subscribe_in(
            &input,
            window,
            |d: &mut PromptDialog, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Submit => d.submit(window, cx),
                InputEvent::Cancel => close_modal(window, cx),
                _ => {}
            },
        );
        input.read(cx).focus(window);
        // Select everything so typing replaces the suggestion.
        input.update(cx, |i, _| i.select_all());
        PromptDialog {
            title,
            confirm,
            input,
            error: None,
            on_submit: Rc::new(on_submit),
            _sub: sub,
        }
    });
    ws.update(cx, |ws, cx| ws.open_modal(dialog.into(), cx));
}

impl Render for PromptDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        crate::ui::sheet_frame(380.)
            .id("prompt-dialog")
            .child(
                div()
                    .px(px(16.))
                    .pt(px(14.))
                    .pb(px(10.))
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.title.clone()),
            )
            .child(
                div()
                    .px(px(16.))
                    .pb(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(self.input.clone())
                    .when_some(self.error.clone(), |d, e| {
                        d.child(div().text_size(px(12.)).text_color(to_hsla(t.ansi[1])).child(e))
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .p(px(14.))
                    .border_t_1()
                    .border_color(to_hsla(t.border))
                    .child(div().flex_1())
                    .child(
                        crate::ui::btn("p-cancel", tr!("Cancel"), crate::ui::ButtonKind::Secondary)
                            .on_click(|_, window, cx| close_modal(window, cx)),
                    )
                    .child(
                        crate::ui::btn("p-ok", self.confirm.clone(), crate::ui::ButtonKind::Primary)
                            .on_click(cx.listener(|d, _, window, cx| d.submit(window, cx))),
                    ),
            )
    }
}
