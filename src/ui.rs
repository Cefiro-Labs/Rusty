//! Shared minimalist macOS-native UI primitives.

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::theme::{
    Theme, accent_text, hairline, hairline_strong, mono_font, on_accent, surface_elevated, theme, to_hsla,
};
use crate::workspace::Workspace;

/// Monochrome vector icon from `src/icons.rs`.
pub fn icon(name: &'static str, size_px: f32, color: Hsla) -> Svg {
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .size(px(size_px))
        .flex_none()
        .text_color(color)
}

/// Cefiro Terminal app icon, drawn as vectors at the size it is shown: a coral gradient tile with the
/// glyph of `assets/icon.svg` on top. An `img()` of the SVG would be rasterized once at its 1024 px
/// intrinsic size and shrunk by the GPU, which aliases the edges at 22-40 px.
pub fn cefiro_terminal_icon(size_px: f32) -> Div {
    div()
        .size(px(size_px))
        .flex_none()
        .rounded(px(size_px * 0.225))
        .bg(linear_gradient(
            165.,
            linear_color_stop(rgb(0xFFB075), 0.),
            linear_color_stop(rgb(0xFA5546), 1.),
        ))
        .child(
            svg()
                .path("icons/cefiro-terminal-glyph.svg")
                .size(px(size_px))
                .text_color(rgb(0x301924)),
        )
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

/// Push button in the active theme.
pub fn btn(id: impl Into<ElementId>, label: impl Into<SharedString>, kind: ButtonKind) -> Stateful<Div> {
    btn_with(theme(), id, label, kind)
}

/// Push button drawn with `t`, so buttons inside a pane can follow the
/// pane's own (per-profile) theme instead of the global one.
pub fn btn_with(
    t: &Theme,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: ButtonKind,
) -> Stateful<Div> {
    btn_base(t, id.into(), kind).child(label.into())
}

/// Push button with a leading 14 px icon tinted like its label (Primary:
/// on-accent; Secondary: foreground; Ghost: muted, foreground on hover;
/// Danger: red).
pub fn btn_icon(
    id: impl Into<ElementId>,
    icon_name: &'static str,
    label: impl Into<SharedString>,
    kind: ButtonKind,
) -> Stateful<Div> {
    let t = theme();
    let id = id.into();
    let group = SharedString::from(format!("btn-icon-{id}"));
    let tint = match kind {
        ButtonKind::Primary => on_accent(t),
        ButtonKind::Secondary => to_hsla(t.foreground),
        ButtonKind::Ghost => to_hsla(t.muted),
        ButtonKind::Danger => to_hsla(t.ansi[1]),
    };
    let fg = to_hsla(t.foreground);
    btn_base(t, id, kind)
        .group(group.clone())
        .gap(px(6.))
        .child(icon(icon_name, 14., tint).when(kind == ButtonKind::Ghost, |i| {
            i.group_hover(group, move |s| s.text_color(fg))
        }))
        .child(label.into())
}

/// Everything of a push button but its content.
fn btn_base(t: &Theme, id: ElementId, kind: ButtonKind) -> Stateful<Div> {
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
}

/// Toolbar toggle (status bar, header, panel tools): 26 high, square when it
/// has no label. Idle it is muted, with the hover background; `on` it takes
/// the accent on a faint accent background.
pub fn toggle_btn(
    id: impl Into<ElementId>,
    icon_name: &'static str,
    label: Option<SharedString>,
    on: bool,
) -> Stateful<Div> {
    let t = theme();
    let id = id.into();
    let group = SharedString::from(format!("toggle-btn-{id}"));
    let fg = to_hsla(t.foreground);
    let accent = accent_text(t);
    let square = label.is_none();
    div()
        .id(id)
        .group(group.clone())
        .flex_none()
        .h(px(26.))
        .when(square, |d| d.w(px(26.)).justify_center())
        .when(!square, |d| d.px(px(7.)))
        .flex()
        .items_center()
        .gap(px(5.))
        .rounded(px(6.))
        .whitespace_nowrap()
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .when(on, |d| d.bg(to_hsla(t.accent).opacity(0.14)).text_color(accent))
        .when(!on, |d| {
            d.text_color(to_hsla(t.muted))
                .hover(|d| d.bg(to_hsla(t.surface_hover)).text_color(fg))
        })
        .child(
            icon(icon_name, 14., if on { accent } else { to_hsla(t.muted) })
                .when(!on, |i| i.group_hover(group, move |s| s.text_color(fg))),
        )
        .when_some(label, |d, l| d.child(l))
}

/// Short vertical separator between toolbar controls.
pub fn vsep() -> Div {
    div().flex_none().w(px(1.)).h(px(14.)).mx(px(3.)).bg(hairline(theme()))
}

/// Round status dot of `size` points: filled with `color`, or a hollow muted
/// ring when `None` (off / not connected).
pub fn status_dot(color: Option<Hsla>, size: f32) -> Div {
    let d = div().flex_none().size(px(size)).rounded_full();
    match color {
        Some(c) => d.bg(c),
        None => d.border_1().border_color(to_hsla(theme().muted).opacity(0.8)),
    }
}

/// Thin determinate progress bar (4 high, full width): `frac` of it in `color`.
pub fn progress_bar(frac: f32, color: Hsla) -> Div {
    let frac = if frac.is_finite() { frac.clamp(0., 1.) } else { 0. };
    div()
        .flex_none()
        .w_full()
        .h(px(4.))
        .rounded_full()
        .overflow_hidden()
        .bg(hairline_strong(theme()))
        .child(div().h_full().w(relative(frac)).rounded_full().bg(color))
}

/// Brief confirmation pill ("Copied", "Path copied"…) floating at the bottom
/// center of its (relatively positioned) parent.
pub fn notice_pill(text: impl Into<SharedString>) -> Div {
    let t = theme();
    div()
        .absolute()
        .bottom(px(14.))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .px(px(12.))
                .h(px(28.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded_full()
                .bg(surface_elevated(t))
                .border_1()
                .border_color(hairline_strong(t))
                .shadow_md()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(to_hsla(t.foreground))
                .child(icon("check", 12., to_hsla(t.ansi[2])))
                .child(text.into()),
        )
}

/// Width of the left navigation rail of Settings and the editors.
pub const NAV_W: f32 = 192.;

/// Left navigation rail of a sheet (Settings, profile and gateway editors):
/// a scrollable column for [`nav_item`]s.
pub fn nav_rail(id: impl Into<ElementId>) -> Stateful<Div> {
    let t = theme();
    div()
        .id(id)
        .w(px(NAV_W))
        .flex_none()
        .h_full()
        .flex()
        .flex_col()
        .p(px(12.))
        .gap(px(4.))
        .overflow_y_scroll()
        .bg(to_hsla(t.background).opacity(0.35))
        .border_r_1()
        .border_color(hairline(t))
}

/// One page of a [`nav_rail`]: icon and (ellipsized) label, the selected one
/// with an accent marker; `count` shows a small badge at the end (`None`
/// shows none). The caller attaches `.on_click`.
pub fn nav_item(
    id: impl Into<ElementId>,
    icon_name: &'static str,
    label: impl Into<SharedString>,
    on: bool,
    count: Option<usize>,
) -> Stateful<Div> {
    let t = theme();
    div()
        .id(id)
        .relative()
        .w_full()
        .px(px(10.))
        .h(px(32.))
        .flex()
        .items_center()
        .gap(px(9.))
        .rounded(px(6.))
        .cursor_pointer()
        .text_size(px(12.5))
        .when(on, |d| {
            d.bg(to_hsla(t.surface_hover))
                .text_color(to_hsla(t.foreground))
                .font_weight(FontWeight::SEMIBOLD)
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(6.))
                        .bottom(px(6.))
                        .w(px(2.))
                        .rounded_full()
                        .bg(to_hsla(t.accent)),
                )
        })
        .when(!on, |d| {
            d.text_color(to_hsla(t.muted))
                .font_weight(FontWeight::MEDIUM)
                .hover(|d| {
                    d.bg(to_hsla(t.surface_hover).opacity(0.65))
                        .text_color(to_hsla(t.foreground))
                })
        })
        .child(icon(
            icon_name,
            14.5,
            if on { to_hsla(t.accent) } else { to_hsla(t.muted) },
        ))
        .child(div().flex_1().min_w_0().truncate().child(label.into()))
        .when_some(count, |d, n| {
            d.child(
                div()
                    .flex_none()
                    .min_w(px(18.))
                    .h(px(17.))
                    .px(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(hairline(t))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(on, |d| d.bg(to_hsla(t.accent).opacity(0.18)).text_color(accent_text(t)))
                    .when(!on, |d| d.bg(surface_elevated(t)).text_color(to_hsla(t.muted)))
                    .child(n.to_string()),
            )
        })
}

/// Title bar of a sheet: a 16 px accent icon, the (ellipsized) title and a
/// trailing control, usually [`sheet_close_btn`].
pub fn sheet_title_bar(icon_name: &'static str, title: impl Into<SharedString>, trailing: impl IntoElement) -> Div {
    let t = theme();
    div()
        .flex_none()
        .h(px(44.))
        .px(px(16.))
        .flex()
        .items_center()
        .gap(px(10.))
        .border_b_1()
        .border_color(hairline(t))
        .child(icon(icon_name, 16., accent_text(t)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(14.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(to_hsla(t.foreground))
                .child(title.into()),
        )
        .child(trailing)
}

/// Close button for a [`sheet_title_bar`] (26 px, "Close" tooltip). The
/// caller attaches `.on_click`.
pub fn sheet_close_btn(id: impl Into<ElementId>) -> Stateful<Div> {
    icon_btn(id, "close", 26., false).tooltip(tooltip(tr!("Close")))
}

/// Explanatory card: an icon in `icon_color`, a bold title and a muted
/// detail line (omitted when empty).
pub fn info_box(
    icon_name: &'static str,
    icon_color: Hsla,
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
) -> Div {
    let t = theme();
    let detail = detail.into();
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_start()
        .gap(px(10.))
        .p(px(12.))
        .rounded(px(8.))
        .bg(surface_elevated(t))
        .border_1()
        .border_color(hairline(t))
        .child(div().pt(px(1.)).child(icon(icon_name, 16., icon_color)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_hsla(t.foreground))
                        .child(title.into()),
                )
                .when(!detail.is_empty(), |d| {
                    d.child(div().text_size(px(12.)).text_color(to_hsla(t.muted)).child(detail))
                }),
        )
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
