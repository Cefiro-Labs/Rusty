//! A window's contents: tab bar, split panes, side panels, modals. Also the
//! list of open windows and session save/restore.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::theme::Rgb;
use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::menu::{Entry, context_menu, prompt_text};
use crate::profile_editor::{GroupDialog, ProfileEditor};
pub use crate::profiles::Launch;
use crate::profiles::{Group, LocalOpts, Profile, Store};
use crate::session::{GridSize, Session};
use crate::sftp_panel::SftpPanel;
use crate::state::{SavedPane, SavedState, SavedTab, SavedWindow};
use crate::terminal_view::{TerminalEvent, TerminalView};
use crate::theme::{color_by_name, kind_color, mono_font, theme, to_hsla};

pub const TITLEBAR_H: f32 = 36.0;
/// Room for the native macOS traffic lights when the sidebar is collapsed.
const TRAFFIC_LIGHTS_W: f32 = 90.0;
const GUTTER: f32 = 5.0;

actions!(
    rusty,
    [
        NewTab,
        NewWindow,
        CloseActive,
        SplitRight,
        SplitDown,
        ToggleSplitZoom,
        EqualizeSplits,
        NextTab,
        PrevTab,
        NextPane,
        PrevPane,
        Quit,
        ToggleSidebar,
        ToggleSftp,
        QuickConnect,
        OpenSettings,
        OpenVmSettings,
        Minimize,
        Zoom,
        About,
        Hide,
        HideOthers,
        ShowAll
    ]
);

/// Gateways menu: connect a VM gateway in a tab of its own.
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = rusty, no_json)]
pub struct ConnectGateway {
    pub id: String,
}

/// Gateways menu: bring a VM gateway down.
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = rusty, no_json)]
pub struct DisconnectGateway {
    pub id: String,
}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-t", NewTab, None),
        KeyBinding::new("cmd-n", NewWindow, None),
        KeyBinding::new("cmd-w", CloseActive, None),
        KeyBinding::new("cmd-d", SplitRight, None),
        KeyBinding::new("cmd-shift-d", SplitDown, None),
        KeyBinding::new("cmd-shift-enter", ToggleSplitZoom, None),
        KeyBinding::new("alt-cmd-=", EqualizeSplits, None),
        KeyBinding::new("cmd-shift-]", NextTab, None),
        KeyBinding::new("cmd-shift-[", PrevTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PrevTab, None),
        KeyBinding::new("cmd-]", NextPane, None),
        KeyBinding::new("cmd-[", PrevPane, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-b", ToggleSidebar, None),
        KeyBinding::new("cmd-shift-f", ToggleSftp, None),
        KeyBinding::new("cmd-p", QuickConnect, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
    ]);
    crate::terminal_view::bind_keys(cx);
}

// ---- windows -------------------------------------------------------------------

/// Every open workspace, in opening order.
#[derive(Default)]
struct Windows(Vec<WeakEntity<Workspace>>);
impl Global for Windows {}

fn workspaces(cx: &App) -> Vec<Entity<Workspace>> {
    cx.try_global::<Windows>()
        .map(|w| w.0.iter().filter_map(|w| w.upgrade()).collect())
        .unwrap_or_default()
}

/// What a new window starts with.
pub enum Initial {
    Default,
    Saved(SavedWindow),
    Tabs(Vec<Tab>, HashMap<EntityId, Rgb>),
}

/// Saved window frame, if it still lands on a connected display.
fn saved_bounds(initial: &Initial, cx: &App) -> Option<WindowBounds> {
    let Initial::Saved(w) = initial else { return None };
    let [x, y, width, height] = w.bounds?;
    if !(width >= 480.0 && height >= 300.0 && x.is_finite() && y.is_finite()) {
        return None;
    }
    let b = Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
    // Enough of the title bar must be visible to grab it.
    let grab = Bounds::new(b.origin, size(b.size.width.min(px(200.)), px(30.)));
    cx.displays()
        .iter()
        .any(|d| d.bounds().intersects(&grab))
        .then_some(if w.maximized {
            WindowBounds::Maximized(b)
        } else {
            WindowBounds::Windowed(b)
        })
}

