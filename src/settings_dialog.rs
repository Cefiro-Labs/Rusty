//! Settings window (⌘,). Changes apply immediately and are saved.

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::profile_editor::{button, dialog_frame};
use crate::settings::{self, CursorKind, RightClick, Settings};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{THEMES, theme, to_hsla};
use crate::workspace::Workspace;

/// Installed fonts whose glyphs all have the same width (cached once).
pub fn monospace_fonts(window: &Window) -> Vec<String> {
    static CACHED: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    CACHED
        .get_or_init(|| {
            let ts = window.text_system();
            let fallback = ts.resolve_font(&font("Rusty-no-existe"));
            let mut v: Vec<String> = ts
                .all_font_names()
                .into_iter()
                .filter(|n| !n.starts_with('.'))
                // Symbol fonts have equal widths too.
                .filter(|n| {
                    !["Wingdings", "Webdings", "Dingbats", "Symbol"]
                        .iter()
                        .any(|s| n.contains(s))
                })
                .filter(|n| {
                    let id = ts.resolve_font(&font(n.clone()));
                    if id == fallback {
                        return false;
                    }
                    let w = |c| ts.advance(id, px(13.), c).map(|s| s.width).ok();
                    matches!((w('i'), w('m'), w('W')), (Some(a), Some(b), Some(c)) if a == b && b == c && a > px(0.))
                })
                .collect();
            v.sort_by_key(|n| n.to_lowercase());
            v.dedup();
            v
        })
        .clone()
}

pub struct SettingsDialog {
    font: Entity<TextInput>,
    fonts: Vec<String>,
    font_error: Option<String>,
    focus: FocusHandle,
    _sub: Subscription,
}

fn change(f: impl FnOnce(&mut Settings), cx: &mut App) {
    settings::update(f);
    cx.refresh_windows();
}

fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    let t = theme();
    div()
        .id(id)
        .px(px(10.))
        .h(px(24.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .text_size(px(12.))
        .border_1()
        .border_color(to_hsla(if on { t.accent } else { t.border }))
        .when(on, |d| {
            d.bg(to_hsla(t.accent).opacity(0.15)).text_color(to_hsla(t.foreground))
        })
        .when(!on, |d| {
            d.text_color(to_hsla(t.muted)).hover(|d| d.bg(to_hsla(t.surface_hover)))
        })
        .child(label.into())
}

fn row(label: &'static str, child: impl IntoElement) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(14.))
        .child(
            div()
                .w(px(130.))
                .flex_none()
                .pt(px(4.))
                .text_size(px(12.5))
                .text_color(to_hsla(theme().muted))
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(child))
}

fn toggle(id: &'static str, on: bool, label: &'static str) -> Stateful<Div> {
    let t = theme();
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(px(12.5))
        .child(
            div()
                .w(px(32.))
                .h(px(18.))
                .rounded_full()
                .p(px(2.))
                .flex()
                .when(on, |d| d.justify_end().bg(to_hsla(t.accent)))
                .when(!on, |d| {
                    d.bg(to_hsla(t.surface_hover))
                        .border_1()
                        .border_color(crate::theme::hairline(t))
                })
                .child(div().size(px(14.)).rounded_full().bg(white())),
        )
        .child(label)
}

fn stepper(
    id: &'static str,
    value: String,
    minus: impl Fn(&mut App) + 'static,
    plus: impl Fn(&mut App) + 'static,
) -> Div {
    let t = theme();
    let b = |id: SharedString, l: &'static str| {
        div()
            .id(id)
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.))
            .border_1()
            .border_color(to_hsla(t.border))
            .hover(|d| d.bg(to_hsla(t.surface_hover)))
            .child(l)
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(b(format!("{id}-minus").into(), "−").on_click(move |_, _, cx| minus(cx)))
        .child(
            div()
                .min_w(px(40.))
                .flex()
                .justify_center()
                .text_size(px(12.5))
                .child(value),
        )
        .child(b(format!("{id}-plus").into(), "+").on_click(move |_, _, cx| plus(cx)))
}

