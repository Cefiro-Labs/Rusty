//! Shared minimalist macOS-native UI primitives.

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::theme::{hairline, hairline_strong, mono_font, on_accent, surface_elevated, theme, to_hsla};
use crate::workspace::Workspace;

/// Monochrome vector icon from `src/icons.rs`.
pub fn icon(name: &'static str, size_px: f32, color: Hsla) -> Svg {
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .size(px(size_px))
        .flex_none()
        .text_color(color)
}

/// Crisp monospace keycap badge (e.g. `⌘T`, `⌘P`).
pub fn kbd(label: impl Into<SharedString>) -> Div {
    let t = theme();
    div()
        .flex_none()
        .px(px(5.))
        .py(px(1.))
        .rounded(px(4.))
        .bg(surface_elevated(t))
        .border_1()
        .border_color(hairline_strong(t))
        .font_family(mono_font())
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(to_hsla(t.muted))
        .child(label.into())
}

/// Square ghost icon button with refined hover state.
pub fn icon_btn(id: impl Into<ElementId>, icon_name: &'static str, size_px: f32, active: bool) -> Stateful<Div> {
    let t = theme();
    div()
        .id(id)
        .flex_none()
        .size(px(size_px))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .cursor_pointer()
        .when(active, |d| d.bg(to_hsla(t.surface_hover)))
        .hover(|d| d.bg(to_hsla(t.surface_hover)))
        .child(icon(
            icon_name,
            (size_px * 0.56).round(),
            if active {
                to_hsla(t.foreground)
            } else {
                to_hsla(t.muted)
            },
        ))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

pub fn btn(id: impl Into<ElementId>, label: impl Into<SharedString>, kind: ButtonKind) -> Stateful<Div> {
    let t = theme();
    div()
        .id(id)
        .flex_none()
        .px(px(12.))
        .h(px(29.))
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .rounded(px(6.))
        .text_size(px(12.5))
        .cursor_pointer()
        .when(kind == ButtonKind::Primary, |d| {
            d.bg(to_hsla(t.accent))
                .text_color(on_accent(t))
                .font_weight(FontWeight::SEMIBOLD)
                .hover(|d| d.bg(to_hsla(t.accent).opacity(0.9)))
        })
        .when(kind == ButtonKind::Secondary, |d| {
            d.bg(surface_elevated(t))
                .border_1()
                .border_color(hairline_strong(t))
                .text_color(to_hsla(t.foreground))
                .font_weight(FontWeight::MEDIUM)
                .hover(|d| d.bg(to_hsla(t.surface_hover)))
        })
        .when(kind == ButtonKind::Ghost, |d| {
            d.text_color(to_hsla(t.muted))
                .font_weight(FontWeight::MEDIUM)
                .hover(|d| d.bg(to_hsla(t.surface_hover)).text_color(to_hsla(t.foreground)))
        })
        .when(kind == ButtonKind::Danger, |d| {
            d.border_1()
                .border_color(to_hsla(t.ansi[1]).opacity(0.35))
                .text_color(to_hsla(t.ansi[1]))
                .font_weight(FontWeight::MEDIUM)
                .hover(|d| d.bg(to_hsla(t.ansi[1]).opacity(0.12)))
        })
        .child(label.into())
}

/// Crisp selectable pill/chip.
pub fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    let t = theme();
    div()
        .id(id)
        .flex_none()
        .px(px(10.))
        .h(px(26.))
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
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
            d.border_color(hairline(t))
                .bg(surface_elevated(t))
                .text_color(to_hsla(t.muted))
                .hover(|d| d.bg(to_hsla(t.surface_hover)).text_color(to_hsla(t.foreground)))
        })
        .child(label.into())
}

/// macOS-style switch control.
pub fn switch_row(id: &'static str, on: bool, title: &'static str, subtitle: Option<&'static str>) -> Stateful<Div> {
    let t = theme();
    div()
        .id(id)
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(14.))
        .cursor_pointer()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .w_full()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_hsla(t.foreground))
                        .child(title),
                )
                .when_some(subtitle, |d, sub| {
                    d.child(
                        div()
                            .w_full()
                            .text_size(px(11.5))
                            .text_color(to_hsla(t.muted))
                            .child(sub),
                    )
                }),
        )
        .child(
            div()
                .flex_none()
                .w(px(34.))
                .h(px(20.))
                .rounded_full()
                .p(px(2.))
                .flex()
                .items_center()
                .when(on, |d| d.justify_end().bg(to_hsla(t.accent)))
                .when(!on, |d| {
                    d.bg(to_hsla(t.surface_hover))
                        .border_1()
                        .border_color(hairline_strong(t))
                })
                .child(div().size(px(16.)).rounded_full().bg(white()).shadow_sm()),
        )
}

/// Grouped macOS Settings card container.
pub fn card() -> Div {
    let t = theme();
    div()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .flex_col()
        .rounded(px(8.))
        .bg(surface_elevated(t))
        .border_1()
        .border_color(hairline(t))
}

/// Horizontal hairline divider inside a card or sheet.
pub fn divider() -> Div {
    div().w_full().h(px(1.)).flex_none().bg(hairline(theme()))
}

/// Section heading above a settings card.
pub fn section_heading(title: impl Into<SharedString>) -> Div {
    div()
        .font_family(mono_font())
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(to_hsla(theme().muted))
        .pb(px(6.))
        .child(title.into())
}

/// Elevated macOS modal sheet container.
pub fn sheet_frame(width: f32) -> Div {
    let t = theme();
    div()
        .w(px(width))
        .max_w(relative(0.92))
        .max_h(relative(0.88))
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(11.))
        .bg(to_hsla(t.surface))
        .border_1()
        .border_color(hairline_strong(t))
        .shadow_lg()
        .text_color(to_hsla(t.foreground))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// Error message of a dialog: a bar pinned above the footer, outside the
/// scrolling body, so it shows wherever the body is scrolled.
pub fn error_bar(message: impl Into<SharedString>) -> Div {
    let red = to_hsla(theme().ansi[1]);
    div()
        .flex_none()
        .px(px(18.))
        .py(px(8.))
        .border_t_1()
        .border_color(red.opacity(0.3))
        .bg(red.opacity(0.08))
        .text_size(px(12.))
        .text_color(red)
        .child(message.into())
}

/// Footer of a dialog: its buttons in a row over a hairline, never scrolled away.
pub fn sheet_footer() -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(18.))
        .py(px(12.))
        .border_t_1()
        .border_color(hairline(theme()))
}

/// Close the modal open over this window's workspace.
pub fn close_active_modal(window: &mut Window, cx: &mut App) {
    if let Some(Some(ws)) = window.root::<Workspace>() {
        ws.update(cx, |ws, cx| ws.close_modal(window, cx));
    }
}

/// Small native-looking tooltip with one line of text.
pub struct TooltipView(SharedString);

impl Render for TooltipView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        div()
            .max_w(px(360.))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(6.))
            .bg(surface_elevated(t))
            .border_1()
            .border_color(hairline_strong(t))
            .shadow_md()
            .font_family(".SystemUIFont")
            .text_size(px(11.5))
            .text_color(to_hsla(t.foreground))
            .child(self.0.clone())
    }
}

/// Builder for `.tooltip(...)` showing `text`.
pub fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| TooltipView(text.clone())).into()
}