pub fn open_window(initial: Initial, cx: &mut App) {
    let bounds = saved_bounds(&initial, cx)
        .unwrap_or_else(|| WindowBounds::Windowed(Bounds::centered(None, size(px(1220.), px(760.)), cx)));
    let options = WindowOptions {
        window_bounds: Some(bounds),
        titlebar: Some(TitlebarOptions {
            title: Some("Rusty".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        window_min_size: Some(size(px(480.), px(300.))),
        window_background: if crate::settings::get().opacity < 1.0 {
            WindowBackgroundAppearance::Blurred
        } else {
            WindowBackgroundAppearance::Opaque
        },
        ..Default::default()
    };
    let initial = RefCell::new(Some(initial));
    let opened = cx.open_window(options, |window, cx| {
        let ws = cx.new(|cx| Workspace::new(initial.take().unwrap_or(Initial::Default), window, cx));
        let weak = ws.downgrade();
        cx.default_global::<Windows>().0.push(weak.clone());
        // Closing the last window keeps its tabs for next time; closing one of
        // several drops them.
        window.on_window_should_close(cx, move |window, cx| {
            let id = weak.entity_id();
            let reasons = weak
                .upgrade()
                .map(|ws| ws.read(cx).busy_in_window(cx))
                .unwrap_or_default();
            if reasons.is_empty() || !crate::settings::get().confirm_close {
                forget_window(id, cx);
                return true;
            }
            let answer = window.prompt(
                PromptLevel::Warning,
                tr!("Close the window?"),
                Some(&close_detail(&reasons)),
                &[tr!("Close"), tr!("Cancel")],
                cx,
            );
            let handle = window.window_handle();
            cx.spawn(async move |cx| {
                if answer.await == Ok(0) {
                    let _ = handle.update(cx, |_, window, cx| {
                        forget_window(id, cx);
                        window.remove_window();
                    });
                }
            })
            .detach();
            false
        });
        ws
    });
    if let Ok(w) = opened {
        let _ = w.update(cx, |_, window, _| window.activate_window());
    }
}

/// Runs `f` on the active window's `Workspace`, opening a new window first if
/// none is open (standard macOS menu bar behavior).
pub fn with_active_or_new_window(
    cx: &mut App,
    f: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
) {
    if let Some(handle) = cx.active_window().or_else(|| cx.windows().into_iter().next())
        && let Some(ws_handle) = handle.downcast::<Workspace>()
    {
        let _ = ws_handle.update(cx, |ws, window, cx| {
            window.activate_window();
            f(ws, window, cx);
        });
        return;
    }
    let bounds = WindowBounds::Windowed(Bounds::centered(None, size(px(1220.), px(760.)), cx));
    let options = WindowOptions {
        window_bounds: Some(bounds),
        titlebar: Some(TitlebarOptions {
            title: Some("Rusty".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        window_min_size: Some(size(px(480.), px(300.))),
        window_background: if crate::settings::get().opacity < 1.0 {
            WindowBackgroundAppearance::Blurred
        } else {
            WindowBackgroundAppearance::Opaque
        },
        ..Default::default()
    };
    let f = RefCell::new(Some(f));
    if let Ok(w) = cx.open_window(options, |window, cx| {
        let ws = cx.new(|cx| {
            let mut ws = Workspace::new(Initial::Default, window, cx);
            if let Some(cb) = f.take() {
                cb(&mut ws, window, cx);
            }
            ws
        });
        let weak = ws.downgrade();
        cx.default_global::<Windows>().0.push(weak);
        ws
    }) {
        let _ = w.update(cx, |_, window, _| window.activate_window());
    }
}

/// Restore the last session (or open one empty window).
pub fn open_initial_windows(cx: &mut App) {
    let saved = crate::settings::get()
        .restore_session
        .then(crate::state::load)
        .flatten()
        .filter(|s| s.windows.iter().any(|w| !w.tabs.is_empty()));
    match saved {
        Some(state) => {
            for w in state.windows.into_iter().filter(|w| !w.tabs.is_empty()) {
                open_window(Initial::Saved(w), cx);
            }
        }
        None => open_window(Initial::Default, cx),
    }
}

/// Persist all windows (deferred, so it never runs inside an entity update).
/// Bookkeeping for a window that is going away: the session is saved with it
/// when it is the last one, and without it otherwise.
fn forget_window(id: EntityId, cx: &mut App) {
    let last = workspaces(cx).len() <= 1;
    if last {
        save_session_with_snapshots(cx);
    }
    if let Some(w) = cx.try_global::<Windows>() {
        let rest: Vec<_> = w.0.iter().filter(|x| x.entity_id() != id).cloned().collect();
        cx.set_global(Windows(rest));
    }
    if !last {
        save_session(cx);
    }
}

/// Body of the close confirmation: what would be interrupted.
fn close_detail(reasons: &[String]) -> String {
    let mut lines: Vec<String> = reasons.iter().take(4).map(|r| format!("• {r}")).collect();
    if reasons.len() > 4 {
        lines.push(tr!("• and {} more", reasons.len() - 4));
    }
    tr!("This will interrupt:\n{}", lines.join("\n"))
}

/// Everything open in every window that quitting would interrupt.
fn busy_everywhere(cx: &App) -> Vec<String> {
    workspaces(cx)
        .iter()
        .flat_map(|ws| ws.read(cx).busy_in_window(cx))
        .collect()
}

/// Quit, asking first if connections or programs are still running.
pub fn quit_confirmed(window: &mut Window, cx: &mut App) {
    let reasons = busy_everywhere(cx);
    if reasons.is_empty() || !crate::settings::get().confirm_close {
        save_session_with_snapshots(cx);
        cx.quit();
        return;
    }
    let answer = window.prompt(
        PromptLevel::Warning,
        tr!("Quit Rusty?"),
        Some(&close_detail(&reasons)),
        &[tr!("Quit"), tr!("Cancel")],
        cx,
    );
    cx.spawn(async move |cx| {
        if answer.await == Ok(0) {
            let _ = cx.update(|cx| {
                save_session_with_snapshots(cx);
                cx.quit();
            });
        }
    })
    .detach();
}

pub fn save_session_later(cx: &mut App) {
    cx.defer(save_session);
}

pub fn save_session(cx: &mut App) {
    save_session_inner(cx, false);
}

pub fn save_session_with_snapshots(cx: &mut App) {
    save_session_inner(cx, true);
}

fn save_session_inner(cx: &mut App, include_snapshots: bool) {
    let mut kept_snapshots = std::collections::HashSet::new();
    let windows: Vec<SavedWindow> = workspaces(cx)
        .iter()
        .map(|ws| ws.read(cx).saved(include_snapshots, &mut kept_snapshots, cx))
        .collect();
    // With no window left (last one closed, then Quit) there is nothing new to
    // record; writing would wipe the session saved when that window closed.
    if windows.is_empty() {
        return;
    }
    crate::state::save(&SavedState { windows });
    if include_snapshots {
        crate::state::prune_snapshots(&kept_snapshots);
    }
}

// ---- panes ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
pub enum Axis {
    Row,
    Column,
}

pub enum Pane {
    Leaf(Entity<TerminalView>),
    Split {
        id: u64,
        axis: Axis,
        /// Share of the first child, 0.1..0.9.
        ratio: f32,
        a: Box<Pane>,
        b: Box<Pane>,
    },
}

fn next_split_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(1);
    N.fetch_add(1, Ordering::Relaxed)
}

type SplitBounds = Rc<RefCell<HashMap<u64, Bounds<Pixels>>>>;

impl Pane {
    fn leaves(&self, out: &mut Vec<Entity<TerminalView>>) {
        match self {
            Pane::Leaf(t) => out.push(t.clone()),
            Pane::Split { a, b, .. } => {
                a.leaves(out);
                b.leaves(out);
            }
        }
    }

    /// Replace leaf `target` with a split of itself and `new`.
    fn split(&mut self, target: EntityId, axis: Axis, new: Entity<TerminalView>) -> bool {
        match self {
            Pane::Leaf(t) if t.entity_id() == target => {
                let old = std::mem::replace(self, Pane::Leaf(new.clone()));
                *self = Pane::Split {
                    id: next_split_id(),
                    axis,
                    ratio: 0.5,
                    a: Box::new(old),
                    b: Box::new(Pane::Leaf(new)),
                };
                true
            }
            Pane::Leaf(_) => false,
            Pane::Split { a, b, .. } => a.split(target, axis, new.clone()) || b.split(target, axis, new),
        }
    }

    /// Remove leaf `target`; returns None if this whole subtree is gone.
    fn remove(self, target: EntityId) -> Option<Pane> {
        match self {
            Pane::Leaf(t) if t.entity_id() == target => None,
            Pane::Leaf(t) => Some(Pane::Leaf(t)),
            Pane::Split { id, axis, ratio, a, b } => match (a.remove(target), b.remove(target)) {
                (Some(a), Some(b)) => Some(Pane::Split {
                    id,
                    axis,
                    ratio,
                    a: Box::new(a),
                    b: Box::new(b),
                }),
                (Some(x), None) | (None, Some(x)) => Some(x),
                (None, None) => None,
            },
        }
    }

    fn set_ratio(&mut self, target: u64, value: f32) -> bool {
        if !value.is_finite() {
            return false;
        }
        match self {
            Pane::Leaf(_) => false,
            Pane::Split { id, ratio, a, b, .. } => {
                if *id == target {
                    *ratio = value.clamp(0.1, 0.9);
                    true
                } else {
                    a.set_ratio(target, value) || b.set_ratio(target, value)
                }
            }
        }
    }

    fn axis_of(&self, target: u64) -> Option<Axis> {
        match self {
            Pane::Leaf(_) => None,
            Pane::Split { id, axis, a, b, .. } => {
                if *id == target {
                    Some(*axis)
                } else {
                    a.axis_of(target).or_else(|| b.axis_of(target))
                }
            }
        }
    }

    fn count_along(&self, target_axis: Axis) -> usize {
        match self {
            Pane::Leaf(_) => 1,
            Pane::Split { axis, a, b, .. } => {
                if *axis == target_axis {
                    a.count_along(target_axis) + b.count_along(target_axis)
                } else {
                    1
                }
            }
        }
    }

    /// Recursively balance split ratios so sibling panes along each axis share space equally.
    fn equalize(&mut self) {
        if let Pane::Split { axis, ratio, a, b, .. } = self {
            let na = a.count_along(*axis) as f32;
            let nb = b.count_along(*axis) as f32;
            *ratio = (na / (na + nb)).clamp(0.1, 0.9);
            a.equalize();
            b.equalize();
        }
    }

    fn render(
        &self,
        active: Option<EntityId>,
        multi: bool,
        bounds: &SplitBounds,
        cx: &mut Context<Workspace>,
    ) -> AnyElement {
        let t = theme();
        match self {
            Pane::Leaf(term) => {
                let is_active = multi && active == Some(term.entity_id());
                let dim = multi && !is_active && crate::settings::get().dim_inactive_panes;
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .size_full()
                    .when(multi, |d| {
                        d.border_t_1().border_color(if is_active {
                            to_hsla(t.accent).opacity(0.75)
                        } else {
                            transparent_black()
                        })
                    })
                    .child(term.clone())
                    // A veil over panes without focus (no listeners: clicks
                    // go through to the terminal below).
                    .when(dim, |d| {
                        d.child(div().absolute().inset_0().bg(to_hsla(t.background).opacity(0.32)))
                    })
                    .into_any_element()
            }
            Pane::Split { id, axis, ratio, a, b } => {
                let (id, row) = (*id, *axis == Axis::Row);
                let line = div().bg(crate::theme::hairline(t));
                let line = if row {
                    line.w(px(1.)).h_full()
                } else {
                    line.h(px(1.)).w_full()
                };
                let gutter = div()
                    .id(SharedString::from(format!("gutter-{id}")))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(transparent_black())
                    .hover(|d| d.bg(to_hsla(t.accent).opacity(0.28)))
                    .cursor(if row {
                        CursorStyle::ResizeLeftRight
                    } else {
                        CursorStyle::ResizeUpDown
                    })
                    .child(line)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ws, ev: &MouseDownEvent, _, cx| {
                            if ev.click_count >= 2 {
                                ws.equalize_splits(cx);
                            } else {
                                ws.dragging_split = Some(id);
                            }
                            cx.stop_propagation();
                        }),
                    );
                let gutter = if row {
                    gutter.w(px(GUTTER)).h_full()
                } else {
                    gutter.h(px(GUTTER)).w_full()
                };
                let first = div()
                    .flex()
                    .flex_none()
                    .min_w_0()
                    .min_h_0()
                    .child(a.render(active, multi, bounds, cx));
                let first = if row {
                    first.w(relative(*ratio)).h_full()
                } else {
                    first.h(relative(*ratio)).w_full()
                };
                let second = div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(b.render(active, multi, bounds, cx));
                let store = bounds.clone();
                let container = div().relative().flex().flex_1().min_w_0().min_h_0().size_full();
                let container = if row {
                    container.flex_row()
                } else {
                    container.flex_col()
                };
                container
                    .child(
                        canvas(
                            move |b, _, _| {
                                store.borrow_mut().insert(id, b);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(first)
                    .child(gutter)
                    .child(second)
                    .into_any_element()
            }
        }
    }
}

pub struct Tab {
    pub root: Pane,
    /// Pane to refocus when coming back to this tab.
    pub last_focused: Option<Entity<TerminalView>>,
    /// Temporarily maximized split pane (⇧⌘↵).
    pub zoomed: Option<EntityId>,
    /// Name and color chosen by the user.
    pub title: Option<String>,
    pub color: Option<Rgb>,
}

impl Tab {
    pub fn leaves(&self) -> Vec<Entity<TerminalView>> {
        let mut v = Vec::new();
        self.root.leaves(&mut v);
        v
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PanelEdge {
    Sidebar,
    Sftp,
}

/// Invisible strip on a side panel's inner edge that resizes it.
fn panel_handle(edge: PanelEdge, cx: &mut Context<Workspace>) -> Div {
    let t = theme();
    div().relative().w(px(0.)).h_full().flex_none().child(
        div()
            .id(match edge {
                PanelEdge::Sidebar => "sidebar-resize",
                PanelEdge::Sftp => "sftp-resize",
            })
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(-5.))
            .w(px(6.))
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(|d| d.bg(to_hsla(t.accent).opacity(0.28)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |ws, _, _, cx| {
                    ws.dragging_panel = Some(edge);
                    cx.stop_propagation();
                }),
            ),
    )
}

/// Payload while dragging a tab.
#[derive(Clone)]
struct DraggedTab {
    index: usize,
    title: SharedString,
}

impl Render for DraggedTab {
    fn render(&mut self, _w: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        div()
            .px(px(12.))
            .h(px(26.))
            .flex()
            .items_center()
            .rounded(px(6.))
            .bg(to_hsla(t.surface_hover))
            .text_color(to_hsla(t.foreground))
            .text_size(px(12.))
            .font_family(".SystemUIFont")
            .shadow_md()
            .child(self.title.clone())
    }
}

// ---- workspace ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum TabMenu {
    Tab(usize),
    NewTab,
}

pub struct Workspace {
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub sidebar: Option<Entity<crate::sidebar::Sidebar>>,
    pub show_sidebar: bool,
    /// SFTP panel visible; one panel per SSH terminal, following focus.
    sftp_open: bool,
    sftp_panels: HashMap<EntityId, Entity<SftpPanel>>,
    /// Dot color per terminal (from its profile).
    colors: HashMap<EntityId, Rgb>,
    subs: HashMap<EntityId, Subscription>,
    modal: Option<AnyView>,
    tab_menu: Option<(TabMenu, Point<Pixels>)>,
    dragging_split: Option<u64>,
    /// Side panel whose edge is being dragged.
    dragging_panel: Option<PanelEdge>,
    split_bounds: SplitBounds,
    applied_opacity: f32,
    shells: Vec<String>,
    window_handle: Option<AnyWindowHandle>,
    focus: FocusHandle,
    /// Horizontal scroll of the tab strip, so every tab stays reachable.
    tab_scroll: ScrollHandle,
    /// Last known window frame, saved with the session.
    bounds: WindowBounds,
    _bounds_sub: Option<Subscription>,
    _appearance_sub: Option<Subscription>,
    /// Redraws the tab badges when a VPN tunnel changes state.
    _tunnels: Option<Task<()>>,
}

impl Workspace {
    pub fn new(initial: Initial, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut ws = Self {
            tabs: Vec::new(),
            active: 0,
            sidebar: None,
            show_sidebar: true,
            sftp_open: false,
            sftp_panels: HashMap::new(),
            colors: HashMap::new(),
            subs: HashMap::new(),
            modal: None,
            tab_menu: None,
            dragging_split: None,
            dragging_panel: None,
            split_bounds: Rc::default(),
            applied_opacity: crate::settings::get().opacity,
            shells: crate::profiles::available_shells(),
            window_handle: Some(window.window_handle()),
            focus: cx.focus_handle(),
            tab_scroll: ScrollHandle::new(),
            bounds: window.window_bounds(),
            _bounds_sub: None,
            _appearance_sub: None,
            _tunnels: None,
        };
        ws._tunnels = Some(cx.spawn(async move |this, cx| {
            let mut seen = crate::vmd::generation();
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                let now = crate::vmd::generation();
                if now != seen {
                    seen = now;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }
        }));
        ws._bounds_sub = Some(cx.observe_window_bounds(window, |ws, window, _| {
            ws.bounds = window.window_bounds();
        }));
        let dark_now = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        if crate::settings::set_system_dark(dark_now) {
            cx.refresh_windows();
        }
        ws._appearance_sub = Some(cx.observe_window_appearance(window, |_, window, cx| {
            let dark = matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            );
            if crate::settings::set_system_dark(dark) {
                cx.refresh_windows();
            }
        }));
        let this = cx.entity();
        ws.sidebar = Some(cx.new(|cx| crate::sidebar::Sidebar::new(this.downgrade(), window, cx)));
        match initial {
            Initial::Default => ws.open_tab(Launch::local(), window, cx),
            Initial::Saved(saved) => {
                ws.show_sidebar = saved.show_sidebar;
                for tab in saved.tabs {
                    let root = ws.restore_pane(tab.root, window, cx);
                    let first = {
                        let mut v = Vec::new();
                        root.leaves(&mut v);
                        v.first().cloned()
                    };
                    ws.tabs.push(Tab {
                        root,
                        last_focused: first,
                        zoomed: None,
                        title: tab.title,
                        color: tab.color.map(|[r, g, b]| Rgb { r, g, b }),
                    });
                }
                if ws.tabs.is_empty() {
                    ws.open_tab(Launch::local(), window, cx);
                }
                ws.active = saved.active.min(ws.tabs.len() - 1);
                ws.focus_active(window, cx);
            }
            Initial::Tabs(tabs, colors) => {
                for tab in &tabs {
                    for term in tab.leaves() {
                        ws.watch_terminal(&term, window, cx);
                    }
                }
                ws.colors = colors;
                ws.tabs = tabs;
                ws.active = 0;
                ws.focus_active(window, cx);
            }
        }
        ws
    }

    fn restore_pane(&mut self, p: SavedPane, window: &mut Window, cx: &mut Context<Self>) -> Pane {
        match p {
            SavedPane::Leaf {
                title,
                color: [r, g, b],
                mut launch,
                script,
                terminal,
                snapshot,
            } => {
                // Refresh persisted gateway snapshots against the current Store so edits or
                // deletions take effect on session restore (fail-closed if deleted).
                if let Some(old_gw) = launch.gateway().cloned() {
                    let current = Store::load()
                        .ok()
                        .and_then(|s| s.gateways.into_iter().find(|g| g.id == old_gw.id))
                        .unwrap_or_else(|| crate::gateway::Gateway::missing(&old_gw.id));
                    launch.set_gateway(Some(current));
                }
                let snap_bytes = snapshot.as_deref().and_then(crate::state::read_snapshot);
                // A local tab without its own shell starts the current default
                // shell: a saved title that is just the old shell's name would lie.
                let title = match &launch {
                    Launch::Local(o)
                        if o.shell.as_deref().is_none_or(|s| s.trim().is_empty())
                            && !title.contains('/')
                            && crate::profiles::is_login_shell_bin(&title) =>
                    {
                        None
                    }
                    _ => Some(title),
                };
                Pane::Leaf(self.make_terminal_with_snapshot(
                    launch,
                    title,
                    Some(Rgb { r, g, b }),
                    crate::session::TabSetup { script, terminal },
                    snap_bytes.as_deref(),
                    window,
                    cx,
                ))
            }
            SavedPane::Split { row, ratio, a, b } => Pane::Split {
                id: next_split_id(),
                axis: if row { Axis::Row } else { Axis::Column },
                ratio: ratio.clamp(0.1, 0.9),
                a: Box::new(self.restore_pane(*a, window, cx)),
                b: Box::new(self.restore_pane(*b, window, cx)),
            },
        }
    }

    /// This window as saved state.
    fn saved(
        &self,
        include_snapshots: bool,
        kept_snapshots: &mut std::collections::HashSet<String>,
        cx: &App,
    ) -> SavedWindow {
        fn pane(
            p: &Pane,
            colors: &HashMap<EntityId, Rgb>,
            include_snapshots: bool,
            kept_snapshots: &mut std::collections::HashSet<String>,
            cx: &App,
        ) -> Option<SavedPane> {
            match p {
                Pane::Leaf(term) => {
                    let v = term.read(cx);
                    if v.session().transient {
                        return None;
                    }
                    let mut launch = v.session().launch.clone().unwrap_or_else(Launch::local);
                    // Local shells come back in the directory they were in.
                    if let Launch::Local(opts) = &mut launch
                        && let Some(cwd) = v.local_cwd()
                    {
                        opts.cwd = Some(cwd);
                    }
                    let is_remote_or_browser = v.session().remote.as_ref().is_some_and(|r| r.is_active())
                        || matches!(
                            launch,
                            Launch::Vnc(_)
                                | Launch::Rdp(_)
                                | Launch::Proxmox(crate::proxmox::ProxmoxTarget {
                                    mode: crate::proxmox::ProxmoxMode::Server,
                                    ..
                                })
                                | Launch::Proxmox(crate::proxmox::ProxmoxTarget {
                                    console: crate::proxmox::ConsoleKind::Novnc,
                                    ..
                                })
                        );
                    let snapshot = if include_snapshots && !is_remote_or_browser {
                        v.session().encode_snapshot().and_then(|bytes| {
                            let id = crate::profiles::new_id("snap");
                            let saved_id = crate::state::write_snapshot(&id, &bytes)?;
                            kept_snapshots.insert(saved_id.clone());
                            Some(saved_id)
                        })
                    } else {
                        None
                    };
                    let c = colors.get(&term.entity_id()).copied().unwrap_or(theme().muted);
                    Some(SavedPane::Leaf {
                        title: v.title.to_string(),
                        color: [c.r, c.g, c.b],
                        launch,
                        script: v.session().script.clone(),
                        terminal: v.session().terminal.clone(),
                        snapshot,
                    })
                }
                Pane::Split { axis, ratio, a, b, .. } => match (
                    pane(a, colors, include_snapshots, kept_snapshots, cx),
                    pane(b, colors, include_snapshots, kept_snapshots, cx),
                ) {
                    (Some(a), Some(b)) => Some(SavedPane::Split {
                        row: *axis == Axis::Row,
                        ratio: *ratio,
                        a: Box::new(a),
                        b: Box::new(b),
                    }),
                    (Some(only), None) | (None, Some(only)) => Some(only),
                    (None, None) => None,
                },
            }
        }
        let (b, maximized) = match self.bounds {
            WindowBounds::Windowed(b) => (b, false),
            WindowBounds::Maximized(b) | WindowBounds::Fullscreen(b) => (b, true),
        };
        let mut tabs = Vec::new();
        let mut active = 0;
        for (i, t) in self.tabs.iter().enumerate() {
            if let Some(root) = pane(&t.root, &self.colors, include_snapshots, kept_snapshots, cx) {
                if i == self.active {
                    active = tabs.len();
                }
                tabs.push(SavedTab {
                    title: t.title.clone(),
                    color: t.color.map(|c| [c.r, c.g, c.b]),
                    root,
                });
            }
        }
        SavedWindow {
            bounds: Some([
                f32::from(b.origin.x),
                f32::from(b.origin.y),
                f32::from(b.size.width),
                f32::from(b.size.height),
            ]),
            maximized,
            show_sidebar: self.show_sidebar,
            active,
            tabs,
        }
    }

    fn make_terminal(
        &mut self,
        launch: Launch,
        title: Option<String>,
        color: Option<Rgb>,
        setup: crate::session::TabSetup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView> {
        self.make_terminal_with_snapshot(launch, title, color, setup, None, window, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn make_terminal_with_snapshot(
        &mut self,
        launch: Launch,
        title: Option<String>,
        color: Option<Rgb>,
        setup: crate::session::TabSetup,
        snapshot: Option<&[u8]>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView> {
        let size = GridSize { cols: 80, rows: 24 };
        let title = title.unwrap_or_else(|| launch.default_title());
        let color = color.unwrap_or_else(|| kind_color(launch.tag()));
        let session = match &launch {
            Launch::Local(opts) => Session::local_shell_with_snapshot(size, opts, snapshot).unwrap_or_else(|e| {
                // Bad shell path etc.: fall back to the login shell, telling why.
                match Session::local_shell_with_snapshot(size, &Default::default(), snapshot) {
                    Ok(s) => {
                        let msg = tr!("Couldn't start the connection's shell: {e}", e = e);
                        s.write_to_screen(format!("\x1b[31m{msg}\x1b[0m\r\n"));
                        s
                    }
                    // Not even the default shell starts (no PTYs left, say):
                    // show why in the tab instead of bringing the app down.
                    Err(e2) => Session::failed(
                        size,
                        format!(
                            "\x1b[31m{}\r\n{}\x1b[0m\r\n\x1b[2m{}\x1b[0m\r\n",
                            tr!("Couldn't start the connection's shell: {e}", e = e),
                            tr!("Nor the default shell: {e2}", e2 = e2),
                            tr!("Press a key to close."),
                        ),
                    ),
                }
            }),
            // The snapshot goes in before the connection starts printing, so
            // "Connecting…" and the first output land below the old history.
            Launch::Ssh(target) => crate::ssh::connect_session_with_snapshot(target.clone(), snapshot),
            Launch::Telnet {
                host,
                port,
                options,
                gateway,
            } => crate::telnet::connect_session_with_snapshot(
                host.clone(),
                *port,
                options.clone(),
                gateway.clone(),
                snapshot,
            ),
            Launch::Serial { device, baud, options } => {
                crate::serial::connect_session_with_snapshot(device.clone(), *baud, options.clone(), snapshot)
            }
            Launch::Vnc(t) => crate::vnc_client::connect_session(t.clone()),
            Launch::Rdp(t) => crate::rdp_client::connect_session(t.clone()),
            Launch::Proxmox(t) => crate::proxmox::connect_session_with_snapshot(t.clone(), snapshot),
        };
        self.add_terminal(session, title, color, setup, window, cx)
    }

    /// The pane of an already started session.
    fn add_terminal(
        &mut self,
        mut session: Session,
        title: String,
        color: Rgb,
        setup: crate::session::TabSetup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView> {
        // The log first: it picks up what was printed before the script takes it.
        session.set_terminal(setup.terminal, &title);
        session.set_login_script(setup.script);
        let term = cx.new(|cx| TerminalView::new(session, title, window, cx));
        self.colors.insert(term.entity_id(), color);
        self.watch_terminal(&term, window, cx);
        term
    }

    fn watch_terminal(&mut self, term: &Entity<TerminalView>, window: &mut Window, cx: &mut Context<Self>) {
        let sub = cx.subscribe_in(term, window, |ws, term, ev, window, cx| match ev {
            TerminalEvent::TitleChanged | TerminalEvent::ProgressChanged => cx.notify(),
            TerminalEvent::Exited => ws.close_pane(term.entity_id(), window, cx),
            TerminalEvent::OpenLaunch {
                launch,
                title,
                in_split,
            } => {
                if *in_split {
                    ws.open_in_split(
                        launch.as_ref().clone(),
                        title.clone(),
                        None,
                        Default::default(),
                        window,
                        cx,
                    );
                } else {
                    ws.open_tab_with(
                        launch.as_ref().clone(),
                        title.clone(),
                        None,
                        Default::default(),
                        window,
                        cx,
                    );
                }
            }
            TerminalEvent::ProfilesChanged => ws.profiles_changed(cx),
        });
        self.subs.insert(term.entity_id(), sub);
    }

    /// A new local shell in the focused shell's directory.
    fn local_here(&self, window: &Window, cx: &App) -> Launch {
        let mut opts = LocalOpts::default();
        if let Some(term) = self.focused_terminal(window, cx) {
            let v = term.read(cx);
            if let Some(Launch::Local(o)) = &v.session().launch {
                opts = o.clone();
            }
            opts.cwd = v.local_cwd().or(opts.cwd);
        }
        Launch::Local(opts)
    }

    pub fn open_tab(&mut self, launch: Launch, window: &mut Window, cx: &mut Context<Self>) {
        self.open_tab_with(launch, None, None, Default::default(), window, cx);
    }

    /// A local profile set to start where the focused shell is.
    fn inherit_cwd(&self, launch: &mut Launch, window: &Window, cx: &App) {
        if let Launch::Local(o) = launch
            && o.inherit_cwd
            && let Some(dir) = self.focused_terminal(window, cx).and_then(|t| t.read(cx).local_cwd())
        {
            o.cwd = Some(dir);
        }
    }

    pub fn open_profile(&mut self, p: &Profile, window: &mut Window, cx: &mut Context<Self>) {
        let mut launch = crate::profiles::launch_of(p);
        self.inherit_cwd(&mut launch, window, cx);
        let color = p.color.as_deref().map(color_by_name);
        self.open_tab_with(launch, Some(p.name.clone()), color, p.setup(), window, cx);
    }

    pub fn open_in_split(
        &mut self,
        launch: Launch,
        title: Option<String>,
        color: Option<Rgb>,
        setup: crate::session::TabSetup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(current) = self.focused_terminal(window, cx) else {
            self.open_tab_with(launch, title, color, setup, window, cx);
            return;
        };
        let new = self.make_terminal(launch, title, color, setup, window, cx);
        let tab = &mut self.tabs[self.active];
        // A pane left outside every tab could be neither seen nor closed.
        if !tab.root.split(current.entity_id(), Axis::Row, new.clone()) {
            self.push_tab(new, window, cx);
            return;
        }
        tab.zoomed = None;
        tab.last_focused = Some(new.clone());
        window.focus(&new.read(cx).focus_handle(cx).clone());
        self.changed(cx);
    }

    pub fn open_profile_in_split(&mut self, p: &Profile, window: &mut Window, cx: &mut Context<Self>) {
        let mut launch = crate::profiles::launch_of(p);
        self.inherit_cwd(&mut launch, window, cx);
        let color = p.color.as_deref().map(color_by_name);
        self.open_in_split(launch, Some(p.name.clone()), color, p.setup(), window, cx);
    }

    fn open_tab_with(
        &mut self,
        launch: Launch,
        title: Option<String>,
        color: Option<Rgb>,
        setup: crate::session::TabSetup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let term = self.make_terminal(launch, title, color, setup, window, cx);
        self.push_tab(term, window, cx);
    }

    fn push_tab(&mut self, term: Entity<TerminalView>, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&term.read(cx).focus_handle(cx).clone());
        self.tabs.push(Tab {
            root: Pane::Leaf(term.clone()),
            last_focused: Some(term),
            zoomed: None,
            title: None,
            color: None,
        });
        self.active = self.tabs.len() - 1;
        self.changed(cx);
    }

    /// Layout changed: repaint and remember it.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.tab_scroll.scroll_to_item(self.active);
        cx.notify();
        save_session_later(cx);
    }

    // ---- profiles, groups and modals ----

    /// Refreshes gateway snapshots held by open panes so edits/deletions apply
    /// to splits, tab badges, and session saves.
    fn sync_pane_gateways(&mut self, gateways: &[crate::gateway::Gateway], cx: &mut Context<Self>) {
        let mut leaves = Vec::new();
        for tab in &self.tabs {
            leaves.clear();
            tab.root.leaves(&mut leaves);
            for term in &leaves {
                term.update(cx, |tv, _| {
                    if let Some(launch) = tv.session_mut().launch.as_mut()
                        && let Some(old_gw) = launch.gateway().cloned()
                    {
                        let next = gateways
                            .iter()
                            .find(|g| g.id == old_gw.id)
                            .cloned()
                            .unwrap_or_else(|| crate::gateway::Gateway::missing(&old_gw.id));
                        launch.set_gateway(Some(next));
                    }
                });
            }
        }
    }

    /// Reload the sidebar in every window and refresh live gateway snapshots.
    pub fn profiles_changed(&mut self, cx: &mut Context<Self>) {
        // A failed read (e.g. another window saving right now) must not turn
        // every open tab's gateway into a missing one: keep the snapshots.
        let latest_gws = Store::load().ok().map(|s| s.gateways);
        if let Some(gws) = &latest_gws {
            self.sync_pane_gateways(gws, cx);
        }
        let me = cx.entity_id();
        // Deferred: this is often reached from inside a sidebar handler, where
        // the sidebar entity is already leased and a nested update would panic.
        if let Some(sb) = self.sidebar.clone() {
            cx.defer(move |cx| {
                sb.update(cx, |sb, cx| {
                    sb.reload();
                    cx.notify();
                });
            });
        }
        for ws in workspaces(cx).into_iter().filter(|w| w.entity_id() != me) {
            let gws = latest_gws.clone();
            cx.defer(move |cx| {
                ws.update(cx, |ws, cx| {
                    if let Some(gws) = &gws {
                        ws.sync_pane_gateways(gws, cx);
                    }
                    if let Some(sb) = &ws.sidebar {
                        sb.update(cx, |sb, cx| {
                            sb.reload();
                            cx.notify();
                        });
                    }
                    cx.notify();
                })
            });
        }
        cx.notify();
    }

    pub fn open_modal(&mut self, view: AnyView, cx: &mut Context<Self>) {
        self.modal = Some(view);
        cx.notify();
    }

    pub fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal.take().is_some() {
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    pub fn edit_profile(&mut self, p: Profile, existing: bool, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let ed = cx.new(|cx| ProfileEditor::new(this, p, existing, window, cx));
        self.open_modal(ed.into(), cx);
    }

    pub fn group_dialog(
        &mut self,
        group: Option<Group>,
        default_parent: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity().downgrade();
        let d = cx.new(|cx| GroupDialog::new(this, group, default_parent, window, cx));
        self.open_modal(d.into(), cx);
    }

    pub fn gateway_dialog(
        &mut self,
        gateway: Option<crate::gateway::Gateway>,
        folder: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity().downgrade();
        let d = cx.new(|cx| crate::gateway_dialog::GatewayDialog::new(this, gateway, folder, window, cx));
        self.open_modal(d.into(), cx);
    }

    /// Gateways menu / sidebar: a tab that connects the VPN `id` (and asks for its OTP).
    pub fn connect_gateway(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gw) = Store::load()
            .ok()
            .and_then(|s| s.gateways.into_iter().find(|g| g.id == id))
            .filter(|g| g.kind.in_vm())
        else {
            return;
        };
        let color = gw.color.as_deref().map(color_by_name).unwrap_or(theme().muted);
        let title = format!("VPN {}", gw.name);
        let session = crate::vmd::console_session(gw);
        let term = self.add_terminal(session, title, color, Default::default(), window, cx);
        self.push_tab(term, window, cx);
    }

    pub fn delete_gateway(&mut self, g: crate::gateway::Gateway, window: &mut Window, cx: &mut Context<Self>) {
        // What hangs from it moves up a level, and stops going out through it.
        let inside = Store::load()
            .map(|s| {
                s.profiles
                    .iter()
                    .filter(|p| p.group.as_deref() == Some(g.id.as_str()))
                    .count()
                    + s.groups
                        .iter()
                        .filter(|f| f.parent.as_deref() == Some(g.id.as_str()))
                        .count()
                    + s.gateways
                        .iter()
                        .filter(|x| x.group.as_deref() == Some(g.id.as_str()))
                        .count()
            })
            .unwrap_or(0);
        let usage = if inside > 0 {
            if inside == 1 {
                tr!("What it holds (1 item) moves up a level and stops going through it. ").to_string()
            } else {
                tr!(
                    "What it holds ({inside} items) moves up a level and stops going through it. ",
                    inside = inside
                )
            }
        } else {
            String::new()
        };
        let detail = if g.kind.in_vm() {
            tr!(
                "{usage}Its VPN disconnects and its configuration is removed from the Keychain.",
                usage = usage
            )
        } else {
            tr!("{usage}Open tabs stay connected.", usage = usage)
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            &tr!("Delete the gateway “{}”?", g.name),
            Some(&detail),
            &[tr!("Delete gateway"), tr!("Cancel")],
            cx,
        );
        cx.spawn(async move |ws, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let g_bg = g.clone();
            let saved = cx
                .background_executor()
                .spawn(async move {
                    let res = Store::load().and_then(|mut s| {
                        s.remove_gateway(&g_bg.id);
                        s.save()
                    });
                    if res.is_ok() {
                        // Only delete Keychain secrets, VPN tunnel and known_hosts once saved.
                        let _ = std::fs::remove_file(g_bg.known_hosts_path());
                        if g_bg.kind.in_vm() {
                            crate::vmd::forget(&g_bg);
                        }
                    }
                    res.is_ok()
                })
                .await;
            if saved {
                let _ = ws.update(cx, |ws, cx| ws.profiles_changed(cx));
            }
        })
        .detach();
    }

    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_tab(crate::settings_dialog::Tab::Appearance, window, cx);
    }

    pub fn open_settings_tab(&mut self, tab: crate::settings_dialog::Tab, window: &mut Window, cx: &mut Context<Self>) {
        let d = cx.new(|cx| crate::settings_dialog::SettingsDialog::new_on(tab, window, cx));
        self.open_modal(d.into(), cx);
    }

    pub fn new_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let p = Profile::new_ssh(None, "");
        self.edit_profile(p, false, window, cx);
    }

    pub fn new_local_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let p = Profile::new_local(None);
        self.edit_profile(p, false, window, cx);
    }

    pub fn duplicate_profile(&mut self, mut p: Profile, cx: &mut Context<Self>) {
        p.id = crate::profiles::new_id("p");
        p.name = tr!("{} (copy)", p.name);
        let res = Store::load().and_then(|mut s| {
            s.upsert(p);
            s.save()
        });
        match res {
            Ok(()) => self.profiles_changed(cx),
            Err(e) => {
                // Deferred for the same reason as in `profiles_changed`.
                if let Some(sb) = self.sidebar.clone() {
                    cx.defer(move |cx| {
                        sb.update(cx, |sb, cx| {
                            sb.show_error(tr!("Couldn't duplicate the connection: {e}", e = e), cx)
                        });
                    });
                }
            }
        }
    }

    pub fn delete_profile(&mut self, p: Profile, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            PromptLevel::Warning,
            &tr!("Delete the connection “{}”?", p.name),
            Some(tr!("This can't be undone.")),
            &[tr!("Delete connection"), tr!("Cancel")],
            cx,
        );
        cx.spawn(async move |ws, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let res = Store::load().and_then(|mut s| {
                s.profiles.retain(|x| x.id != p.id);
                s.save()
            });
            if res.is_ok() {
                crate::keychain::forget(&p.id);
                let _ = ws.update(cx, |ws, cx| ws.profiles_changed(cx));
            }
        })
        .detach();
    }

    pub fn delete_group(&mut self, g: Group, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            PromptLevel::Warning,
            &tr!("Delete the folder “{}”?", g.name),
            Some(tr!(
                "Its connections and subfolders aren't deleted: they move to the parent folder."
            )),
            &[tr!("Delete folder"), tr!("Cancel")],
            cx,
        );
        cx.spawn(async move |ws, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let _ = Store::load().and_then(|mut s| {
                s.remove_group(&g.id);
                s.save()
            });
            let _ = ws.update(cx, |ws, cx| ws.profiles_changed(cx));
        })
        .detach();
    }

    // ---- tabs and panes ----

    /// The terminal that currently has keyboard focus (in the active tab).
    pub fn focused_terminal(&self, window: &Window, cx: &App) -> Option<Entity<TerminalView>> {
        let tab = self.tabs.get(self.active)?;
        let leaves = tab.leaves();
        leaves
            .iter()
            .find(|t| t.read(cx).focus_handle(cx).is_focused(window))
            .cloned()
            .or_else(|| tab.last_focused.clone().filter(|l| leaves.contains(l)))
            .or_else(|| leaves.first().cloned())
    }

    fn split(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        let Some(current) = self.focused_terminal(window, cx) else {
            return;
        };
        // A split of an SSH pane opens another connection to the same host;
        // a local one starts in the same directory.
        let mut launch = current.read(cx).session().launch.clone().unwrap_or_else(Launch::local);
        if let Launch::Local(opts) = &mut launch {
            opts.cwd = current.read(cx).local_cwd().or(opts.cwd.take());
        }
        let title = current.read(cx).title.to_string();
        let color = self.colors.get(&current.entity_id()).copied();
        let setup = current.read(cx).session().setup();
        let new = self.make_terminal(launch, Some(title), color, setup, window, cx);
        let tab = &mut self.tabs[self.active];
        if !tab.root.split(current.entity_id(), axis, new.clone()) {
            self.push_tab(new, window, cx);
            return;
        }
        tab.zoomed = None;
        tab.last_focused = Some(new.clone());
        window.focus(&new.read(cx).focus_handle(cx).clone());
        self.changed(cx);
    }

    fn forget_terminal(&mut self, id: EntityId) {
        self.sftp_panels.remove(&id);
        self.colors.remove(&id);
        self.subs.remove(&id);
    }

    /// Why closing this pane would lose something (a live connection, or a
    /// program running in a local shell), for the close confirmation.
    fn busy_reason(term: &Entity<TerminalView>, cx: &App) -> Option<String> {
        use crate::session::{LINK_CONNECTING, LINK_UP};
        let v = term.read(cx);
        if v.exited {
            return None;
        }
        let s = v.session();
        let name = v.title.to_string();
        let reason = match &s.launch {
            Some(Launch::Local(_)) | None => s
                .busy_program()
                .map(|p| tr!("“{p}” is still running in “{name}”", p = p, name = name)),
            Some(Launch::Proxmox(crate::proxmox::ProxmoxTarget {
                mode: crate::proxmox::ProxmoxMode::Server,
                ..
            })) => None,
            Some(Launch::Vnc(_) | Launch::Rdp(_)) => matches!(
                s.link.load(std::sync::atomic::Ordering::Relaxed),
                LINK_UP | LINK_CONNECTING
            )
            .then(|| tr!("remote desktop “{name}”", name = name)),
            Some(Launch::Proxmox(_)) => matches!(
                s.link.load(std::sync::atomic::Ordering::Relaxed),
                LINK_UP | LINK_CONNECTING
            )
            .then(|| {
                if s.remote.as_ref().is_some_and(|r| r.is_active()) {
                    tr!("remote desktop “{name}”", name = name)
                } else {
                    tr!("connection “{name}”", name = name)
                }
            }),
            Some(_) => matches!(
                s.link.load(std::sync::atomic::Ordering::Relaxed),
                LINK_UP | LINK_CONNECTING
            )
            .then(|| tr!("connection “{name}”", name = name)),
        };
        reason.or_else(|| v.is_read_only().then(|| tr!("read-only pane “{name}”", name = name)))
    }

    fn busy_reasons<'a>(terms: impl IntoIterator<Item = &'a Entity<TerminalView>>, cx: &App) -> Vec<String> {
        terms.into_iter().filter_map(|t| Self::busy_reason(t, cx)).collect()
    }

    /// Everything in this window that closing it would interrupt.
    pub fn busy_in_window(&self, cx: &App) -> Vec<String> {
        let leaves: Vec<_> = self.tabs.iter().flat_map(|t| t.leaves()).collect();
        Self::busy_reasons(&leaves, cx)
    }

    /// Run `action` now, or after the user confirms when `reasons` is not
    /// empty (and confirmation is on in Ajustes).
    fn confirm_then(
        &mut self,
        what: &str,
        reasons: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) {
        if reasons.is_empty() || !crate::settings::get().confirm_close {
            action(self, window, cx);
            return;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            &tr!("{what}?", what = what),
            Some(&close_detail(&reasons)),
            &[tr!("Close"), tr!("Cancel")],
            cx,
        );
        cx.spawn_in(window, async move |ws, cx| {
            if answer.await == Ok(0) {
                let _ = ws.update_in(cx, |ws, window, cx| action(ws, window, cx));
            }
        })
        .detach();
    }

    /// ⌘W / «Cerrar panel»: asks first if something is still running there.
    pub fn request_close_pane(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let term = self.tabs.iter().flat_map(|t| t.leaves()).find(|l| l.entity_id() == id);
        let reasons = term.map(|t| Self::busy_reasons([&t], cx)).unwrap_or_default();
        self.confirm_then(tr!("Close the pane"), reasons, window, cx, move |ws, window, cx| {
            ws.close_pane(id, window, cx)
        });
    }

    fn request_close_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(i) else { return };
        let reasons = Self::busy_reasons(&tab.leaves(), cx);
        // By identity: the index can change while the prompt is open.
        let key = tab.leaves().first().map(|l| l.entity_id());
        self.confirm_then(tr!("Close the tab"), reasons, window, cx, move |ws, window, cx| {
            if let Some(i) = ws.tab_index_of(key) {
                ws.close_tab(i, window, cx);
            }
        });
    }

    fn request_close_other_tabs(&mut self, keep: usize, right_only: bool, window: &mut Window, cx: &mut Context<Self>) {
        let leaves: Vec<_> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != keep && (!right_only || *i > keep))
            .flat_map(|(_, t)| t.leaves())
            .collect();
        let reasons = Self::busy_reasons(&leaves, cx);
        let key = self
            .tabs
            .get(keep)
            .and_then(|t| t.leaves().first().map(|l| l.entity_id()));
        let what = if right_only {
            tr!("Close the tabs to the right")
        } else {
            tr!("Close the other tabs")
        };
        self.confirm_then(what, reasons, window, cx, move |ws, window, cx| {
            if let Some(keep) = ws.tab_index_of(key) {
                ws.close_other_tabs(keep, right_only, window, cx);
            }
        });
    }

    /// Index of the tab holding pane `id`.
    fn tab_index_of(&self, id: Option<EntityId>) -> Option<usize> {
        let id = id?;
        self.tabs
            .iter()
            .position(|t| t.leaves().iter().any(|l| l.entity_id() == id))
    }

    pub fn close_pane(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ti) = self
            .tabs
            .iter()
            .position(|t| t.leaves().iter().any(|l| l.entity_id() == id))
        else {
            return;
        };
        self.forget_terminal(id);
        let tab = self.tabs.remove(ti);
        let last = tab.last_focused.clone();
        match tab.root.remove(id) {
            Some(root) => {
                let mut new = Tab {
                    root,
                    last_focused: last.filter(|l| l.entity_id() != id),
                    zoomed: tab.zoomed.filter(|&z| z != id),
                    title: tab.title,
                    color: tab.color,
                };
                if new.leaves().len() <= 1 {
                    new.zoomed = None;
                }
                if new.last_focused.is_none() {
                    new.last_focused = new.leaves().first().cloned();
                }
                self.tabs.insert(ti, new);
            }
            None => {
                if self.active > ti || (self.active == ti && self.active > 0 && self.active >= self.tabs.len()) {
                    self.active -= 1;
                }
            }
        }
        self.after_tab_removed(window, cx);
    }

    fn after_tab_removed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            // Keep the window open on the Welcome view instead of closing the app.
            self.active = 0;
            self.sftp_open = false;
            self.tab_menu = None;
            window.focus(&self.focus);
            self.changed(cx);
            return;
        }
        self.active = self.active.min(self.tabs.len() - 1);
        self.focus_active(window, cx);
        self.changed(cx);
    }

    /// Remove a whole tab without closing its terminals.
    fn take_tab(&mut self, i: usize) -> Option<(Tab, HashMap<EntityId, Rgb>)> {
        if i >= self.tabs.len() {
            return None;
        }
        let tab = self.tabs.remove(i);
        let mut colors = HashMap::new();
        for term in tab.leaves() {
            let id = term.entity_id();
            if let Some(c) = self.colors.get(&id) {
                colors.insert(id, *c);
            }
            self.forget_terminal(id);
        }
        if self.active > i || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        Some((tab, colors))
    }

    fn close_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.take_tab(i).is_some() {
            self.after_tab_removed(window, cx);
        }
    }

    fn close_other_tabs(&mut self, keep: usize, right_only: bool, window: &mut Window, cx: &mut Context<Self>) {
        for i in (0..self.tabs.len()).rev() {
            if i != keep && (!right_only || i > keep) {
                self.take_tab(i);
            }
        }
        self.active = if right_only { keep } else { 0 }.min(self.tabs.len().saturating_sub(1));
        self.after_tab_removed(window, cx);
    }

    fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from == to || from >= self.tabs.len() {
            return;
        }
        let active_tab = self.active;
        let tab = self.tabs.remove(from);
        let to = to.min(self.tabs.len());
        self.tabs.insert(to, tab);
        // Keep the same tab active.
        self.active = if active_tab == from {
            to
        } else if from < active_tab && to >= active_tab {
            active_tab - 1
        } else if from > active_tab && to <= active_tab {
            active_tab + 1
        } else {
            active_tab
        };
        self.changed(cx);
    }

    fn move_tab_to_new_window(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((tab, colors)) = self.take_tab(i) else { return };
        let initial = Initial::Tabs(vec![tab], colors);
        cx.defer(move |cx| open_window(initial, cx));
        self.after_tab_removed(window, cx);
    }

    fn move_tab_to(&mut self, i: usize, target: Entity<Workspace>, window: &mut Window, cx: &mut Context<Self>) {
        if target.read(cx).window_handle.is_none() {
            return;
        }
        let Some((tab, colors)) = self.take_tab(i) else { return };
        cx.defer(move |cx| {
            let Some(handle) = target.read(cx).window_handle else {
                return;
            };
            let _ = handle.update(cx, |_, window, cx| {
                target.update(cx, |ws, cx| {
                    for term in tab.leaves() {
                        ws.watch_terminal(&term, window, cx);
                    }
                    ws.colors.extend(colors);
                    ws.tabs.push(tab);
                    ws.active = ws.tabs.len() - 1;
                    ws.focus_active(window, cx);
                    ws.changed(cx);
                });
                window.activate_window();
            });
        });
        self.after_tab_removed(window, cx);
    }

    fn duplicate_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(i) else { return };
        let Some(term) = tab.last_focused.clone().or_else(|| tab.leaves().first().cloned()) else {
            return;
        };
        let v = term.read(cx);
        let mut launch = v.session().launch.clone().unwrap_or_else(Launch::local);
        if let Launch::Local(opts) = &mut launch {
            opts.cwd = v.local_cwd().or(opts.cwd.take());
        }
        let title = v.title.to_string();
        let setup = v.session().setup();
        let color = self.colors.get(&term.entity_id()).copied();
        self.open_tab_with(launch, Some(title), color, setup, window, cx);
    }

    fn rename_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.tab_title(i, window, cx).to_string();
        let ws = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            prompt_text(
                window,
                cx,
                tr!("Rename tab"),
                current,
                tr!("Rename"),
                move |name, _, cx| {
                    let name = name.trim().to_string();
                    let _ = ws.update(cx, |ws, cx| {
                        if let Some(t) = ws.tabs.get_mut(i) {
                            // Empty name = back to the automatic title.
                            t.title = (!name.is_empty()).then_some(name);
                        }
                        ws.changed(cx);
                    });
                    Ok(())
                },
            );
        });
    }

    fn tab_title(&self, i: usize, window: &Window, cx: &App) -> SharedString {
        let Some(tab) = self.tabs.get(i) else {
            return SharedString::default();
        };
        if let Some(t) = &tab.title {
            return t.clone().into();
        }
        let shown = if i == self.active {
            self.focused_terminal(window, cx)
        } else {
            tab.last_focused.clone()
        }
        .or_else(|| tab.leaves().first().cloned());
        shown.map(|t| t.read(cx).title.clone()).unwrap_or_default()
    }

    fn switch_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i >= self.tabs.len() {
            return;
        }
        if let Some(cur) = self.focused_terminal(window, cx)
            && let Some(tab) = self.tabs.get_mut(self.active)
        {
            tab.last_focused = Some(cur);
        }
        self.active = i;
        self.focus_active(window, cx);
        self.changed(cx);
    }

    pub fn focus_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get(self.active)
            && let Some(t) = tab.last_focused.clone().or_else(|| tab.leaves().first().cloned())
        {
            window.focus(&t.read(cx).focus_handle(cx).clone());
        } else {
            window.focus(&self.focus);
        }
    }

    fn cycle_pane(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        let leaves = tab.leaves();
        let cur = self.focused_terminal(window, cx);
        let idx = cur.and_then(|c| leaves.iter().position(|l| l == &c)).unwrap_or(0) as isize;
        let next = (idx + delta).rem_euclid(leaves.len() as isize) as usize;
        let t = leaves[next].clone();
        self.tabs[self.active].zoomed = None;
        self.tabs[self.active].last_focused = Some(t.clone());
        window.focus(&t.read(cx).focus_handle(cx).clone());
        cx.notify();
    }

    fn toggle_split_zoom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(current) = self.focused_terminal(window, cx) else {
            return;
        };
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        if tab.leaves().len() <= 1 {
            tab.zoomed = None;
            return;
        }
        if tab.zoomed.is_some() {
            tab.zoomed = None;
        } else {
            tab.zoomed = Some(current.entity_id());
        }
        window.focus(&current.read(cx).focus_handle(cx).clone());
        cx.notify();
    }

    fn equalize_splits(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        tab.root.equalize();
        self.changed(cx);
    }

    fn drag_split(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(id) = self.dragging_split else { return };
        let Some(b) = self.split_bounds.borrow().get(&id).copied() else {
            return;
        };
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        let Some(axis) = tab.root.axis_of(id) else { return };
        let (num, denom) = if axis == Axis::Row {
            (f32::from(pos.x - b.origin.x), f32::from(b.size.width))
        } else {
            (f32::from(pos.y - b.origin.y), f32::from(b.size.height))
        };
        if denom <= 0.0 {
            return;
        }
        let ratio = num / denom;
        if !ratio.is_finite() {
            return;
        }
        if tab.root.set_ratio(id, ratio) {
            cx.notify();
        }
    }

    fn active_is_ssh(&self, window: &Window, cx: &App) -> bool {
        self.focused_terminal(window, cx)
            .is_some_and(|term| matches!(term.read(cx).session().launch, Some(Launch::Ssh(_))))
    }

    pub fn toggle_sftp(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.active_is_ssh(window, cx) {
            self.sftp_open = false;
            cx.notify();
            return;
        }
        self.sftp_open = !self.sftp_open;
        if !self.sftp_open {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    /// The SFTP panel for the focused terminal (created on first use).
    fn sftp_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<SftpPanel>> {
        let term = self.focused_terminal(window, cx)?;
        if let Some(p) = self.sftp_panels.get(&term.entity_id()) {
            return Some(p.clone());
        }
        let source = {
            let v = term.read(cx);
            let s = v.session();
            match &s.launch {
                Some(Launch::Ssh(target)) => Some(crate::sftp_panel::Source {
                    label: target.label(),
                    slot: s.ssh_handle.clone(),
                    terminal: term.downgrade(),
                    options: target.options.sftp.clone(),
                }),
                _ => None,
            }
        };
        let panel = cx.new(|cx| SftpPanel::new(source, window, cx));
        self.sftp_panels.insert(term.entity_id(), panel.clone());
        Some(panel)
    }

    // ---- rendering ----

    fn render_tab_menu(&self, i: usize, pos: Point<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.entity().downgrade();
        let w = weak.clone();
        let on_close = Rc::new(move |_: &mut Window, cx: &mut App| {
            let _ = w.update(cx, |ws, cx| {
                ws.tab_menu = None;
                cx.notify();
            });
        });
        type WsAction = Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;
        let act = |f: WsAction| {
            let w = weak.clone();
            move |window: &mut Window, cx: &mut App| {
                let f = f.clone();
                let _ = w.update(cx, |ws, cx| f(ws, window, cx));
            }
        };
        let w2 = weak.clone();
        let mut entries = vec![
            Entry::item(tr!("Rename…"), act(Rc::new(move |ws, w, cx| ws.rename_tab(i, w, cx)))),
            Entry::Colors(Rc::new(move |c, _, cx| {
                let _ = w2.update(cx, |ws, cx| {
                    if let Some(t) = ws.tabs.get_mut(i) {
                        t.color = c.map(color_by_name);
                    }
                    ws.changed(cx);
                });
            })),
            Entry::Separator,
            Entry::item(
                tr!("Duplicate"),
                act(Rc::new(move |ws, w, cx| ws.duplicate_tab(i, w, cx))),
            ),
            Entry::item(
                tr!("Move to a new window"),
                act(Rc::new(move |ws, w, cx| ws.move_tab_to_new_window(i, w, cx))),
            )
            .enabled(self.tabs.len() > 1),
        ];
        let me = cx.entity_id();
        for (n, other) in workspaces(cx).into_iter().enumerate() {
            if other.entity_id() == me {
                continue;
            }
            let label = tr!("Move to window {}", n + 1);
            entries.push(Entry::item(
                label,
                act(Rc::new(move |ws, w, cx| ws.move_tab_to(i, other.clone(), w, cx))),
            ));
        }
        entries.extend([
            Entry::Separator,
            Entry::item(
                tr!("Close tab"),
                act(Rc::new(move |ws, w, cx| ws.request_close_tab(i, w, cx))),
            )
            .danger(),
            Entry::item(
                tr!("Close others"),
                act(Rc::new(move |ws, w, cx| ws.request_close_other_tabs(i, false, w, cx))),
            )
            .enabled(self.tabs.len() > 1),
            Entry::item(
                tr!("Close tabs to the right"),
                act(Rc::new(move |ws, w, cx| ws.request_close_other_tabs(i, true, w, cx))),
            )
            .enabled(i + 1 < self.tabs.len()),
        ]);
        context_menu(pos, entries, on_close).into_any_element()
    }

    fn render_new_tab_menu(&self, pos: Point<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.entity().downgrade();
        let w = weak.clone();
        let on_close = Rc::new(move |_: &mut Window, cx: &mut App| {
            let _ = w.update(cx, |ws, cx| {
                ws.tab_menu = None;
                cx.notify();
            });
        });

        let mut entries = Vec::new();
        // The sidebar already holds the profiles: no need to read the disk.
        let locals: Vec<Profile> = self
            .sidebar
            .as_ref()
            .map(|sb| sb.read(cx).local_profiles())
            .unwrap_or_default();

        if !locals.is_empty() {
            let def_shell = crate::settings::effective_default_shell();
            let covers_default = locals.iter().any(|p| p.is_plain_default_shell(&def_shell));
            if !covers_default {
                let w = weak.clone();
                let label = tr!("Local terminal ({})", crate::profiles::shell_short_name(&def_shell));
                entries.push(Entry::item(label, move |window, cx| {
                    let _ = w.update(cx, |ws, cx| {
                        let cwd = ws.focused_terminal(window, cx).and_then(|t| t.read(cx).local_cwd());
                        ws.open_tab(
                            Launch::Local(LocalOpts {
                                cwd,
                                ..Default::default()
                            }),
                            window,
                            cx,
                        );
                    });
                }));
            }
            for p in locals {
                let w = weak.clone();
                let label = p.name.clone();
                entries.push(Entry::item(label, move |window, cx| {
                    let p = p.clone();
                    let _ = w.update(cx, |ws, cx| ws.open_profile(&p, window, cx));
                }));
            }
        } else {
            let shells = crate::profiles::available_shells();
            for path in shells.iter().take(6) {
                let w = weak.clone();
                let label = crate::profiles::shell_chip_label(path, &shells);
                let shell = path.clone();
                entries.push(Entry::item(label, move |window, cx| {
                    let shell = shell.clone();
                    let _ = w.update(cx, |ws, cx| {
                        let cwd = ws.focused_terminal(window, cx).and_then(|t| t.read(cx).local_cwd());
                        ws.open_tab(
                            Launch::Local(LocalOpts {
                                shell: Some(shell),
                                cwd,
                                ..Default::default()
                            }),
                            window,
                            cx,
                        );
                    });
                }));
            }
        }

        let (w_new, w_def) = (weak.clone(), weak);
        entries.extend([
            Entry::Separator,
            Entry::item(tr!("New local terminal…"), move |window, cx| {
                let _ = w_new.update(cx, |ws, cx| ws.new_local_profile(window, cx));
            }),
            Entry::item(tr!("Change default shell…"), move |window, cx| {
                let _ = w_def.update(cx, |ws, cx| {
                    ws.open_settings_tab(crate::settings_dialog::Tab::Behavior, window, cx)
                });
            }),
        ]);
        context_menu(pos, entries, on_close).into_any_element()
    }

    fn render_tab_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();

        // Tabs shrink down to `min_w`, then the strip scrolls sideways (the
        // active tab is scrolled into view on every switch).
        let mut strip = div()
            .id("tab-strip")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_end()
            .overflow_x_scroll()
            .track_scroll(&self.tab_scroll);

        for (i, tab) in self.tabs.iter().enumerate() {
            let active = i == self.active;
            let next_active = i + 1 == self.active;
            let is_last = i + 1 == self.tabs.len();
            let leaves = tab.leaves();
            let title = self.tab_title(i, window, cx);
            let shown = if active {
                self.focused_terminal(window, cx)
            } else {
                tab.last_focused.clone()
            }
            .or_else(|| leaves.first().cloned());
            let kind = shown
                .as_ref()
                .and_then(|tv| tv.read(cx).session().launch.as_ref().map(Launch::tag))
                .unwrap_or(crate::profiles::KindTag::Local);
            let accent_bar = tab.color.unwrap_or(t.accent);
            let icon_tint = tab
                .color
                .or_else(|| {
                    (kind != crate::profiles::KindTag::Local)
                        .then(|| shown.as_ref().and_then(|tv| self.colors.get(&tv.entity_id()).copied()))
                        .flatten()
                })
                .unwrap_or(if active { t.foreground } else { t.muted });
            let pane_count = leaves.len();
            let drag_title = title.clone();
            // The gateway the shown pane leaves through, as a small badge:
            // `(label, tooltip, dot_color, is_alert)`.
            let gateway = shown.as_ref().and_then(|tv| {
                tv.read(cx)
                    .session()
                    .launch
                    .as_ref()
                    .and_then(Launch::gateway)
                    .map(|g| {
                        if matches!(g.kind, crate::gateway::GatewayKind::Missing) {
                            return (
                                tr!("no gateway").to_string(),
                                tr!("The gateway “{}” no longer exists", g.id),
                                t.ansi[1],
                                true,
                            );
                        }
                        let color = g.color.as_deref().map(color_by_name).unwrap_or(t.accent);
                        // A VPN gateway whose tunnel fell shows in red.
                        match g.kind.in_vm().then(|| crate::vmd::state(&g.id)) {
                            Some(crate::vmd::TunnelState::Down(reason)) => (
                                g.name.clone(),
                                tr!("Gateway “{}” — VPN down ({reason})", g.name, reason = reason),
                                t.ansi[1],
                                true,
                            ),
                            Some(crate::vmd::TunnelState::Connecting) => (
                                g.name.clone(),
                                tr!("Gateway “{}” — connecting VPN…", g.name),
                                t.ansi[3],
                                false,
                            ),
                            _ => (
                                g.name.clone(),
                                tr!("Goes through the gateway “{}”", g.name),
                                color,
                                false,
                            ),
                        }
                    })
            });
            let link_dot = shown.as_ref().and_then(|tv| {
                match tv.read(cx).session().link.load(std::sync::atomic::Ordering::Relaxed) {
                    crate::session::LINK_CONNECTING => Some(t.ansi[3]),
                    crate::session::LINK_DOWN => Some(t.ansi[1]),
                    _ => None,
                }
            });
            let tab_progress = shown
                .as_ref()
                .and_then(|tv| tv.read(cx).progress())
                .or_else(|| leaves.iter().find_map(|tv| tv.read(cx).progress()));

            let tab_el = div()
                .id(("tab", i))
                .group("tab")
                .relative()
                .flex()
                .items_center()
                .gap(px(7.))
                .h(px(31.))
                .pl(px(11.))
                .pr(px(7.))
                .flex_shrink()
                .min_w(px(76.))
                .max_w(px(224.))
                .rounded_t(px(7.))
                .cursor_pointer()
                .text_size(px(12.))
                .text_color(to_hsla(if active { t.foreground } else { t.muted }))
                .when(active, |d| {
                    d.font_weight(FontWeight::MEDIUM)
                        .bg(to_hsla(t.background))
                        .border_t_1()
                        .border_l_1()
                        .border_r_1()
                        .border_color(crate::theme::hairline(t))
                        // Top signature bar (Ghostty × Tabby flush integration).
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .left(px(8.))
                                .right(px(8.))
                                .h(px(2.))
                                .rounded_b(px(2.))
                                .bg(to_hsla(accent_bar)),
                        )
                })
                .when(!active, |d| {
                    d.mb(px(1.))
                        .h(px(30.))
                        .hover(|d| {
                            d.bg(to_hsla(t.surface_hover).opacity(0.65))
                                .text_color(to_hsla(t.foreground))
                        })
                        .when_some(tab.color, |d, c| {
                            d.child(
                                div()
                                    .absolute()
                                    .top(px(1.))
                                    .left(px(10.))
                                    .right(px(10.))
                                    .h(px(1.5))
                                    .rounded_full()
                                    .bg(to_hsla(c).opacity(0.55)),
                            )
                        })
                })
                .child(
                    div()
                        .relative()
                        .flex_none()
                        .child(crate::ui::icon(
                            kind.icon(),
                            12.5,
                            if active {
                                to_hsla(icon_tint)
                            } else {
                                to_hsla(icon_tint).opacity(0.75)
                            },
                        ))
                        // Connection state of a remote tab: amber while
                        // connecting, red once it has dropped.
                        .when_some(link_dot, |d, c| {
                            d.child(
                                div()
                                    .absolute()
                                    .right(px(-3.))
                                    .bottom(px(-2.))
                                    .size(px(7.))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(to_hsla(if active { t.background } else { t.surface }))
                                    .bg(to_hsla(c)),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(title),
                )
                .when_some(gateway, |d, (name, tip, color, alert)| {
                    d.child(
                        div()
                            .id(("tab-gw", i))
                            .flex_none()
                            .max_w(px(72.))
                            .px(px(5.))
                            .h(px(16.))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(to_hsla(color).opacity(if alert { 0.65 } else { 0.45 }))
                            .bg(to_hsla(color).opacity(if alert { 0.16 } else { 0.10 }))
                            .text_size(px(10.5))
                            .text_color(to_hsla(if alert { t.ansi[1] } else { t.foreground }))
                            .tooltip(crate::ui::tooltip(tip))
                            .child(div().flex_none().size(px(5.)).rounded_full().bg(to_hsla(color)))
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(name),
                            ),
                    )
                })
                .when(pane_count > 1, |d| {
                    let zoomed = tab.zoomed.is_some();
                    d.child(
                        div()
                            .id(("tab-panes", i))
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(3.))
                            .when(zoomed, |d| {
                                d.px(px(5.))
                                    .h(px(17.))
                                    .rounded(px(4.))
                                    .bg(to_hsla(t.accent).opacity(0.18))
                                    .border_1()
                                    .border_color(to_hsla(t.accent).opacity(0.55))
                                    .text_color(to_hsla(t.accent))
                                    .tooltip(crate::ui::tooltip(tr!("Zoomed pane (⇧⌘↵ to restore)")))
                                    .child(crate::ui::icon("maximize", 10., to_hsla(t.accent)))
                                    .on_click(cx.listener(move |ws, _, window, cx| {
                                        cx.stop_propagation();
                                        if ws.active == i {
                                            ws.toggle_split_zoom(window, cx);
                                        } else {
                                            ws.switch_tab(i, window, cx);
                                        }
                                    }))
                            })
                            .when(!zoomed, |d| d.text_color(to_hsla(t.muted)))
                            .font_family(mono_font())
                            .text_size(px(11.))
                            .child(format!("{pane_count}×")),
                    )
                })
                .when_some(tab_progress, |d, p| {
                    let color = match p.state {
                        crate::vt::ProgressState::Error => to_hsla(t.ansi[1]),
                        crate::vt::ProgressState::Pause => to_hsla(t.ansi[3]),
                        crate::vt::ProgressState::Set | crate::vt::ProgressState::Indeterminate => to_hsla(t.accent),
                        crate::vt::ProgressState::Remove => return d,
                    };
                    let is_indet = p.state == crate::vt::ProgressState::Indeterminate;
                    let frac = if is_indet {
                        0.35
                    } else {
                        f32::from(p.progress.unwrap_or(100).min(100)) / 100.0
                    };
                    d.child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left(px(6.))
                            .right(px(6.))
                            .h(px(2.))
                            .rounded_full()
                            .bg(color.opacity(0.20))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(frac))
                                    .when(is_indet, |d| d.mx_auto())
                                    .rounded_full()
                                    .bg(if is_indet { color.opacity(0.85) } else { color }),
                            ),
                    )
                })
                .child(
                    div()
                        .id(("tab-close", i))
                        .flex_none()
                        .size(px(17.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .invisible()
                        .group_hover("tab", |s| s.visible())
                        .when(active, |d| d.visible())
                        .hover(|d| d.bg(to_hsla(t.surface_hover)))
                        .child(crate::ui::icon("close", 10.5, to_hsla(t.muted)))
                        .on_click(cx.listener(move |ws, _, window, cx| {
                            cx.stop_propagation();
                            ws.request_close_tab(i, window, cx);
                        })),
                )
                .on_click(cx.listener(move |ws, ev: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    if ev.click_count() >= 2 {
                        ws.rename_tab(i, window, cx);
                    } else {
                        ws.switch_tab(i, window, cx);
                    }
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |ws, ev: &MouseDownEvent, _, cx| {
                        ws.tab_menu = Some((TabMenu::Tab(i), ev.position));
                        cx.notify();
                    }),
                )
                .on_drag(
                    DraggedTab {
                        index: i,
                        title: drag_title,
                    },
                    |d, _, _, cx| cx.new(|_| d.clone()),
                )
                .drag_over::<DraggedTab>(move |s, _, _, _| s.bg(to_hsla(t.accent).opacity(0.18)))
                .on_drop(cx.listener(move |ws, d: &DraggedTab, _, cx| ws.move_tab(d.index, i, cx)));

            // Quiet native macOS hairline between two adjacent inactive tabs,
            // drawn inside the tab so child index == tab index (for scrolling).
            let tab_el = tab_el.when(!active && !next_active && !is_last, |d| {
                d.child(
                    div()
                        .absolute()
                        .right(px(-1.))
                        .top(px(8.))
                        .w(px(1.))
                        .h(px(14.))
                        .bg(crate::theme::hairline(t)),
                )
            });
            strip = strip.child(tab_el);
        }
        let new_tab_btn = div().flex_none().pl(px(4.)).child(
            crate::ui::icon_btn("newtab", "plus", 26., false)
                .tooltip(crate::ui::tooltip(tr!("New local tab (⌘T) · right click for more")))
                .on_click(cx.listener(|ws, _, window, cx| {
                    cx.stop_propagation();
                    let launch = ws.local_here(window, cx);
                    ws.open_tab(launch, window, cx)
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|ws, ev: &MouseDownEvent, _, cx| {
                        ws.tab_menu = Some((TabMenu::NewTab, ev.position));
                        cx.notify();
                    }),
                ),
        );

        let vsep = || {
            div()
                .flex_none()
                .w(px(1.))
                .h(px(14.))
                .mx(px(3.))
                .bg(crate::theme::hairline(t))
        };
        let is_ssh = self.active_is_ssh(window, cx);
        let make_sidebar_btn = |cx: &mut Context<Self>| {
            crate::ui::icon_btn("sidebar-toggle", "sidebar", 26., false)
                .tooltip(crate::ui::tooltip(tr!("Show or hide the sidebar (⌘B)")))
                .on_click(cx.listener(|ws, _, _, cx| {
                    cx.stop_propagation();
                    ws.show_sidebar = !ws.show_sidebar;
                    cx.notify();
                }))
        };

        let sidebar_header = self.show_sidebar.then(|| {
            div()
                .flex_none()
                .w(px(crate::settings::get().sidebar_width))
                .h_full()
                .pr(px(8.))
                .border_r_1()
                .border_color(crate::theme::hairline(t))
                .flex()
                .items_center()
                .justify_end()
                .child(make_sidebar_btn(cx))
        });

        let collapsed_btn = (!self.show_sidebar).then(|| make_sidebar_btn(cx));

        let right_bar = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap(px(4.))
            .pl(px(if self.show_sidebar { 8. } else { TRAFFIC_LIGHTS_W }))
            .pr(px(10.))
            // Bottom hairline drawn beneath tabs so the active tab physically merges into the terminal.
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(px(1.))
                    .bg(crate::theme::hairline(t)),
            )
            .when_some(collapsed_btn, |d, btn| d.child(btn).child(vsep()))
            .child(strip)
            .child(new_tab_btn)
            .child(vsep())
            .when(is_ssh, |d| {
                d.child(
                    div()
                        .id("sftp-toggle")
                        .flex_none()
                        .px(px(8.))
                        .h(px(26.))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .rounded(px(5.))
                        .cursor_pointer()
                        .font_family(mono_font())
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_hsla(if self.sftp_open { t.accent } else { t.muted }))
                        .when(self.sftp_open, |d| {
                            d.bg(to_hsla(t.accent).opacity(0.12))
                                .border_1()
                                .border_color(to_hsla(t.accent).opacity(0.35))
                        })
                        .hover(|d| d.bg(to_hsla(t.surface_hover)).text_color(to_hsla(t.foreground)))
                        .child(crate::ui::icon(
                            "folder",
                            13.,
                            if self.sftp_open {
                                to_hsla(t.accent)
                            } else {
                                to_hsla(t.muted)
                            },
                        ))
                        .child("SFTP")
                        .tooltip(crate::ui::tooltip(tr!("Files of this connection over SFTP (⇧⌘F)")))
                        .on_click(cx.listener(|ws, _, window, cx| {
                            cx.stop_propagation();
                            ws.toggle_sftp(window, cx);
                        })),
                )
            })
            .child(
                crate::ui::icon_btn("settings", "settings", 26., false)
                    .tooltip(crate::ui::tooltip(tr!("Settings (⌘,)")))
                    .on_click(cx.listener(|ws, _, window, cx| {
                        cx.stop_propagation();
                        ws.open_settings(window, cx);
                    })),
            );

        div()
            .id("tabbar")
            .h(px(TITLEBAR_H))
            .flex_none()
            .flex()
            .items_center()
            .bg(crate::theme::chrome_bg(t))
            .on_click(|ev: &ClickEvent, window, _| {
                if ev.click_count() == 2 {
                    window.zoom_window();
                }
            })
            .children(sidebar_header)
            .child(right_bar)
    }

    fn render_welcome(&self, cx: &mut Context<Self>) -> AnyElement {
        /// Small outlined button for a shell on the welcome screen.
        fn shell_chip(id: impl Into<ElementId>, label: impl Into<SharedString>, profile: bool) -> Stateful<Div> {
            let t = theme();
            div()
                .id(id)
                .h(px(26.))
                .px(px(9.))
                .rounded(px(5.))
                .border_1()
                .border_color(crate::theme::hairline(t))
                .bg(to_hsla(t.surface))
                .hover(|d| {
                    d.bg(to_hsla(t.surface_hover))
                        .border_color(to_hsla(t.accent).opacity(0.55))
                        .text_color(to_hsla(t.foreground))
                })
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(6.))
                .font_family(mono_font())
                .text_size(px(11.5))
                .text_color(to_hsla(t.muted))
                .child(crate::ui::icon(
                    "terminal",
                    12.,
                    to_hsla(if profile { t.accent } else { t.muted }),
                ))
                .child(label.into())
        }

        let t = theme();
        let default_shell = crate::settings::effective_default_shell();
        let default_shell_short = crate::profiles::shell_short_name(&default_shell);

        let locals = self
            .sidebar
            .as_ref()
            .map(|sb| sb.read(cx).local_profiles())
            .unwrap_or_default();
        let remotes = self
            .sidebar
            .as_ref()
            .map(|sb| sb.read(cx).remote_profiles())
            .unwrap_or_default();

        let cmd_row = |id: &'static str,
                       icon_name: &'static str,
                       label: &'static str,
                       meta: String,
                       shortcut: Option<&'static str>| {
            div()
                .id(id)
                .group("wrow")
                .w_full()
                .h(px(36.))
                .px(px(10.))
                .rounded(px(6.))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(10.))
                .hover(|d| d.bg(to_hsla(t.surface_hover).opacity(0.75)))
                .child(crate::ui::icon(icon_name, 14.5, to_hsla(t.muted)))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_hsla(t.foreground))
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .font_family(mono_font())
                        .text_size(px(11.))
                        .text_color(to_hsla(t.muted))
                        .child(meta),
                )
                .when_some(shortcut, |d, sc| d.child(crate::ui::kbd(sc)))
        };

        let mut shell_strip = div().flex().flex_wrap().gap(px(6.));
        if !locals.is_empty() {
            for (i, p) in locals.iter().take(6).enumerate() {
                let p = p.clone();
                let label = p.name.clone();
                shell_strip = shell_strip.child(
                    shell_chip(("welcome-loc", i), label, true)
                        .on_click(cx.listener(move |ws, _, window, cx| ws.open_profile(&p, window, cx))),
                );
            }
        } else {
            for (i, path) in self.shells.iter().take(5).enumerate() {
                let label = crate::profiles::shell_chip_label(path, &self.shells);
                let shell = path.clone();
                shell_strip = shell_strip.child(shell_chip(("welcome-sh", i), label, false).on_click(cx.listener(
                    move |ws, _, window, cx| {
                        ws.open_tab(
                            Launch::Local(LocalOpts {
                                shell: Some(shell.clone()),
                                ..Default::default()
                            }),
                            window,
                            cx,
                        );
                    },
                )));
            }
        }

        let mut remote_list = div().flex().flex_col().gap(px(1.));
        let has_remotes = !remotes.is_empty();
        for (i, p) in remotes.into_iter().take(4).enumerate() {
            let icon_name = p.kind.tag().icon();
            let tint = p
                .color
                .as_deref()
                .map(color_by_name)
                .unwrap_or_else(|| kind_color(p.kind.tag()));
            let sub = p.subtitle();
            let name = p.name.clone();
            remote_list = remote_list.child(
                div()
                    .id(("welcome-rem", i))
                    .h(px(32.))
                    .px(px(10.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .hover(|d| d.bg(to_hsla(t.surface_hover).opacity(0.75)))
                    .child(crate::ui::icon(icon_name, 13.5, to_hsla(tint)))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_hsla(t.foreground))
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .justify_end()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family(mono_font())
                            .text_size(px(11.))
                            .text_color(to_hsla(t.muted))
                            .child(sub),
                    )
                    .on_click(cx.listener(move |ws, _, window, cx| ws.open_profile(&p, window, cx))),
            );
        }

        let active_grad = crate::theme::active_gradient();
        let theme_meta = match active_grad {
            Some(g) => format!("{} · {}", t.name, crate::i18n::tr(g.effect_label)),
            None => tr!("{} · solid color", t.name),
        };

        div()
            .id("welcome-screen")
            .relative()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(32.))
            .child(
                div()
                    .w(px(480.))
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .gap(px(18.))
                    .when(active_grad.is_some(), |d| {
                        d.p(px(24.))
                            .rounded(px(12.))
                            .bg(to_hsla(t.surface).opacity(0.92))
                            .border_1()
                            .border_color(crate::theme::hairline_strong(t))
                            .shadow_lg()
                    })
                    // Architectural brand header
                    .child(
                        div()
                            .pb(px(14.))
                            .border_b_1()
                            .border_color(crate::theme::hairline(t))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .child(crate::ui::icon("rusty-mark", 24., to_hsla(t.accent)))
                                    .child(
                                        div()
                                            .text_size(px(17.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_hsla(t.foreground))
                                            .child("Rusty"),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family(mono_font())
                                    .text_size(px(11.))
                                    .text_color(to_hsla(t.muted))
                                    .child(format!("{default_shell_short} · macOS")),
                            ),
                    )
                    // Clean command-palette style actions (zero SaaS cards)
                    .child(
                        div()
                            .mx(px(-10.))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                cmd_row(
                                    "welcome-local",
                                    "terminal",
                                    tr!("New local terminal"),
                                    default_shell,
                                    Some("⌘T"),
                                )
                                .on_click(cx.listener(|ws, _, window, cx| {
                                    ws.open_tab(Launch::local(), window, cx);
                                })),
                            )
                            .child(
                                cmd_row(
                                    "welcome-new-conn",
                                    "plus",
                                    tr!("New connection…"),
                                    tr!("SSH · Local · VNC · RDP · Proxmox · Telnet · Serial").into(),
                                    None,
                                )
                                .on_click(cx.listener(|ws, _, window, cx| {
                                    ws.new_connection(window, cx);
                                })),
                            )
                            .child(
                                cmd_row(
                                    "welcome-new-folder",
                                    "folder-plus",
                                    tr!("New folder…"),
                                    tr!("Organize in a tree").into(),
                                    None,
                                )
                                .on_click(cx.listener(|ws, _, window, cx| {
                                    ws.group_dialog(None, None, window, cx);
                                })),
                            )
                            .child(
                                cmd_row(
                                    "welcome-search",
                                    "search",
                                    tr!("Search or connect…"),
                                    tr!("Connections and ~/.ssh/config").into(),
                                    Some("⌘P"),
                                )
                                .on_click(cx.listener(|ws, _, window, cx| {
                                    ws.show_sidebar = true;
                                    if let Some(sb) = ws.sidebar.clone() {
                                        sb.update(cx, |sb, cx| sb.focus_search(window, cx));
                                    }
                                    cx.notify();
                                })),
                            )
                            .child(
                                cmd_row(
                                    "welcome-settings",
                                    "settings",
                                    tr!("Settings and themes…"),
                                    theme_meta,
                                    Some("⌘,"),
                                )
                                .on_click(cx.listener(|ws, _, window, cx| {
                                    ws.open_settings(window, cx);
                                })),
                            ),
                    )
                    .when(has_remotes, |d| {
                        d.child(
                            div()
                                .pt(px(14.))
                                .border_t_1()
                                .border_color(crate::theme::hairline(t))
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .font_family(mono_font())
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(to_hsla(t.muted))
                                        .child(tr!("CONNECTIONS")),
                                )
                                .child(div().mx(px(-10.)).child(remote_list)),
                        )
                    })
                    .child(
                        div()
                            .pt(px(14.))
                            .border_t_1()
                            .border_color(crate::theme::hairline(t))
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(
                                div()
                                    .font_family(mono_font())
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_hsla(t.muted))
                                    .child(if locals.is_empty() {
                                        "SHELLS"
                                    } else {
                                        tr!("LOCAL TERMINALS")
                                    }),
                            )
                            .child(shell_strip),
                    ),
            )
            .when_some(active_grad, |d, g| {
                d.child(
                    div()
                        .id("welcome-grad-pill")
                        .absolute()
                        .bottom(px(14.))
                        .right(px(16.))
                        .px(px(9.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .bg(to_hsla(t.surface).opacity(0.86))
                        .border_1()
                        .border_color(crate::theme::hairline_strong(t))
                        .cursor_pointer()
                        .hover(|d| d.border_color(to_hsla(t.accent).opacity(0.75)))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .font_family(mono_font())
                        .text_size(px(11.))
                        .text_color(to_hsla(t.muted))
                        .child(crate::ui::icon("layers", 11.5, to_hsla(t.accent)))
                        .child(format!(
                            "{:02}/{} · {} · {}",
                            g.index,
                            crate::gradients::GRADIENTS.len(),
                            g.name,
                            crate::i18n::tr(g.effect_label)
                        ))
                        .on_click(cx.listener(|ws, _, window, cx| {
                            ws.open_settings(window, cx);
                        })),
                )
            })
            .into_any_element()
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        let st = crate::settings::get();
        let opacity = st.opacity;
        if opacity != self.applied_opacity {
            self.applied_opacity = opacity;
            window.set_background_appearance(if opacity < 1.0 {
                WindowBackgroundAppearance::Blurred
            } else {
                WindowBackgroundAppearance::Opaque
            });
        }
        let multi = self.tabs.get(self.active).is_some_and(|t| t.leaves().len() > 1);
        let active_id = self.focused_terminal(window, cx).map(|t| t.entity_id());
        self.split_bounds.borrow_mut().clear();
        let bounds = self.split_bounds.clone();
        let is_welcome = self.tabs.is_empty();
        let body = self
            .tabs
            .get(self.active)
            .map(|tab| {
                if multi
                    && let Some(zoom_id) = tab.zoomed
                    && let Some(term) = tab.leaves().into_iter().find(|l| l.entity_id() == zoom_id)
                {
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .size_full()
                        .border_t_1()
                        .border_color(to_hsla(t.accent).opacity(0.85))
                        .child(term)
                        .into_any_element()
                } else {
                    tab.root.render(active_id, multi, &bounds, cx)
                }
            })
            .unwrap_or_else(|| self.render_welcome(cx));
        let gradient_layer = crate::theme::active_gradient().map(|preset| {
            let intensity = if is_welcome {
                (0.45 + 0.55 * st.gradient_intensity).clamp(0.45, 1.0)
            } else {
                st.gradient_intensity
            };
            let paint_cfg = crate::gradients::GradientPaint {
                preset,
                dir: st.gradient_direction,
                with_effect: st.gradient_effect,
                base_bg: t.background,
                intensity,
                scale: 1.0,
            };
            div().absolute().inset_0().opacity(opacity).child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        crate::gradients::paint_gradient(bounds, paint_cfg, window, cx);
                    },
                )
                .size_full(),
            )
        });
        let sftp = if self.sftp_open && self.active_is_ssh(window, cx) {
            self.sftp_panel(window, cx)
        } else {
            None
        };
        let modal = self.modal.clone();
        let tab_menu = self.tab_menu.map(|(target, pos)| match target {
            TabMenu::Tab(i) => self.render_tab_menu(i, pos, cx),
            TabMenu::NewTab => self.render_new_tab_menu(pos, cx),
        });

        div()
            .key_context("Workspace")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(to_hsla(t.background).opacity(opacity))
            .text_color(to_hsla(t.foreground))
            .font_family(".SystemUIFont")
            .on_action(cx.listener(|ws, _: &NewTab, window, cx| {
                if ws.modal.is_some() {
                    return;
                }
                let launch = ws.local_here(window, cx);
                ws.open_tab(launch, window, cx)
            }))
            .on_action(cx.listener(|_, _: &NewWindow, _, cx| cx.defer(|cx| open_window(Initial::Default, cx))))
            .on_action(cx.listener(|ws, a: &ConnectGateway, window, cx| {
                if ws.modal.is_none() {
                    ws.connect_gateway(&a.id, window, cx)
                }
            }))
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &Zoom, window, _| window.zoom_window())
            .on_action(|_: &About, window, cx| {
                // Info only: nothing to do with the answer.
                drop(window.prompt(
                    PromptLevel::Info,
                    &format!("Rusty {}", env!("CARGO_PKG_VERSION")),
                    Some(tr!("Terminal and SSH, Telnet, serial, VNC and RDP client for macOS.")),
                    &[tr!("OK")],
                    cx,
                ));
            })
            .on_action(cx.listener(|ws, _: &CloseActive, window, cx| {
                if ws.modal.is_some() {
                    ws.close_modal(window, cx);
                } else if let Some(t) = ws.focused_terminal(window, cx) {
                    ws.request_close_pane(t.entity_id(), window, cx);
                } else if ws.tabs.is_empty() {
                    // Nothing left to close but the window itself. Deferred:
                    // saving the session reads this workspace.
                    let id = cx.entity_id();
                    window.defer(cx, move |window, cx| {
                        forget_window(id, cx);
                        window.remove_window();
                    });
                }
            }))
            .on_action(cx.listener(|ws, _: &SplitRight, window, cx| {
                if ws.modal.is_none() {
                    ws.split(Axis::Row, window, cx);
                }
            }))
            .on_action(cx.listener(|ws, _: &SplitDown, window, cx| {
                if ws.modal.is_none() {
                    ws.split(Axis::Column, window, cx);
                }
            }))
            .on_action(cx.listener(|ws, _: &ToggleSplitZoom, window, cx| {
                if ws.modal.is_none() {
                    ws.toggle_split_zoom(window, cx);
                }
            }))
            .on_action(cx.listener(|ws, _: &EqualizeSplits, _, cx| {
                if ws.modal.is_none() {
                    ws.equalize_splits(cx);
                }
            }))
            .on_action(cx.listener(|ws, _: &NextTab, window, cx| {
                if ws.modal.is_some() {
                    return;
                }
                let n = (ws.active + 1) % ws.tabs.len().max(1);
                ws.switch_tab(n, window, cx)
            }))
            .on_action(cx.listener(|ws, _: &PrevTab, window, cx| {
                if ws.modal.is_some() {
                    return;
                }
                let len = ws.tabs.len().max(1);
                let n = (ws.active + len - 1) % len;
                ws.switch_tab(n, window, cx)
            }))
            .on_action(cx.listener(|ws, _: &NextPane, window, cx| {
                if ws.modal.is_none() {
                    ws.cycle_pane(1, window, cx);
                }
            }))
            .on_action(cx.listener(|ws, _: &PrevPane, window, cx| {
                if ws.modal.is_none() {
                    ws.cycle_pane(-1, window, cx);
                }
            }))
            .on_action(cx.listener(|_, _: &Quit, window, cx| {
                // Deferred: it reads every workspace, this one included.
                window.defer(cx, quit_confirmed);
            }))
            .on_action(cx.listener(|ws, _: &ToggleSidebar, _, cx| {
                if ws.modal.is_some() {
                    return;
                }
                ws.show_sidebar = !ws.show_sidebar;
                cx.notify();
            }))
            .on_action(cx.listener(|ws, _: &ToggleSftp, window, cx| {
                if ws.modal.is_none() {
                    ws.toggle_sftp(window, cx);
                }
            }))
            .on_action(cx.listener(|ws, _: &OpenSettings, window, cx| {
                if ws.modal.is_none() {
                    ws.open_settings(window, cx);
                }
            }))
            .on_action(cx.listener(|ws, _: &OpenVmSettings, window, cx| {
                ws.open_settings_tab(crate::settings_dialog::Tab::Gateways, window, cx);
            }))
            .on_action(cx.listener(|ws, _: &QuickConnect, window, cx| {
                if ws.modal.is_some() {
                    return;
                }
                ws.show_sidebar = true;
                if let Some(sb) = ws.sidebar.clone() {
                    sb.update(cx, |sb, cx| sb.focus_search(window, cx));
                }
                cx.notify();
            }))
            .on_key_down(cx.listener(|ws, ev: &KeyDownEvent, window, cx| {
                let k = &ev.keystroke;
                if k.key == "escape" && ws.tab_menu.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if ws.modal.is_some() {
                    return;
                }
                // cmd-1..9 jump to a tab.
                if k.modifiers.platform
                    && !k.modifiers.shift
                    && let Ok(n @ 1..=9) = k.key.parse::<usize>()
                {
                    let i = if n == 9 { ws.tabs.len().saturating_sub(1) } else { n - 1 };
                    ws.switch_tab(i, window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_move(cx.listener(|ws, ev: &MouseMoveEvent, window, cx| {
                if let Some(edge) = ws.dragging_panel {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        let x = f32::from(ev.position.x);
                        let w = f32::from(window.viewport_size().width);
                        crate::settings::set_transient(|s| match edge {
                            PanelEdge::Sidebar => s.sidebar_width = x,
                            PanelEdge::Sftp => s.sftp_width = w - x,
                        });
                        cx.notify();
                    } else {
                        ws.dragging_panel = None;
                        crate::settings::update(|_| {});
                    }
                    return;
                }
                if ws.dragging_split.is_some() {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        ws.drag_split(ev.position, cx);
                    } else {
                        ws.dragging_split = None;
                        ws.changed(cx);
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|ws, _, _, cx| {
                    if ws.dragging_panel.take().is_some() {
                        // Save the width the drag left in memory.
                        crate::settings::update(|_| {});
                        cx.notify();
                    }
                    if ws.dragging_split.take().is_some() {
                        ws.changed(cx);
                    }
                }),
            )
            .child(self.render_tab_bar(window, cx))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .when_some(self.sidebar.clone().filter(|_| self.show_sidebar), |d, sb| {
                        d.child(sb).child(panel_handle(PanelEdge::Sidebar, cx))
                    })
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .children(gradient_layer)
                            .child(div().relative().flex().flex_1().min_w_0().min_h_0().child(body)),
                    )
                    .when_some(sftp, |d, p| d.child(panel_handle(PanelEdge::Sftp, cx)).child(p)),
            )
            .children(tab_menu)
            .when_some(modal, |d, m| {
                d.child(
                    div()
                        .id("modal-backdrop")
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(black().opacity(0.42))
                        // A stray click outside must not throw away what was
                        // typed in a dialog: Esc, ⌘W or its buttons close it.
                        .occlude()
                        .child(m),
                )
            })
    }
}