impl SettingsDialog {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let st = settings::get();
        let font = cx.new(|cx| TextInput::new("Menlo", cx).with_text(st.font_family.clone()));
        let sub = cx.subscribe_in(
            &font,
            window,
            |d: &mut SettingsDialog, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::Changed | InputEvent::Submit => {
                    let typed = input.read(cx).text().trim().to_string();
                    // Only installed fonts: anything else would silently fall back.
                    match d.fonts.iter().find(|f| f.eq_ignore_ascii_case(&typed)).cloned() {
                        Some(name) => {
                            d.font_error = None;
                            change(|s| s.font_family = name, cx);
                        }
                        None if typed.is_empty() => d.font_error = None,
                        None => {
                            d.font_error = Some(format!("«{typed}» no es una fuente monoespaciada instalada."));
                        }
                    }
                    cx.notify();
                }
                InputEvent::Cancel => close(window, cx),
                _ => {}
            },
        );
        let fonts = monospace_fonts(window);
        let focus = cx.focus_handle();
        window.focus(&focus);
        Self {
            font,
            fonts,
            font_error: None,
            focus,
            _sub: sub,
        }
    }
}

fn close(window: &mut Window, cx: &mut App) {
    if let Some(Some(ws)) = window.root::<Workspace>() {
        ws.update(cx, |ws, cx| ws.close_modal(window, cx));
    }
}

impl Focusable for SettingsDialog {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        let st = settings::get();

        let mut themes = div().flex().flex_wrap().gap(px(8.));
        for (i, th) in THEMES.iter().enumerate() {
            let on = th.name == t.name;
            let name = th.name;
            let swatch = (1..7).fold(div().flex().gap(px(3.)), |d, k| {
                d.child(div().size(px(8.)).rounded_full().bg(to_hsla(th.ansi[k])))
            });
            themes = themes.child(
                div()
                    .id(("theme", i))
                    .w(px(150.))
                    .p(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .rounded(px(7.))
                    .bg(to_hsla(th.background))
                    .border_2()
                    .border_color(to_hsla(if on { t.accent } else { th.border }))
                    .child(div().text_size(px(11.5)).text_color(to_hsla(th.foreground)).child(name))
                    .child(swatch)
                    .on_click(move |_, _, cx| change(|s| s.theme = name.to_string(), cx)),
            );
        }

        let preview = div()
            .px(px(10.))
            .py(px(8.))
            .rounded(px(6.))
            .bg(to_hsla(t.background))
            .text_color(to_hsla(t.foreground))
            .font_family(SharedString::from(st.font_family.clone()))
            .text_size(px(st.font_size))
            .line_height(px((st.font_size * st.line_height).round()))
            .child(format!("{} · ana@web1:~$ ls -la  0O 1lI {{}} [] → ñ á", st.font_family));
        let font_chips = self
            .fonts
            .iter()
            .enumerate()
            .fold(div().flex().flex_wrap().gap(px(6.)), |d, (i, f)| {
                let f = f.clone();
                let input = self.font.clone();
                let on = st.font_family == f;
                d.child(
                    chip(("font", i), f.clone(), on)
                        .font_family(SharedString::from(f.clone()))
                        .on_click(cx.listener(move |d, _, _, cx| {
                            input.update(cx, |i, cx| {
                                i.set_text(f.clone());
                                cx.notify();
                            });
                            d.font_error = None;
                            let name = f.clone();
                            change(|s| s.font_family = name, cx);
                        })),
                )
            });
        let font_chips = div()
            .id("font-list")
            .max_h(px(110.))
            .overflow_y_scroll()
            .child(font_chips);

        let cursor = [
            (CursorKind::Block, "Bloque █"),
            (CursorKind::Beam, "Barra ▏"),
            (CursorKind::Underline, "Subrayado _"),
        ]
        .into_iter()
        .fold(div().flex().gap(px(6.)), |d, (k, l)| {
            d.child(chip(l, l, st.cursor == k).on_click(move |_, _, cx| change(|s| s.cursor = k, cx)))
        });

        let opacity = [1.0f32, 0.95, 0.9, 0.85, 0.8, 0.7]
            .into_iter()
            .fold(div().flex().gap(px(6.)), |d, o| {
                let label = format!("{}%", (o * 100.0).round());
                d.child(
                    chip(
                        SharedString::from(format!("op-{label}")),
                        label,
                        (st.opacity - o).abs() < 0.01,
                    )
                    .on_click(move |_, _, cx| change(|s| s.opacity = o, cx)),
                )
            });

        let scrollback =
            [1_000usize, 5_000, 10_000, 50_000, 100_000]
                .into_iter()
                .fold(div().flex().gap(px(6.)), |d, n| {
                    d.child(
                        chip(
                            SharedString::from(format!("sb-{n}")),
                            format!("{n}"),
                            st.scrollback == n,
                        )
                        .on_click(move |_, _, cx| change(|s| s.scrollback = n, cx)),
                    )
                });

        let right_click = [(RightClick::Menu, "Menú"), (RightClick::Paste, "Pegar")]
            .into_iter()
            .fold(div().flex().gap(px(6.)), |d, (k, l)| {
                d.child(chip(l, l, st.right_click == k).on_click(move |_, _, cx| change(|s| s.right_click = k, cx)))
            });

        let (fs, lh) = (st.font_size, st.line_height);
        dialog_frame(640.)
            .id("settings-dialog")
            .track_focus(&self.focus)
            .on_key_down(|ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    close(window, cx);
                    cx.stop_propagation();
                }
            })
            .child(
                div()
                    .px(px(18.))
                    .pt(px(16.))
                    .pb(px(10.))
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Ajustes"),
            )
            .child(
                div()
                    .id("settings-body")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .px(px(18.))
                    .pb(px(16.))
                    .overflow_y_scroll()
                    .child(row("Tema", themes))
                    .child(row(
                        "Fuente",
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(self.font.clone())
                            .when_some(self.font_error.clone(), |d, e| {
                                d.child(div().text_size(px(11.5)).text_color(to_hsla(t.ansi[1])).child(e))
                            })
                            .child(font_chips)
                            .child(preview),
                    ))
                    .child(row(
                        "Tamaño",
                        stepper(
                            "size",
                            format!("{fs:.0}"),
                            |cx| change(|s| s.font_size = (s.font_size - 1.0).round(), cx),
                            |cx| change(|s| s.font_size = (s.font_size + 1.0).round(), cx),
                        ),
                    ))
                    .child(row(
                        "Interlineado",
                        stepper(
                            "lh",
                            format!("{lh:.2}"),
                            |cx| change(|s| s.line_height = ((s.line_height - 0.05) * 100.0).round() / 100.0, cx),
                            |cx| change(|s| s.line_height = ((s.line_height + 0.05) * 100.0).round() / 100.0, cx),
                        ),
                    ))
                    .child(row("Cursor", cursor))
                    .child(row("Opacidad", opacity))
                    .child(div().h(px(1.)).bg(to_hsla(t.border)))
                    .child(row(
                        "Ratón",
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .child(
                                toggle("copy-sel", st.copy_on_select, "Copiar al seleccionar")
                                    .on_click(|_, _, cx| change(|s| s.copy_on_select = !s.copy_on_select, cx)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(div().text_size(px(12.5)).child("Clic derecho:"))
                                    .child(right_click),
                            ),
                    ))
                    .child(row(
                        "Sesión",
                        toggle(
                            "restore",
                            st.restore_session,
                            "Reabrir pestañas y divisiones al iniciar",
                        )
                        .on_click(|_, _, cx| change(|s| s.restore_session = !s.restore_session, cx)),
                    ))
                    .child(row("Historial (líneas)", scrollback)),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .p(px(14.))
                    .border_t_1()
                    .border_color(to_hsla(t.border))
                    .child(
                        button("reset", "Restablecer", false).on_click(cx.listener(|d, _, _, cx| {
                            d.font_error = None;
                            change(|s| *s = Settings::default(), cx);
                            d.font.update(cx, |i, cx| {
                                i.set_text(Settings::default().font_family);
                                cx.notify();
                            });
                        })),
                    )
                    .child(div().flex_1())
                    .child(button("close", "Cerrar", true).on_click(|_, window, cx| close(window, cx))),
            )
    }
}
