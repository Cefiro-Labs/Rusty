//! Modal dialogs: profile editor and group name dialog.

use std::collections::{BTreeMap, HashSet};

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::forward::{Forward, ForwardKind};
use crate::profiles::{
    COLORS, Group, KindTag, Profile, ProfileKind, Store, available_shells, new_id, serial_devices, shell_chip_label,
    shell_short_name,
};
use crate::proxy::{Proxy, ProxyKind};
use crate::script::Step;
use crate::ssh::AuthMethod;

fn fwd_placeholder(k: ForwardKind) -> &'static str {
    match k {
        ForwardKind::Local => "8080:localhost:80",
        ForwardKind::Remote => "9000:localhost:3000",
        ForwardKind::Dynamic => "1080",
    }
}
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{color_by_name, theme, to_hsla};
use crate::workspace::Workspace;

const BAUDS: [u32; 8] = [9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600];

// ---- small building blocks ---------------------------------------------------

/// A page of the profile editor. Each protocol shows the pages it needs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum EditorTab {
    General,
    /// SSH: ProxyJump and proxy.
    Network,
    /// SSH: port forwards, agent and X11.
    Forwards,
    /// SSH: host keys, which keys, old algorithms.
    Security,
    /// SSH: reconnect, TERM, environment.
    Session,
    /// SSH: the SFTP panel.
    Files,
    /// Terminals: the login script.
    Login,
    /// Local: startup command, login shell, what happens on exit.
    Startup,
    /// Text terminals: theme, font, log, keys, highlights, bell.
    Terminal,
    /// Serial pages.
    Port,
    Text,
    /// VNC: view only, clipboard, keys.
    Control,
    /// RDP pages (Display also for VNC).
    Display,
    Devices,
    Experience,
    Input,
}

impl EditorTab {
    fn label(self) -> &'static str {
        match self {
            EditorTab::General => "General",
            EditorTab::Network => tr!("Network"),
            EditorTab::Forwards => tr!("Forwarding"),
            EditorTab::Security => tr!("Security"),
            EditorTab::Session => tr!("Session"),
            EditorTab::Files => tr!("Files"),
            EditorTab::Login => tr!("Login"),
            EditorTab::Startup => tr!("Startup"),
            EditorTab::Terminal => "Terminal",
            EditorTab::Port => tr!("Port"),
            EditorTab::Text => tr!("Text"),
            EditorTab::Control => "Control",
            EditorTab::Display => tr!("Display"),
            EditorTab::Devices => tr!("Devices"),
            EditorTab::Experience => tr!("Experience"),
            EditorTab::Input => tr!("Keyboard and session"),
        }
    }

    /// The pages a protocol shows, General first.
    fn for_kind(kind: KindTag) -> &'static [EditorTab] {
        use EditorTab::*;
        match kind {
            KindTag::Ssh => &[General, Network, Security, Forwards, Session, Terminal, Files, Login],
            KindTag::Rdp => &[General, Display, Devices, Experience, Input],
            // The login script answers terminal output; VNC has none.
            KindTag::Vnc => &[General, Display, Control],
            KindTag::Serial => &[General, Port, Text, Terminal, Login],
            KindTag::Telnet => &[General, Text, Terminal, Login],
            KindTag::Local => &[General, Startup, Terminal, Login],
        }
    }
}

fn field(label: &'static str, child: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(to_hsla(theme().muted))
                .child(label),
        )
        .child(child)
}

fn close_modal(ws: &WeakEntity<Workspace>, window: &mut Window, cx: &mut App) {
    if let Some(ws) = ws.upgrade() {
        ws.update(cx, |ws, cx| ws.close_modal(window, cx));
    }
}

// ---- interactive folder tree picker --------------------------------------------

pub(crate) struct FolderPicker {
    pub(crate) selected: Option<String>,
    collapsed: HashSet<String>,
}

impl FolderPicker {
    pub(crate) fn new(selected: Option<String>) -> Self {
        Self {
            selected,
            collapsed: HashSet::new(),
        }
    }
}

/// Compact selector field showing the chosen folder path (or Root) and opening the tree picker.
pub(crate) fn folder_selector_control<V: 'static>(
    id: &'static str,
    selected: Option<&str>,
    groups: &[Group],
    on_open: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    on_clear: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let t = theme();
    let store = Store {
        groups: groups.to_vec(),
        ..Default::default()
    };
    let path_label = selected
        .filter(|id| groups.iter().any(|g| g.id == *id))
        .map(|id| store.folder_path(id));
    let has_folder = path_label.is_some();

    div()
        .id(id)
        .w_full()
        .h(px(34.))
        .px(px(10.))
        .rounded(px(8.))
        .bg(crate::theme::surface_input(t))
        .border_1()
        .border_color(crate::theme::hairline_strong(t))
        .hover(|d| d.border_color(to_hsla(t.accent).opacity(0.55)))
        .flex()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .on_click(cx.listener(move |v, _, window, cx| on_open(v, window, cx)))
        .child(crate::ui::icon(
            if selected.is_some_and(crate::profiles::is_gateway_id) && has_folder {
                "gateway"
            } else {
                "folder"
            },
            14.,
            if has_folder {
                to_hsla(t.accent)
            } else {
                to_hsla(t.muted)
            },
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(13.))
                .text_color(if has_folder {
                    to_hsla(t.foreground)
                } else {
                    to_hsla(t.muted)
                })
                .child(path_label.unwrap_or_else(|| tr!("Root (no folder)").into())),
        )
        .when(has_folder, |d| {
            d.child(
                div()
                    .id(SharedString::from(format!("{id}-clear")))
                    .flex_none()
                    .size(px(20.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|d| d.bg(to_hsla(t.surface_hover)))
                    .child(crate::ui::icon("close", 11., to_hsla(t.muted)))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        cx.stop_propagation();
                        on_clear(v, cx);
                    })),
            )
        })
        .child(
            div()
                .flex_none()
                .px(px(7.))
                .py(px(2.))
                .rounded(px(5.))
                .bg(to_hsla(t.surface_hover))
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(to_hsla(t.foreground))
                .child(tr!("Choose…")),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_picker_branch<V: 'static>(
    parent: Option<&str>,
    depth: usize,
    allowed: &[Group],
    allowed_ids: &HashSet<&str>,
    visited: &mut HashSet<String>,
    picker: &FolderPicker,
    get_picker: fn(&mut V) -> &mut Option<FolderPicker>,
    apply: fn(&mut V, Option<String>),
    tree: &mut Stateful<Div>,
    cx: &mut Context<V>,
) {
    let t = theme();
    let children: Vec<Group> = allowed
        .iter()
        .filter(|g| {
            let eff_parent = g.parent.as_deref().filter(|p| allowed_ids.contains(p));
            eff_parent == parent
        })
        .cloned()
        .collect();

    for g in children {
        if !visited.insert(g.id.clone()) {
            continue;
        }
        let has_children = allowed.iter().any(|c| c.parent.as_deref() == Some(g.id.as_str()));
        let collapsed = picker.collapsed.contains(&g.id);
        let selected = picker.selected.as_deref() == Some(g.id.as_str());
        let indent = (depth as f32) * 18.0;
        let id_toggle = g.id.clone();
        let id_pick = g.id.clone();

        let chevron: AnyElement = if has_children {
            div()
                .id(SharedString::from(format!("fp-chev-{}", g.id)))
                .flex_none()
                .size(px(18.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .hover(|d| d.bg(to_hsla(t.surface_hover)))
                .child(crate::ui::icon(
                    if collapsed { "chevron-right" } else { "chevron-down" },
                    12.,
                    to_hsla(t.muted),
                ))
                .on_click(cx.listener(move |v, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(p) = get_picker(v)
                        && !p.collapsed.remove(&id_toggle)
                    {
                        p.collapsed.insert(id_toggle.clone());
                    }
                    cx.notify();
                }))
                .into_any_element()
        } else {
            div().flex_none().size(px(18.)).into_any_element()
        };

        let row = div()
            .id(SharedString::from(format!("fp-row-{}", g.id)))
            .flex_none()
            .mx(px(8.))
            .pl(px(8. + indent))
            .pr(px(10.))
            .h(px(32.))
            .rounded(px(7.))
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .when(selected, |d| d.bg(to_hsla(t.accent).opacity(0.16)))
            .when(!selected, |d| d.hover(|d| d.bg(to_hsla(t.surface_hover))))
            .on_click(cx.listener(move |v, ev: &ClickEvent, _, cx| {
                cx.stop_propagation();
                if ev.click_count() >= 2 {
                    *get_picker(v) = None;
                    apply(v, Some(id_pick.clone()));
                } else if let Some(p) = get_picker(v) {
                    p.selected = Some(id_pick.clone());
                }
                cx.notify();
            }))
            .child(chevron)
            .child(crate::ui::icon(
                if crate::profiles::is_gateway_id(&g.id) {
                    "gateway"
                } else {
                    "folder"
                },
                14.,
                if selected || !collapsed {
                    to_hsla(t.accent)
                } else {
                    to_hsla(t.muted)
                },
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(13.))
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(to_hsla(t.foreground))
                    .child(g.name.clone()),
            )
            .when(selected, |d| d.child(crate::ui::icon("check", 13., to_hsla(t.accent))));

        *tree = std::mem::replace(tree, div().id("tmp")).child(row);

        if !collapsed {
            render_picker_branch(
                Some(g.id.as_str()),
                depth + 1,
                allowed,
                allowed_ids,
                visited,
                picker,
                get_picker,
                apply,
                tree,
                cx,
            );
        }
    }
}

pub(crate) fn render_folder_picker<V: 'static>(
    title: &'static str,
    groups: &[Group],
    excluded_root: Option<&str>,
    picker: &FolderPicker,
    get_picker: fn(&mut V) -> &mut Option<FolderPicker>,
    apply: fn(&mut V, Option<String>),
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let t = theme();
    let full_store = Store {
        groups: groups.to_vec(),
        ..Default::default()
    };
    let allowed: Vec<Group> = groups
        .iter()
        .filter(|g| excluded_root.is_none_or(|ex| !full_store.is_descendant(&g.id, ex)))
        .cloned()
        .collect();
    let allowed_ids: HashSet<&str> = allowed.iter().map(|g| g.id.as_str()).collect();
    let dest_label = picker
        .selected
        .as_deref()
        .filter(|id| allowed_ids.contains(id))
        .map(|id| full_store.folder_path(id))
        .unwrap_or_else(|| tr!("Root").into());

    let root_selected = picker.selected.is_none();
    let mut tree = div()
        .id("folder-picker-tree")
        .flex_1()
        .min_h(px(140.))
        .max_h(px(300.))
        .overflow_y_scroll()
        .py(px(8.))
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .id("fp-root")
                .flex_none()
                .mx(px(8.))
                .px(px(10.))
                .h(px(32.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .gap(px(8.))
                .cursor_pointer()
                .when(root_selected, |d| d.bg(to_hsla(t.accent).opacity(0.16)))
                .when(!root_selected, |d| d.hover(|d| d.bg(to_hsla(t.surface_hover))))
                .on_click(cx.listener(move |v, ev: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    if ev.click_count() >= 2 {
                        *get_picker(v) = None;
                        apply(v, None);
                    } else if let Some(p) = get_picker(v) {
                        p.selected = None;
                    }
                    cx.notify();
                }))
                .child(crate::ui::icon(
                    "sidebar",
                    14.,
                    if root_selected {
                        to_hsla(t.accent)
                    } else {
                        to_hsla(t.muted)
                    },
                ))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(13.))
                        .font_weight(if root_selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(to_hsla(t.foreground))
                        .child(tr!("Root")),
                )
                .when(!root_selected, |d| {
                    d.child(
                        div()
                            .text_size(px(11.))
                            .text_color(to_hsla(t.muted))
                            .child(tr!("No folder")),
                    )
                })
                .when(root_selected, |d| {
                    d.child(crate::ui::icon("check", 13., to_hsla(t.accent)))
                }),
        );

    let mut visited = HashSet::new();
    render_picker_branch(
        None,
        0,
        &allowed,
        &allowed_ids,
        &mut visited,
        picker,
        get_picker,
        apply,
        &mut tree,
        cx,
    );

    if allowed.is_empty() {
        tree = tree.child(
            div()
                .px(px(18.))
                .py(px(14.))
                .text_size(px(12.))
                .text_color(to_hsla(t.muted))
                .child(tr!(
                    "There are no folders yet. If you confirm, it will be saved at the root."
                )),
        );
    }

    let sheet = crate::ui::sheet_frame(420.)
        .id("folder-picker-dialog")
        .child(
            div()
                .px(px(18.))
                .pt(px(15.))
                .pb(px(11.))
                .border_b_1()
                .border_color(crate::theme::hairline(t))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(to_hsla(t.muted))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(tr!("Destination: {dest_label}", dest_label = dest_label)),
                ),
        )
        .child(tree)
        .child(
            crate::ui::sheet_footer()
                .child(div().flex_1())
                .child(
                    crate::ui::btn("fp-cancel", tr!("Cancel"), crate::ui::ButtonKind::Ghost).on_click(cx.listener(
                        move |v, _, _, cx| {
                            *get_picker(v) = None;
                            cx.notify();
                        },
                    )),
                )
                .child(
                    crate::ui::btn("fp-ok", tr!("Select"), crate::ui::ButtonKind::Primary).on_click(cx.listener(
                        move |v, _, _, cx| {
                            if let Some(p) = get_picker(v).take() {
                                apply(v, p.selected);
                            }
                            cx.notify();
                        },
                    )),
                ),
        );

    div()
        .id("folder-picker-backdrop")
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(black().opacity(0.45))
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |v, _, _, cx| {
                cx.stop_propagation();
                *get_picker(v) = None;
                cx.notify();
            }),
        )
        .child(sheet)
}

// ---- profile editor -------------------------------------------------------------

pub struct ProfileEditor {
    workspace: WeakEntity<Workspace>,
    id: String,
    existing: bool,
    kind: KindTag,
    group: Option<String>,
    color: Option<String>,
    /// The gateways, to know whether `group` is behind one.
    gateways: Vec<crate::gateway::Gateway>,
    auth: AuthMethod,
    save_password: bool,
    groups: Vec<Group>,
    devices: Vec<String>,
    shells: Vec<String>,
    error: Option<String>,
    focus: FocusHandle,
    name: Entity<TextInput>,
    shell: Entity<TextInput>,
    ssh_shell: Entity<TextInput>,
    args: Entity<TextInput>,
    cwd: Entity<TextInput>,
    env: Entity<TextInput>,
    host: Entity<TextInput>,
    port: Entity<TextInput>,
    user: Entity<TextInput>,
    identity: Entity<TextInput>,
    jump: Entity<TextInput>,
    device: Entity<TextInput>,
    baud: Entity<TextInput>,
    domain: Entity<TextInput>,
    forwards: Vec<(ForwardKind, Entity<TextInput>)>,
    agent_forward: bool,
    x11: bool,
    proxy_kind: ProxyKind,
    proxy: Entity<TextInput>,
    /// Login script rows: (expect, send).
    script: Vec<(Entity<TextInput>, Entity<TextInput>)>,
    tab: EditorTab,
    /// RDP display, devices and experience options.
    rdp: crate::rdp_client::RdpOptions,
    /// Typing a custom desktop size (instead of a preset).
    rdp_custom: bool,
    /// Serial port and text options.
    serial: crate::serial::SerialOptions,
    ssh: crate::ssh::SshOptions,
    telnet: crate::telnet::TelnetOptions,
    vnc: crate::vnc_client::VncOptions,
    /// TERM for SSH and Telnet.
    term: Entity<TextInput>,
    local: crate::profiles::LocalOptions,
    startup: Entity<TextInput>,
    /// Terminal page: options, and the inputs for font, log folder and words.
    term_opts: crate::term_options::TermOptions,
    font: Entity<TextInput>,
    log_dir: Entity<TextInput>,
    words: Entity<TextInput>,
    sftp_remote: Entity<TextInput>,
    sftp_local: Entity<TextInput>,
    rdp_w: Entity<TextInput>,
    rdp_h: Entity<TextInput>,
    rdp_folder: Entity<TextInput>,
    folder_picker: Option<FolderPicker>,
    /// Snapshot of the form when it opened, to warn about unsaved edits.
    initial: String,
    _subs: Vec<Subscription>,
}

fn checkbox(id: &'static str, on: bool, label: &'static str) -> Stateful<Div> {
    let t = theme();
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(9.))
        .cursor_pointer()
        .text_size(px(12.5))
        .child(
            div()
                .flex_none()
                .size(px(17.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .border_1()
                .border_color(if on {
                    to_hsla(t.accent)
                } else {
                    crate::theme::hairline_strong(t)
                })
                .when(on, |d| {
                    d.bg(to_hsla(t.accent))
                        .child(crate::ui::icon("check", 11., crate::theme::on_accent(t)))
                }),
        )
        .child(label)
}

fn small_x(id: impl Into<ElementId>) -> Stateful<Div> {
    crate::ui::icon_btn(id, "trash", 26., false)
}

fn proxy_placeholder(k: ProxyKind) -> &'static str {
    match k {
        ProxyKind::Command => "nc -X connect -x proxy:3128 %h %p",
        _ => tr!("[user:password@]proxy.lan:1080"),
    }
}

impl ProfileEditor {
    /// `profile`: the profile to edit (or a pre-filled new one).
    /// `existing`: whether it is already saved (enables Delete/Duplicate).
    pub fn new(
        workspace: WeakEntity<Workspace>,
        profile: Profile,
        existing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (groups, gateways) = Store::load().map(|s| (s.groups, s.gateways)).unwrap_or_default();
        let mk = |ph: &str, text: String, cx: &mut Context<Self>| {
            cx.new(|cx| TextInput::new(ph.to_string(), cx).with_text(text))
        };
        let default_shell = crate::settings::effective_default_shell();

        let (mut shell, mut ssh_shell, mut args, mut cwd, mut env) = (
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        );
        let (mut host, mut port, mut user, mut identity, mut jump) = (
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        );
        let (mut device, mut baud, mut domain) = (String::new(), String::new(), String::new());
        let (mut auth, mut save_password) = (AuthMethod::Auto, false);
        let (mut fwds, mut agent_forward, mut x11, mut proxy) = (Vec::new(), false, false, Proxy::default());
        let mut rdp = crate::rdp_client::RdpOptions::default();
        let mut serial = crate::serial::SerialOptions::default();
        let mut ssh = crate::ssh::SshOptions::default();
        let mut telnet = crate::telnet::TelnetOptions::default();
        let mut vnc = crate::vnc_client::VncOptions::default();
        let mut term = String::new();
        let mut local = crate::profiles::LocalOptions::default();
        match &profile.kind {
            ProfileKind::Local {
                shell: s,
                args: a,
                cwd: c,
                env: e,
                options,
            } => {
                local = options.clone();
                shell = s.clone();
                args = a.iter().map(|a| quote_word(a)).collect::<Vec<_>>().join(" ");
                cwd = c.clone();
                env = e
                    .iter()
                    .map(|(k, v)| quote_word(&format!("{k}={v}")))
                    .collect::<Vec<_>>()
                    .join(" ");
            }
            ProfileKind::Ssh {
                host: h,
                port: p,
                port_explicit,
                user: u,
                auth: a,
                identity_file,
                proxy_jump,
                save_password: sp,
                forwards: f,
                agent_forward: ag,
                x11: xx,
                proxy: pr,
                shell: sh,
                options,
            } => {
                ssh = options.clone();
                term = ssh.term.clone();
                env = ssh
                    .env
                    .iter()
                    .map(|(k, v)| quote_word(&format!("{k}={v}")))
                    .collect::<Vec<_>>()
                    .join(" ");
                fwds = f.clone();
                agent_forward = *ag;
                x11 = *xx;
                proxy = pr.clone();
                ssh_shell = sh.clone();
                host = h.clone();
                port = if *p == 22 && !*port_explicit {
                    String::new()
                } else {
                    p.to_string()
                };
                user = u.clone();
                auth = *a;
                identity = identity_file.clone();
                jump = proxy_jump.clone();
                save_password = *sp;
            }
            ProfileKind::Telnet {
                host: h,
                port: p,
                options,
            } => {
                telnet = options.clone();
                term = telnet.term.clone();
                host = h.clone();
                port = if *p == 23 { String::new() } else { p.to_string() };
            }
            ProfileKind::Serial {
                device: d,
                baud: b,
                options,
            } => {
                device = d.clone();
                baud = b.to_string();
                serial = options.clone();
            }
            ProfileKind::Vnc {
                host: h,
                port: p,
                user: u,
                save_password: sp,
                options,
            } => {
                vnc = options.clone();
                host = h.clone();
                port = if *p == 5900 { String::new() } else { p.to_string() };
                user = u.clone();
                save_password = *sp;
            }
            ProfileKind::Rdp {
                host: h,
                port: p,
                user: u,
                domain: d,
                save_password: sp,
                options,
            } => {
                host = h.clone();
                port = if *p == 3389 { String::new() } else { p.to_string() };
                user = u.clone();
                domain = d.clone();
                save_password = *sp;
                rdp = options.clone();
            }
        }

        let (sftp_remote, sftp_local) = (ssh.sftp.remote_dir.clone(), ssh.sftp.local_dir.clone());
        let this = Self {
            workspace,
            id: profile.id.clone(),
            existing,
            kind: profile.kind.tag(),
            group: profile.group.clone(),
            color: profile.color.clone(),
            gateways,
            auth,
            save_password,
            groups,
            devices: serial_devices(),
            shells: available_shells(),
            error: None,
            focus: cx.focus_handle(),
            name: mk(tr!("My server"), profile.name.clone(), cx),
            shell: mk(&default_shell, shell, cx),
            ssh_shell: mk(tr!("Server default (e.g. zsh, bash, sh)"), ssh_shell, cx),
            args: mk(tr!("-l (automatic for shells)"), args, cx),
            cwd: mk(tr!("~ (home folder)"), cwd, cx),
            env: mk(tr!("KEY=value OTHER=value"), env, cx),
            host: mk(tr!("server.com, IP or ~/.ssh/config alias"), host, cx),
            port: mk("22", port, cx),
            user: mk(&std::env::var("USER").unwrap_or_default(), user, cx),
            identity: mk("~/.ssh/id_ed25519", identity, cx),
            jump: mk(tr!("bastion or user@bastion:22"), jump, cx),
            device: mk("/dev/cu.usbserial-…", device, cx),
            baud: mk("115200", baud, cx),
            domain: mk(tr!("(optional) COMPANY"), domain, cx),
            forwards: fwds
                .iter()
                .map(|f| (f.kind, mk(fwd_placeholder(f.kind), f.spec.clone(), cx)))
                .collect(),
            agent_forward,
            x11,
            proxy_kind: proxy.kind,
            proxy: mk(proxy_placeholder(proxy.kind), proxy.value.clone(), cx),
            script: profile
                .login_script
                .iter()
                .map(|st| {
                    (
                        mk(tr!("login: or /regex/"), st.expect.clone(), cx),
                        mk(tr!("what to type"), st.send.clone(), cx),
                    )
                })
                .collect(),
            tab: EditorTab::General,
            rdp_custom: !rdp.fits_pane() && !crate::rdp_client::RESOLUTIONS.contains(&(rdp.width, rdp.height)),
            rdp_w: mk(
                "1920",
                if rdp.fits_pane() {
                    String::new()
                } else {
                    rdp.width.to_string()
                },
                cx,
            ),
            rdp_h: mk(
                "1080",
                if rdp.fits_pane() {
                    String::new()
                } else {
                    rdp.height.to_string()
                },
                cx,
            ),
            rdp_folder: mk(tr!("None (e.g. ~/Shared)"), rdp.shared_folder.clone(), cx),
            rdp,
            serial,
            ssh,
            telnet,
            vnc,
            term: mk("xterm-256color", term, cx),
            startup: mk(
                tr!("(optional) e.g. htop, tmux attach, cd ~/project && git status"),
                local.startup_command.clone(),
                cx,
            ),
            local,
            font: mk(
                tr!("From Settings (e.g. Menlo, JetBrains Mono)"),
                profile.terminal.font_family.clone(),
                cx,
            ),
            log_dir: mk("~/Documents/Rusty/Registros", profile.terminal.log_dir.clone(), cx),
            words: mk(
                tr!("error, warning, failed"),
                profile.terminal.highlights.join(", "),
                cx,
            ),
            term_opts: profile.terminal.clone(),
            sftp_remote: mk(tr!("The terminal's (e.g. /var/www or ~/project)"), sftp_remote, cx),
            sftp_local: mk("~/Downloads", sftp_local, cx),
            folder_picker: None,
            initial: String::new(),
            _subs: Vec::new(),
        };
        let mut this = this;
        this.initial = this.fingerprint(cx);
        for input in this.inputs() {
            this.watch(&input, window, cx);
        }
        this.update_port_placeholder(cx);
        this.name.read(cx).focus(window);
        this
    }

    /// Enter saves, Esc closes, typing clears the error.
    fn watch(&mut self, input: &Entity<TextInput>, window: &mut Window, cx: &mut Context<Self>) {
        let sub = cx.subscribe_in(input, window, |ed, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Submit => {
                if let Some(p) = ed.folder_picker.take() {
                    ed.group = p.selected;
                    cx.notify();
                } else {
                    ed.save(false, window, cx);
                }
            }
            InputEvent::Cancel => {
                if ed.folder_picker.take().is_some() {
                    cx.notify();
                } else {
                    ed.request_close(window, cx);
                }
            }
            InputEvent::Changed if ed.error.take().is_some() => cx.notify(),
            _ => {}
        });
        self._subs.push(sub);
    }

    fn add_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kind = ForwardKind::Local;
        let input = cx.new(|cx| TextInput::new(fwd_placeholder(kind), cx));
        self.watch(&input, window, cx);
        input.read(cx).focus(window);
        self.forwards.push((kind, input));
        cx.notify();
    }

    fn add_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let e = cx.new(|cx| TextInput::new(tr!("login: or /regex/"), cx));
        let s = cx.new(|cx| TextInput::new(tr!("what to type"), cx));
        self.watch(&e, window, cx);
        self.watch(&s, window, cx);
        e.read(cx).focus(window);
        self.script.push((e, s));
        cx.notify();
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        let mut v = vec![
            self.proxy.clone(),
            self.name.clone(),
            self.shell.clone(),
            self.ssh_shell.clone(),
            self.args.clone(),
            self.cwd.clone(),
            self.env.clone(),
            self.term.clone(),
            self.startup.clone(),
            self.font.clone(),
            self.log_dir.clone(),
            self.words.clone(),
            self.sftp_remote.clone(),
            self.sftp_local.clone(),
            self.host.clone(),
            self.port.clone(),
            self.user.clone(),
            self.identity.clone(),
            self.jump.clone(),
            self.device.clone(),
            self.baud.clone(),
            self.domain.clone(),
            self.rdp_w.clone(),
            self.rdp_h.clone(),
            self.rdp_folder.clone(),
        ];
        v.extend(self.forwards.iter().map(|(_, i)| i.clone()));
        for (e, s) in &self.script {
            v.push(e.clone());
            v.push(s.clone());
        }
        v
    }

    /// The folders and gateways it can hang from.
    fn containers(&self) -> Vec<Group> {
        Store {
            groups: self.groups.clone(),
            gateways: self.gateways.clone(),
            ..Default::default()
        }
        .containers()
    }

    /// Whether where it hangs goes out through a gateway.
    fn through_gateway(&self) -> bool {
        Store {
            groups: self.groups.clone(),
            gateways: self.gateways.clone(),
            ..Default::default()
        }
        .gateway_chain(self.group.as_deref())
        .is_some()
    }

    /// Everything the form holds, as text, to tell whether it was edited.
    fn fingerprint(&self, cx: &App) -> String {
        let mut out = format!(
            "{:?}|{:?}|{:?}|{:?}|{}|{}|{}|{:?}|",
            self.kind,
            self.group,
            self.color,
            self.auth,
            self.save_password,
            self.agent_forward,
            self.x11,
            self.proxy_kind,
        );
        for (k, _) in &self.forwards {
            out.push_str(&format!("{k:?},"));
        }
        out.push_str(&format!("{:?}|{}|", self.rdp, self.rdp_custom));
        out.push_str(&format!(
            "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|",
            self.local, self.term_opts, self.serial, self.ssh, self.telnet, self.vnc
        ));
        for input in self.inputs() {
            out.push('\u{1f}');
            out.push_str(input.read(cx).text());
        }
        out
    }

    /// Cancel / Esc: asks before throwing away unsaved edits.
    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fingerprint(cx) == self.initial {
            close_modal(&self.workspace, window, cx);
            return;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            tr!("Discard changes?"),
            Some(tr!("You changed this connection and haven't saved it.")),
            &[tr!("Discard"), tr!("Keep editing")],
            cx,
        );
        cx.spawn_in(window, async move |ed, cx| {
            if answer.await == Ok(0) {
                let _ = ed.update_in(cx, |ed, window, cx| close_modal(&ed.workspace, window, cx));
            }
        })
        .detach();
    }

    fn update_port_placeholder(&mut self, cx: &mut Context<Self>) {
        let ph = match self.kind {
            KindTag::Telnet => "23",
            KindTag::Vnc => "5900",
            KindTag::Rdp => "3389",
            _ => "22",
        };
        self.port.update(cx, |i, cx| {
            i.set_placeholder(ph);
            cx.notify();
        });
        let name_ph = match self.kind {
            KindTag::Local => tr!("zsh, sh, Project…"),
            _ => tr!("My server"),
        };
        self.name.update(cx, |i, cx| {
            i.set_placeholder(name_ph);
            cx.notify();
        });
    }

    fn text(&self, e: &Entity<TextInput>, cx: &App) -> String {
        e.read(cx).text().trim().to_string()
    }

    /// The profile the form describes, or the error to show and the page of
    /// the field that causes it.
    fn build(&self, cx: &App) -> Result<Profile, (EditorTab, String)> {
        use EditorTab as Tab;
        let on = |tab: EditorTab| move |e: String| (tab, e);
        let missing_host = || (Tab::General, tr!("The host is missing.").to_string());
        let parse_port = |s: String, default: u16| -> Result<u16, (EditorTab, String)> {
            if s.is_empty() {
                Ok(default)
            } else {
                s.parse().map_err(|_| (Tab::General, tr!("Invalid port: “{s}”", s = s)))
            }
        };
        let kind = match self.kind {
            KindTag::Local => {
                let env = parse_env(&self.text(&self.env, cx)).map_err(on(Tab::General))?;
                ProfileKind::Local {
                    shell: self.text(&self.shell, cx),
                    args: split_words(&self.text(&self.args, cx)).map_err(on(Tab::General))?,
                    cwd: self.text(&self.cwd, cx),
                    env,
                    options: crate::profiles::LocalOptions {
                        startup_command: self.text(&self.startup, cx),
                        ..self.local.clone()
                    },
                }
            }
            KindTag::Ssh => {
                let host = self.text(&self.host, cx);
                if host.is_empty() {
                    return Err(missing_host());
                }
                let mut forwards = Vec::new();
                for (kind, input) in &self.forwards {
                    let spec = self.text(input, cx);
                    if spec.is_empty() {
                        continue;
                    }
                    let f = Forward { kind: *kind, spec };
                    f.parse()
                        .map_err(|e| (Tab::Forwards, tr!("Forwarding “{}”: {e}", f.spec, e = e)))?;
                    forwards.push(f);
                }
                let proxy = Proxy {
                    kind: self.proxy_kind,
                    value: self.text(&self.proxy, cx),
                };
                if proxy.kind != ProxyKind::None && proxy.value.is_empty() {
                    return Err((Tab::Network, tr!("The proxy address or command is missing.").into()));
                }
                ProfileKind::Ssh {
                    host,
                    port: parse_port(self.text(&self.port, cx), 22)?,
                    port_explicit: !self.text(&self.port, cx).is_empty(),
                    user: self.text(&self.user, cx),
                    auth: self.auth,
                    identity_file: self.text(&self.identity, cx),
                    proxy_jump: self.text(&self.jump, cx),
                    save_password: self.save_password && matches!(self.auth, AuthMethod::Auto | AuthMethod::Password),
                    forwards,
                    agent_forward: self.agent_forward,
                    x11: self.x11,
                    proxy,
                    shell: self.text(&self.ssh_shell, cx),
                    options: crate::ssh::SshOptions {
                        env: parse_env(&self.text(&self.env, cx)).map_err(on(Tab::Session))?,
                        term: self.text(&self.term, cx),
                        sftp: crate::sftp_panel::SftpOptions {
                            remote_dir: self.text(&self.sftp_remote, cx),
                            local_dir: self.text(&self.sftp_local, cx),
                            ..self.ssh.sftp.clone()
                        },
                        ..self.ssh.clone()
                    },
                }
            }
            KindTag::Telnet => {
                let host = self.text(&self.host, cx);
                if host.is_empty() {
                    return Err(missing_host());
                }
                ProfileKind::Telnet {
                    host,
                    port: parse_port(self.text(&self.port, cx), 23)?,
                    options: crate::telnet::TelnetOptions {
                        term: self.text(&self.term, cx),
                        ..self.telnet.clone()
                    },
                }
            }
            KindTag::Serial => {
                let device = self.text(&self.device, cx);
                if device.is_empty() {
                    return Err((Tab::General, tr!("The device is missing.").into()));
                }
                let b = self.text(&self.baud, cx);
                let baud = if b.is_empty() {
                    115_200
                } else {
                    b.parse()
                        .map_err(|_| (Tab::General, tr!("Invalid baud rate: “{b}”", b = b)))?
                };
                ProfileKind::Serial {
                    device,
                    baud,
                    options: self.serial.clone(),
                }
            }
            KindTag::Vnc => {
                let host = self.text(&self.host, cx);
                if host.is_empty() {
                    return Err(missing_host());
                }
                ProfileKind::Vnc {
                    host,
                    port: parse_port(self.text(&self.port, cx), 5900)?,
                    user: self.text(&self.user, cx),
                    save_password: self.save_password,
                    options: self.vnc.clone(),
                }
            }
            KindTag::Rdp => {
                let host = self.text(&self.host, cx);
                if host.is_empty() {
                    return Err(missing_host());
                }
                let mut options = self.rdp.clone();
                options.shared_folder = self.text(&self.rdp_folder, cx);
                if self.rdp_custom {
                    let dim = |e: &Entity<TextInput>, what: &str| -> Result<u16, (EditorTab, String)> {
                        let t = self.text(e, cx);
                        match t.parse::<u16>() {
                            Ok(v) if (200..=8192).contains(&v) => Ok(v),
                            _ => Err((
                                Tab::Display,
                                tr!(
                                    "Invalid {what}: “{t}” (between 200 and 8192 pixels)",
                                    what = what,
                                    t = t
                                ),
                            )),
                        }
                    };
                    options.width = dim(&self.rdp_w, tr!("width"))?;
                    options.height = dim(&self.rdp_h, tr!("height"))?;
                }
                ProfileKind::Rdp {
                    host,
                    port: parse_port(self.text(&self.port, cx), 3389)?,
                    user: self.text(&self.user, cx),
                    domain: self.text(&self.domain, cx),
                    save_password: self.save_password,
                    options,
                }
            }
        };
        if !self.kind.uses_gateway() && self.through_gateway() {
            return Err((
                Tab::General,
                tr!(
                    "“{}” can't go through a gateway: choose a remote connection or another folder.",
                    self.kind.label()
                ),
            ));
        }
        let mut name = self.text(&self.name, cx);
        if name.is_empty() {
            name = match &kind {
                ProfileKind::Local { shell, .. } => {
                    if shell.is_empty() {
                        tr!("Local terminal").into()
                    } else {
                        shell_short_name(shell)
                    }
                }
                ProfileKind::Ssh { host, .. }
                | ProfileKind::Telnet { host, .. }
                | ProfileKind::Vnc { host, .. }
                | ProfileKind::Rdp { host, .. } => host.clone(),
                ProfileKind::Serial { device, .. } => device.trim_start_matches("/dev/").into(),
            };
        }
        let login_script: Vec<Step> = self
            .script
            .iter()
            .map(|(e, s)| Step {
                expect: e.read(cx).text().to_string(),
                send: s.read(cx).text().to_string(),
            })
            .filter(|st| !st.expect.is_empty() || !st.send.is_empty())
            .collect();
        crate::script::Runner::new(&login_script).map_err(|e| (Tab::Login, tr!("Login script: {e}", e = e)))?;
        Ok(Profile {
            id: self.id.clone(),
            name,
            group: self.group.clone(),
            color: self.color.clone(),
            gateway: None,
            login_script,
            terminal: if matches!(self.kind, KindTag::Vnc | KindTag::Rdp) {
                Default::default()
            } else {
                crate::term_options::TermOptions {
                    font_family: self.text(&self.font, cx),
                    log_dir: self.text(&self.log_dir, cx),
                    highlights: crate::term_options::parse_words(&self.text(&self.words, cx)),
                    ..self.term_opts.clone()
                }
            },
            kind,
        })
    }

    /// Show a validation error on the page of the field that causes it.
    fn invalid(&mut self, (tab, error): (EditorTab, String), cx: &mut Context<Self>) {
        if EditorTab::for_kind(self.kind).contains(&tab) {
            self.tab = tab;
        }
        self.error = Some(error);
        cx.notify();
    }

    fn save(&mut self, connect: bool, window: &mut Window, cx: &mut Context<Self>) {
        let profile = match self.build(cx) {
            Ok(p) => p,
            Err(e) => return self.invalid(e, cx),
        };
        fn auth_target(k: &ProfileKind) -> (&'static str, &str, &str) {
            match k {
                ProfileKind::Ssh { host, user, .. } => ("ssh", host.as_str(), user.as_str()),
                ProfileKind::Rdp { host, user, .. } => ("rdp", host.as_str(), user.as_str()),
                ProfileKind::Vnc { host, user, .. } => ("vnc", host.as_str(), user.as_str()),
                ProfileKind::Telnet { host, .. } => ("telnet", host.as_str(), ""),
                ProfileKind::Serial { device, .. } => ("serial", device.as_str(), ""),
                ProfileKind::Local { .. } => ("local", "", ""),
            }
        }
        let mut target_changed = false;
        let res = Store::load().and_then(|mut s| {
            if let Some(prev) = s.profiles.iter().find(|p| p.id == profile.id) {
                let exit = |group: &Option<String>| s.gateway_chain(group.as_deref()).map(|g| g.id);
                target_changed =
                    auth_target(&prev.kind) != auth_target(&profile.kind) || exit(&prev.group) != exit(&profile.group);
            }
            s.upsert(profile.clone());
            s.save()
        });
        if let Err(e) = res {
            self.error = Some(tr!("Couldn't save: {e}", e = e));
            cx.notify();
            return;
        }
        // Forget stored password if disabled OR if protocol/host/user changed (prevents credential leak).
        let keep_password = matches!(
            profile.kind,
            ProfileKind::Ssh {
                save_password: true,
                ..
            } | ProfileKind::Vnc {
                save_password: true,
                ..
            } | ProfileKind::Rdp {
                save_password: true,
                ..
            }
        );
        if !keep_password || target_changed {
            crate::keychain::forget(&profile.id);
        }
        let ws = self.workspace.clone();
        if let Some(ws) = ws.upgrade() {
            ws.update(cx, |ws, cx| {
                ws.profiles_changed(cx);
                ws.close_modal(window, cx);
                if connect {
                    ws.open_profile(&profile, window, cx);
                }
            });
        }
    }

    fn duplicate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut p = match self.build(cx) {
            Ok(p) => p,
            Err(e) => return self.invalid(e, cx),
        };
        p.id = new_id("p");
        p.name = tr!("{} (copy)", p.name);
        let ws = self.workspace.clone();
        let res = Store::load().and_then(|mut s| {
            s.upsert(p.clone());
            s.save()
        });
        if let Err(e) = res {
            self.error = Some(tr!("Couldn't save: {e}", e = e));
            cx.notify();
            return;
        }
        if let Some(ws) = ws.upgrade() {
            ws.update(cx, |ws, cx| {
                ws.profiles_changed(cx);
                ws.edit_profile(p, true, window, cx);
            });
        }
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.text(&self.name, cx);
        let answer = window.prompt(
            PromptLevel::Warning,
            &tr!("Delete the connection “{name}”?", name = name),
            Some(tr!("This can't be undone.")),
            &[tr!("Delete connection"), tr!("Cancel")],
            cx,
        );
        let id = self.id.clone();
        let ws = self.workspace.clone();
        cx.spawn_in(window, async move |ed, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let res = Store::load().and_then(|mut s| {
                s.remove_profile(&id);
                s.save()
            });
            if let Err(e) = res {
                // Still in the file: keep the editor open and say why.
                let _ = ed.update(cx, |ed, cx| {
                    ed.error = Some(tr!("Couldn't save: {e}", e = e));
                    cx.notify();
                });
                return;
            }
            let _ = cx.update(|window, cx| {
                if let Some(ws) = ws.upgrade() {
                    ws.update(cx, |ws, cx| {
                        ws.profiles_changed(cx);
                        ws.close_modal(window, cx);
                    });
                }
            });
        })
        .detach();
    }

    fn pick_cwd(&mut self, cx: &mut Context<Self>) {
        let input = self.cwd.clone();
        self.pick_folder_into(input, tr!("Choose starting folder"), cx);
    }

    /// Folder chooser that writes the path (with ~) into `input`.
    fn pick_folder_into(&mut self, input: Entity<TextInput>, title: &'static str, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(title.into()),
        });
        let cwd = input;
        cx.spawn(async move |_, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(p) = paths.first()
            {
                let home = dirs::home_dir().unwrap_or_default();
                let shown = match p.strip_prefix(&home) {
                    Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
                    Ok(rest) => format!("~/{}", rest.display()),
                    Err(_) => p.display().to_string(),
                };
                let _ = cwd.update(cx, |i, cx| {
                    i.set_text(shown);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn pick_key(&mut self, cx: &mut Context<Self>) {
        // Tip: ⇧⌘. in the panel shows hidden folders such as ~/.ssh.
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr!("Choose key").into()),
        });
        let identity = self.identity.clone();
        cx.spawn(async move |_, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(p) = paths.first()
            {
                let home = dirs::home_dir().unwrap_or_default();
                let shown = match p.strip_prefix(&home) {
                    Ok(rest) => format!("~/{}", rest.display()),
                    Err(_) => p.display().to_string(),
                };
                let _ = identity.update(cx, |i, cx| {
                    i.set_text(shown);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn render_forwards(&self, cx: &mut Context<Self>) -> Div {
        let t = theme();
        let mut col = div().flex().flex_col().gap(px(6.));
        for (i, (kind, input)) in self.forwards.iter().enumerate() {
            let kinds = [ForwardKind::Local, ForwardKind::Remote, ForwardKind::Dynamic]
                .into_iter()
                .fold(div().flex().flex_none().gap(px(4.)), |d, k| {
                    d.child(
                        crate::ui::chip(
                            SharedString::from(format!("fk-{i}-{}", k.label())),
                            k.label(),
                            *kind == k,
                        )
                        .on_click(cx.listener(move |ed, _, _, cx| {
                            if let Some((kk, input)) = ed.forwards.get_mut(i) {
                                *kk = k;
                                input.update(cx, |inp, cx| {
                                    inp.set_placeholder(fwd_placeholder(k));
                                    cx.notify();
                                });
                            }
                            cx.notify();
                        })),
                    )
                });
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(kinds)
                    .child(div().flex_1().min_w_0().child(input.clone()))
                    .child(small_x(("fwd-del", i)).on_click(cx.listener(move |ed, _, _, cx| {
                        if i < ed.forwards.len() {
                            ed.forwards.remove(i);
                        }
                        cx.notify();
                    }))),
            );
        }
        col.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    crate::ui::btn("fwd-add", tr!("+ Add"), crate::ui::ButtonKind::Secondary)
                        .on_click(cx.listener(|ed, _, w, cx| ed.add_forward(w, cx))),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(to_hsla(t.muted))
                        .child(tr!("Local 8080:db:5432 · Remote 9000:localhost:3000 · SOCKS 1080")),
                ),
        )
    }

    fn render_proxy(&self, cx: &mut Context<Self>) -> Div {
        let chips = ProxyKind::ALL.into_iter().fold(div().flex().gap(px(6.)), |d, k| {
            d.child(
                crate::ui::chip(
                    SharedString::from(format!("px-{}", k.label())),
                    k.label(),
                    self.proxy_kind == k,
                )
                .on_click(cx.listener(move |ed, _, _, cx| {
                    ed.proxy_kind = k;
                    ed.proxy.update(cx, |i, cx| {
                        i.set_placeholder(proxy_placeholder(k));
                        cx.notify();
                    });
                    cx.notify();
                })),
            )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(chips)
            .when(self.proxy_kind != ProxyKind::None, |d| d.child(self.proxy.clone()))
    }

    fn render_script(&self, cx: &mut Context<Self>) -> Div {
        let t = theme();
        let mut col = div().flex().flex_col().gap(px(6.));
        for (i, (e, s)) in self.script.iter().enumerate() {
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_none()
                            .w(px(46.))
                            .text_size(px(11.5))
                            .text_color(to_hsla(t.muted))
                            .child(tr!("Wait for")),
                    )
                    .child(div().flex_1().min_w_0().child(e.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(11.5))
                            .text_color(to_hsla(t.muted))
                            .child(tr!("type")),
                    )
                    .child(div().flex_1().min_w_0().child(s.clone()))
                    .child(small_x(("step-del", i)).on_click(cx.listener(move |ed, _, _, cx| {
                        if i < ed.script.len() {
                            ed.script.remove(i);
                        }
                        cx.notify();
                    }))),
            );
        }
        col.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    crate::ui::btn("step-add", tr!("+ Step"), crate::ui::ButtonKind::Secondary)
                        .on_click(cx.listener(|ed, _, w, cx| ed.add_step(w, cx))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(11.))
                        .text_color(to_hsla(t.muted))
                        .child(tr!(
                            "Presses Return automatically after each step (saved as plain text)."
                        )),
                ),
        )
    }

    /// RDP options, grouped like the macOS RDP app: display, devices and
    /// sound, experience, keyboard and mouse, session.
    fn render_rdp_page(&self, tab: EditorTab, col: Div, cx: &mut Context<Self>) -> Div {
        use crate::rdp_client::{COLOR_DEPTHS, ClipboardMode, KEYBOARD_LAYOUTS, LinkSpeed, RESOLUTIONS, SCALES};
        let t = theme();
        let o = &self.rdp;
        let row = || div().flex().flex_wrap().gap(px(6.));
        let hint = |text: &'static str| div().text_size(px(11.5)).text_color(to_hsla(t.muted)).child(text);
        // A chip that edits the options when clicked.
        fn pick(
            id: impl Into<ElementId>,
            label: impl Into<SharedString>,
            on: bool,
            cx: &mut Context<ProfileEditor>,
            f: impl Fn(&mut ProfileEditor) + 'static,
        ) -> Stateful<Div> {
            crate::ui::chip(id, label, on).on_click(cx.listener(move |ed, _, _, cx| {
                f(ed);
                cx.notify();
            }))
        }
        fn check(
            id: &'static str,
            on: bool,
            label: &'static str,
            cx: &mut Context<ProfileEditor>,
            f: impl Fn(&mut crate::rdp_client::RdpOptions) + 'static,
        ) -> Stateful<Div> {
            checkbox(id, on, label).on_click(cx.listener(move |ed, _, _, cx| {
                f(&mut ed.rdp);
                cx.notify();
            }))
        }

        // ---- display
        let fit = o.fits_pane() && !self.rdp_custom;
        let mut res = row().child(pick("rdp-res-fit", tr!("Fit the window"), fit, cx, |ed| {
            ed.rdp_custom = false;
            ed.rdp.width = 0;
            ed.rdp.height = 0;
        }));
        for (i, (w, h)) in RESOLUTIONS.iter().copied().enumerate() {
            let on = !self.rdp_custom && o.width == w && o.height == h;
            res = res.child(pick(("rdp-res", i), format!("{w} × {h}"), on, cx, move |ed| {
                ed.rdp_custom = false;
                ed.rdp.width = w;
                ed.rdp.height = h;
            }));
        }
        res = res.child(pick("rdp-res-custom", tr!("Custom…"), self.rdp_custom, cx, |ed| {
            ed.rdp_custom = true;
        }));
        let custom = self.rdp_custom.then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().w(px(90.)).child(self.rdp_w.clone()))
                .child("×")
                .child(div().w(px(90.)).child(self.rdp_h.clone()))
                .child(hint(tr!("pixels")))
        });
        let mut scales = row();
        for (i, sc) in SCALES.iter().copied().enumerate() {
            let label = if sc == 0 {
                tr!("Automatic").to_string()
            } else {
                format!("{sc} %")
            };
            scales = scales.child(pick(("rdp-scale", i), label, o.scale == sc, cx, move |ed| {
                ed.rdp.scale = sc
            }));
        }
        let mut colors = row();
        for (i, (bits, label)) in COLOR_DEPTHS.iter().copied().enumerate() {
            colors = colors.child(pick(
                ("rdp-color", i),
                crate::i18n::tr(label),
                o.color_depth == bits,
                cx,
                move |ed| ed.rdp.color_depth = bits,
            ));
        }

        // ---- devices
        let mut clip = row();
        for (i, m) in ClipboardMode::ALL.iter().copied().enumerate() {
            clip = clip.child(pick(("rdp-clip", i), m.label(), o.clipboard == m, cx, move |ed| {
                ed.rdp.clipboard = m
            }));
        }
        let sound = row()
            .child(pick("rdp-audio-on", tr!("On this Mac"), o.audio, cx, |ed| {
                ed.rdp.audio = true
            }))
            .child(pick("rdp-audio-off", tr!("Don't play"), !o.audio, cx, |ed| {
                ed.rdp.audio = false
            }));

        // ---- experience
        let mut speeds = row();
        for (i, sp) in LinkSpeed::ALL.iter().copied().enumerate() {
            speeds = speeds.child(pick(("rdp-speed", i), sp.label(), o.speed == sp, cx, move |ed| {
                ed.rdp.apply_speed(sp)
            }));
        }
        let experience = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(check("rdp-wall", o.wallpaper, tr!("Desktop background"), cx, |o| {
                o.wallpaper = !o.wallpaper
            }))
            .child(check("rdp-font", o.font_smoothing, tr!("Font smoothing"), cx, |o| {
                o.font_smoothing = !o.font_smoothing
            }))
            .child(check(
                "rdp-comp",
                o.composition,
                tr!("Desktop composition (transparency)"),
                cx,
                |o| o.composition = !o.composition,
            ))
            .child(check(
                "rdp-drag",
                o.window_drag,
                tr!("Show contents while dragging windows"),
                cx,
                |o| o.window_drag = !o.window_drag,
            ))
            .child(check(
                "rdp-anim",
                o.menu_animations,
                tr!("Menu and window animations"),
                cx,
                |o| o.menu_animations = !o.menu_animations,
            ))
            .child(check("rdp-themes", o.themes, tr!("Visual styles"), cx, |o| {
                o.themes = !o.themes
            }))
            .child(check("rdp-shadow", o.cursor_shadow, tr!("Pointer shadow"), cx, |o| {
                o.cursor_shadow = !o.cursor_shadow
            }))
            .child(check(
                "rdp-compress",
                o.compression,
                tr!("Compress session data"),
                cx,
                |o| o.compression = !o.compression,
            ));

        // ---- keyboard
        let mut layouts = row();
        for (i, (id, label)) in KEYBOARD_LAYOUTS.iter().copied().enumerate() {
            layouts = layouts.child(pick(
                ("rdp-kbd", i),
                crate::i18n::tr(label),
                o.keyboard_layout == id,
                cx,
                move |ed| ed.rdp.keyboard_layout = id,
            ));
        }

        let reset = crate::ui::btn(
            ("rdp-defaults", tab as usize),
            tr!("Reset this tab"),
            crate::ui::ButtonKind::Ghost,
        )
        .on_click(cx.listener(move |ed, _, _, cx| {
            ed.reset_rdp_page(tab, cx);
            cx.notify();
        }));

        let page = match tab {
            EditorTab::Display => col
                .child(field(tr!("Resolution"), div().flex().flex_col().gap(px(8.)).child(res).children(custom)))
                .when(fit, |d| {
                    d.child(check(
                        "rdp-follow",
                        o.follow_resize,
                        tr!("Update the resolution when the window is resized"),
                        cx,
                        |o| o.follow_resize = !o.follow_resize,
                    ))
                })
                .child(check("rdp-retina", o.retina, tr!("Optimize for Retina displays"), cx, |o| {
                    o.retina = !o.retina
                }))
                .child(hint(
                    tr!("With Retina, real pixels are requested (sharper); without it, the desktop is smaller and scaled up."),
                ))
                .child(field(tr!("Windows scaling"), scales))
                .child(field(tr!("Color quality"), colors)),
            EditorTab::Devices => col
                .child(field(tr!("Clipboard"), clip))
                .child(hint(tr!("Text. To paste on the remote, ⌘V or Ctrl+V inside the desktop.")))
                .child(field(tr!("Sound"), sound))
                .child(check("rdp-mic", o.microphone, tr!("Use this Mac's microphone"), cx, |o| {
                    o.microphone = !o.microphone
                }))
                .child(field(
                    tr!("Shared folder"),
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(div().flex_1().child(self.rdp_folder.clone()))
                        .child(
                            crate::ui::btn("rdp-folder-pick", tr!("Choose…"), crate::ui::ButtonKind::Secondary).on_click(
                                cx.listener(|ed, _, _, cx| {
                                    let input = ed.rdp_folder.clone();
                                    ed.pick_folder_into(input, tr!("Folder the remote computer will see"), cx);
                                }),
                            ),
                        ),
                ))
                .child(hint(tr!("Shows up in Windows Explorer as another drive.")))
                .child(check(
                    "rdp-printer",
                    o.printer,
                    tr!("Print to the Mac's default printer"),
                    cx,
                    |o| o.printer = !o.printer,
                )),
            EditorTab::Experience => col
                .child(field(tr!("Connection speed"), speeds))
                .child(hint(tr!("Choosing a speed sets the boxes below; you can change them afterwards.")))
                .child(experience),
            EditorTab::Input => col
                .child(crate::ui::section_heading(tr!("KEYBOARD AND MOUSE")))
                .child(field(tr!("Keyboard layout"), layouts))
                .child(check(
                    "rdp-swap",
                    o.swap_mouse_buttons,
                    tr!("Swap mouse buttons"),
                    cx,
                    |o| o.swap_mouse_buttons = !o.swap_mouse_buttons,
                ))
                .child(crate::ui::divider())
                .child(crate::ui::section_heading(tr!("SESSION")))
                .child(check(
                    "rdp-reconnect",
                    o.auto_reconnect,
                    tr!("Reconnect only if the connection drops"),
                    cx,
                    |o| o.auto_reconnect = !o.auto_reconnect,
                )),
            _ => return col,
        };
        page.child(crate::ui::divider()).child(div().flex().child(reset))
    }

    /// Put one RDP page back to the defaults, leaving the other pages alone.
    fn reset_rdp_page(&mut self, tab: EditorTab, cx: &mut Context<Self>) {
        let d = crate::rdp_client::RdpOptions::default();
        let o = &mut self.rdp;
        match tab {
            EditorTab::Display => {
                o.width = d.width;
                o.height = d.height;
                o.follow_resize = d.follow_resize;
                o.retina = d.retina;
                o.scale = d.scale;
                o.color_depth = d.color_depth;
                self.rdp_custom = false;
            }
            EditorTab::Devices => {
                o.clipboard = d.clipboard;
                o.audio = d.audio;
                o.microphone = d.microphone;
                o.printer = d.printer;
                self.rdp_folder.update(cx, |i, cx| {
                    i.set_text("");
                    cx.notify();
                });
            }
            EditorTab::Experience => {
                o.speed = d.speed;
                o.wallpaper = d.wallpaper;
                o.font_smoothing = d.font_smoothing;
                o.composition = d.composition;
                o.menu_animations = d.menu_animations;
                o.window_drag = d.window_drag;
                o.themes = d.themes;
                o.cursor_shadow = d.cursor_shadow;
                o.compression = d.compression;
            }
            EditorTab::Input => {
                o.keyboard_layout = d.keyboard_layout;
                o.swap_mouse_buttons = d.swap_mouse_buttons;
                o.auto_reconnect = d.auto_reconnect;
            }
            _ => {}
        }
    }

    fn render_serial_page(&self, tab: EditorTab, col: Div, cx: &mut Context<Self>) -> Div {
        use crate::serial::{DATA_BITS, FlowControl, NewLine, Parity, SerialOptions};
        let t = theme();
        let o = &self.serial;
        let row = || div().flex().flex_wrap().gap(px(6.));
        let hint = |text: &'static str| div().text_size(px(11.5)).text_color(to_hsla(t.muted)).child(text);
        fn pick(
            id: impl Into<ElementId>,
            label: impl Into<SharedString>,
            on: bool,
            cx: &mut Context<ProfileEditor>,
            f: impl Fn(&mut SerialOptions) + 'static,
        ) -> Stateful<Div> {
            crate::ui::chip(id, label, on).on_click(cx.listener(move |ed, _, _, cx| {
                f(&mut ed.serial);
                cx.notify();
            }))
        }
        fn check(
            id: &'static str,
            on: bool,
            label: &'static str,
            cx: &mut Context<ProfileEditor>,
            f: impl Fn(&mut SerialOptions) + 'static,
        ) -> Stateful<Div> {
            checkbox(id, on, label).on_click(cx.listener(move |ed, _, _, cx| {
                f(&mut ed.serial);
                cx.notify();
            }))
        }
        match tab {
            EditorTab::Port => {
                let bits = DATA_BITS.iter().copied().fold(row(), |d, b| {
                    d.child(pick(
                        ("ser-bits", b as usize),
                        b.to_string(),
                        o.data_bits == b,
                        cx,
                        move |o| o.data_bits = b,
                    ))
                });
                let parity = Parity::ALL.iter().copied().enumerate().fold(row(), |d, (i, p)| {
                    d.child(pick(("ser-parity", i), p.label(), o.parity == p, cx, move |o| {
                        o.parity = p
                    }))
                });
                let stop = [1u8, 2].into_iter().fold(row(), |d, b| {
                    d.child(pick(
                        ("ser-stop", b as usize),
                        b.to_string(),
                        o.stop_bits == b,
                        cx,
                        move |o| o.stop_bits = b,
                    ))
                });
                let flow = FlowControl::ALL.iter().copied().enumerate().fold(row(), |d, (i, f)| {
                    d.child(pick(("ser-flow", i), f.label(), o.flow == f, cx, move |o| o.flow = f))
                });
                col.child(
                    div()
                        .flex()
                        .gap(px(18.))
                        .child(field(tr!("Data bits"), bits))
                        .child(field(tr!("Stop bits"), stop)),
                )
                .child(field(tr!("Parity"), parity))
                .child(hint(tr!("The most common is 8 bits, no parity and 1 stop bit (8N1).")))
                .child(field(tr!("Flow control"), flow))
                .child(crate::ui::divider())
                .child(check(
                    "ser-dtr",
                    o.dtr,
                    tr!("Raise DTR when opening the port"),
                    cx,
                    |o| o.dtr = !o.dtr,
                ))
                .child(check(
                    "ser-rts",
                    o.rts,
                    tr!("Raise RTS when opening the port"),
                    cx,
                    |o| o.rts = !o.rts,
                ))
                .child(hint(tr!(
                    "Turn them off if the board (Arduino, ESP32…) resets on connect."
                )))
                .child(check(
                    "ser-reopen",
                    o.auto_reopen,
                    tr!("Reopen the port when the USB is plugged back in"),
                    cx,
                    |o| o.auto_reopen = !o.auto_reopen,
                ))
            }
            EditorTab::Text => {
                let nl = NewLine::ALL.iter().copied().enumerate().fold(row(), |d, (i, n)| {
                    d.child(pick(("ser-nl", i), n.label(), o.send_newline == n, cx, move |o| {
                        o.send_newline = n
                    }))
                });
                let delays = |id: &'static str,
                              current: u32,
                              values: &[u32],
                              set: fn(&mut SerialOptions, u32),
                              cx: &mut Context<Self>| {
                    values.iter().copied().fold(row(), |d, ms| {
                        let label = if ms == 0 {
                            tr!("No delay").to_string()
                        } else {
                            format!("{ms} ms")
                        };
                        d.child(pick((id, ms as usize), label, current == ms, cx, move |o| set(o, ms)))
                    })
                };
                let char_delay = delays(
                    "ser-cdelay",
                    o.char_delay_ms,
                    &[0, 1, 2, 5, 10, 20],
                    |o, v| o.char_delay_ms = v,
                    cx,
                );
                let line_delay = delays(
                    "ser-ldelay",
                    o.line_delay_ms,
                    &[0, 10, 50, 100, 250, 500],
                    |o, v| o.line_delay_ms = v,
                    cx,
                );
                col.child(field(tr!("Return sends"), nl))
                    .child(check(
                        "ser-lf",
                        o.lf_is_newline,
                        tr!("Start a new line on LF"),
                        cx,
                        |o| o.lf_is_newline = !o.lf_is_newline,
                    ))
                    .child(hint(tr!(
                        "Turn it on if the output staircases (the device only sends LF)."
                    )))
                    .child(check(
                        "ser-echo",
                        o.local_echo,
                        tr!("Local echo (show what you type)"),
                        cx,
                        |o| o.local_echo = !o.local_echo,
                    ))
                    .child(crate::ui::divider())
                    .child(field(tr!("Delay between characters"), char_delay))
                    .child(field(tr!("Delay between lines"), line_delay))
                    .child(hint(tr!("For slow devices that drop characters when pasting.")))
                    .child(crate::ui::divider())
                    .child(check(
                        "ser-hex",
                        o.hex_view,
                        tr!("Show received data in hex"),
                        cx,
                        |o| o.hex_view = !o.hex_view,
                    ))
                    .child(check(
                        "ser-time",
                        o.timestamps,
                        tr!("Put the time at the start of each received line"),
                        cx,
                        |o| o.timestamps = !o.timestamps,
                    ))
                    .child(hint(tr!("BREAK: Edit menu › Send BREAK (⇧⌘B) with the tab open.")))
            }
            _ => col,
        }
    }

    /// Chips that write the TERM input.
    fn term_chips(&self, cx: &mut Context<Self>) -> Div {
        let cur = self.term.read(cx).text().trim().to_string();
        crate::ssh::TERM_NAMES
            .iter()
            .enumerate()
            .fold(div().flex().flex_wrap().gap(px(6.)), |d, (i, &name)| {
                let input = self.term.clone();
                let on = cur == name || (cur.is_empty() && i == 0);
                d.child(
                    crate::ui::chip(("term", i), name, on).on_click(cx.listener(move |_, _, _, cx| {
                        input.update(cx, |inp, cx| {
                            inp.set_text(if i == 0 { "" } else { name });
                            cx.notify();
                        });
                        cx.notify();
                    })),
                )
            })
    }

    fn render_ssh_page(&self, tab: EditorTab, col: Div, cx: &mut Context<Self>) -> Div {
        use crate::ssh::{CONNECT_TIMEOUTS, HostKeyPolicy, KEEPALIVES, SshOptions};
        let t = theme();
        let o = &self.ssh;
        let row = || div().flex().flex_wrap().gap(px(6.));
        let hint = |text: &'static str| div().text_size(px(11.5)).text_color(to_hsla(t.muted)).child(text);
        fn pick(
            id: impl Into<ElementId>,
            label: impl Into<SharedString>,
            on: bool,
            cx: &mut Context<ProfileEditor>,
            f: impl Fn(&mut SshOptions) + 'static,
        ) -> Stateful<Div> {
            crate::ui::chip(id, label, on).on_click(cx.listener(move |ed, _, _, cx| {
                f(&mut ed.ssh);
                cx.notify();
            }))
        }
        fn check(
            id: &'static str,
            on: bool,
            label: &'static str,
            cx: &mut Context<ProfileEditor>,
            f: impl Fn(&mut SshOptions) + 'static,
        ) -> Stateful<Div> {
            checkbox(id, on, label).on_click(cx.listener(move |ed, _, _, cx| {
                f(&mut ed.ssh);
                cx.notify();
            }))
        }
        match tab {
            EditorTab::Network => {
                let keep = KEEPALIVES.iter().copied().fold(row(), |d, s| {
                    let label = if s == 0 {
                        tr!("Off").to_string()
                    } else {
                        format!("{s} s")
                    };
                    d.child(pick(
                        ("ssh-keep", s as usize),
                        label,
                        o.keepalive_secs == s,
                        cx,
                        move |o| o.keepalive_secs = s,
                    ))
                });
                let timeout = CONNECT_TIMEOUTS.iter().copied().fold(row(), |d, s| {
                    d.child(pick(
                        ("ssh-timeout", s as usize),
                        format!("{s} s"),
                        o.connect_timeout_secs == s,
                        cx,
                        move |o| o.connect_timeout_secs = s,
                    ))
                });
                col.child(field(tr!("Keep the connection alive every"), keep))
                    .child(hint(tr!(
                        "Stops a router or firewall from dropping a session that has been idle."
                    )))
                    .child(field(tr!("Connection timeout"), timeout))
                    .child(check(
                        "ssh-compress",
                        o.compression,
                        tr!("Compress (for slow connections)"),
                        cx,
                        |o| o.compression = !o.compression,
                    ))
            }
            EditorTab::Security => {
                let policy = HostKeyPolicy::ALL.iter().copied().enumerate().fold(row(), |d, (i, p)| {
                    d.child(pick(("ssh-hostkey", i), p.label(), o.host_key == p, cx, move |o| {
                        o.host_key = p
                    }))
                });
                col.child(field(tr!("New host keys"), policy))
                    .child(hint(tr!("A key that has changed is always rejected, as in OpenSSH.")))
                    .child(check(
                        "ssh-idonly",
                        o.identities_only,
                        tr!("Only try the chosen private key (not every key in the agent)"),
                        cx,
                        |o| o.identities_only = !o.identities_only,
                    ))
                    .child(check(
                        "ssh-legacy",
                        o.legacy_algorithms,
                        tr!("Allow legacy algorithms (SHA-1, CBC)"),
                        cx,
                        |o| o.legacy_algorithms = !o.legacy_algorithms,
                    ))
                    .child(hint(tr!(
                        "Only for old servers that can't connect otherwise: they are less secure."
                    )))
            }
            EditorTab::Session => col
                .child(check(
                    "ssh-reconnect",
                    o.auto_reconnect,
                    tr!("Reconnect only if the connection drops"),
                    cx,
                    |o| o.auto_reconnect = !o.auto_reconnect,
                ))
                .child(field(
                    tr!("Terminal type (TERM)"),
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(self.term_chips(cx))
                        .child(self.term.clone()),
                ))
                .child(field(tr!("Remote environment variables"), self.env.clone()))
                .child(hint(tr!(
                    "The server only accepts them if its AcceptEnv allows it (LANG and LC_* almost always)."
                )))
                .child(hint(tr!(
                    "To open a program instead of the shell (htop, tmux attach…), type it in “Shell” under General."
                ))),
            EditorTab::Files => {
                use crate::sftp_panel::{OnExists, PARALLEL};
                let s = &o.sftp;
                let exists = OnExists::ALL.iter().copied().enumerate().fold(row(), |d, (i, e)| {
                    d.child(pick(("sftp-exists", i), e.label(), s.on_exists == e, cx, move |o| {
                        o.sftp.on_exists = e
                    }))
                });
                let parallel = PARALLEL.iter().copied().fold(row(), |d, p| {
                    d.child(pick(
                        ("sftp-par", p as usize),
                        p.to_string(),
                        s.parallel.max(1) == p,
                        cx,
                        move |o| o.sftp.parallel = p,
                    ))
                });
                col.child(field(tr!("Remote folder on open"), self.sftp_remote.clone()))
                    .child(field(
                        tr!("Downloads folder"),
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(div().flex_1().child(self.sftp_local.clone()))
                            .child(
                                crate::ui::btn("sftp-local-pick", tr!("Choose…"), crate::ui::ButtonKind::Secondary)
                                    .on_click(cx.listener(|ed, _, _, cx| {
                                        let input = ed.sftp_local.clone();
                                        ed.pick_folder_into(input, tr!("Downloads folder"), cx);
                                    })),
                            ),
                    ))
                    .child(check("sftp-hidden", s.show_hidden, tr!("Show hidden files"), cx, |o| {
                        o.sftp.show_hidden = !o.sftp.show_hidden
                    }))
                    .child(crate::ui::divider())
                    .child(field(tr!("If the file already exists"), exists))
                    .child(hint(tr!(
                        "“Ask” warns on upload and, on download, saves a copy with another name."
                    )))
                    .child(check(
                        "sftp-preserve",
                        s.preserve,
                        tr!("Keep the modification date and permissions"),
                        cx,
                        |o| o.sftp.preserve = !o.sftp.preserve,
                    ))
                    .child(field(tr!("Files at once when copying folders"), parallel))
            }
            _ => col,
        }
    }

    fn render_vnc_page(&self, tab: EditorTab, col: Div, cx: &mut Context<Self>) -> Div {
        use crate::rdp_client::ClipboardMode;
        use crate::vnc_client::{VncOptions, VncQuality};
        let t = theme();
        let o = &self.vnc;
        let row = || div().flex().flex_wrap().gap(px(6.));
        let hint = |text: &'static str| div().text_size(px(11.5)).text_color(to_hsla(t.muted)).child(text);
        fn pick(
            id: impl Into<ElementId>,
            label: impl Into<SharedString>,
            on: bool,
            cx: &mut Context<ProfileEditor>,
            f: impl Fn(&mut VncOptions) + 'static,
        ) -> Stateful<Div> {
            crate::ui::chip(id, label, on).on_click(cx.listener(move |ed, _, _, cx| {
                f(&mut ed.vnc);
                cx.notify();
            }))
        }
        fn check(
            id: &'static str,
            on: bool,
            label: &'static str,
            cx: &mut Context<ProfileEditor>,
            f: impl Fn(&mut VncOptions) + 'static,
        ) -> Stateful<Div> {
            checkbox(id, on, label).on_click(cx.listener(move |ed, _, _, cx| {
                f(&mut ed.vnc);
                cx.notify();
            }))
        }
        if tab == EditorTab::Display {
            let scale = row()
                .child(pick("vnc-fit", tr!("Fit the window"), !o.actual_size, cx, |o| {
                    o.actual_size = false
                }))
                .child(pick("vnc-real", tr!("Actual size"), o.actual_size, cx, |o| {
                    o.actual_size = true
                }));
            let quality = VncQuality::ALL.iter().copied().enumerate().fold(row(), |d, (i, q)| {
                d.child(pick(("vnc-quality", i), q.label(), o.quality == q, cx, move |o| {
                    o.quality = q
                }))
            });
            return col
                .child(field(tr!("Scale"), scale))
                .child(hint(tr!(
                    "At actual size, the image scrolls when the pointer nears an edge."
                )))
                .child(field(tr!("Quality"), quality))
                .child(check(
                    "vnc-cursor",
                    o.local_cursor,
                    tr!("Draw the pointer here (no lag)"),
                    cx,
                    |o| o.local_cursor = !o.local_cursor,
                ))
                .child(hint(tr!(
                    "Only with millions of colors and if the server can send the pointer shape."
                )));
        }
        let clip = ClipboardMode::ALL.iter().copied().enumerate().fold(row(), |d, (i, m)| {
            d.child(pick(("vnc-clip", i), m.label(), o.clipboard == m, cx, move |o| {
                o.clipboard = m
            }))
        });
        col.child(check(
            "vnc-view",
            o.view_only,
            tr!("View only (don't send keyboard or mouse)"),
            cx,
            |o| o.view_only = !o.view_only,
        ))
        .child(field(tr!("Clipboard"), clip))
        .child(hint(tr!(
            "Latin-1 text only, as VNC allows. What you copy on the Mac is sent when you click the desktop."
        )))
        .child(check(
            "vnc-cmd",
            o.cmd_as_ctrl,
            tr!("Send ⌘ as Ctrl (for a PC or Linux)"),
            cx,
            |o| o.cmd_as_ctrl = !o.cmd_as_ctrl,
        ))
        .child(check(
            "vnc-shared",
            o.shared,
            tr!("Share the session with other viewers"),
            cx,
            |o| o.shared = !o.shared,
        ))
        .child(hint(tr!(
            "If you turn it off, the server disconnects the other viewers."
        )))
        .child(check(
            "vnc-reconnect",
            o.auto_reconnect,
            tr!("Reconnect only if the connection drops"),
            cx,
            |o| o.auto_reconnect = !o.auto_reconnect,
        ))
    }

    fn render_telnet_page(&self, col: Div, cx: &mut Context<Self>) -> Div {
        use crate::telnet::{Enter, LocalEcho, TelnetOptions};
        let t = theme();
        let o = &self.telnet;
        let row = || div().flex().flex_wrap().gap(px(6.));
        let hint = |text: &'static str| div().text_size(px(11.5)).text_color(to_hsla(t.muted)).child(text);
        fn pick(
            id: impl Into<ElementId>,
            label: impl Into<SharedString>,
            on: bool,
            cx: &mut Context<ProfileEditor>,
            f: impl Fn(&mut TelnetOptions) + 'static,
        ) -> Stateful<Div> {
            crate::ui::chip(id, label, on).on_click(cx.listener(move |ed, _, _, cx| {
                f(&mut ed.telnet);
                cx.notify();
            }))
        }
        let enter = Enter::ALL.iter().copied().enumerate().fold(row(), |d, (i, e)| {
            d.child(pick(("tel-enter", i), e.label(), o.enter == e, cx, move |o| {
                o.enter = e
            }))
        });
        let echo = LocalEcho::ALL.iter().copied().enumerate().fold(row(), |d, (i, e)| {
            d.child(pick(("tel-echo", i), e.label(), o.local_echo == e, cx, move |o| {
                o.local_echo = e
            }))
        });
        col.child(field(tr!("Return sends"), enter))
            .child(hint(tr!(
                "Switch to CR+LF or LF if the device ignores Return or doubles lines."
            )))
            .child(field(tr!("Local echo"), echo))
            .child(field(
                tr!("Terminal type"),
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(self.term_chips(cx))
                    .child(self.term.clone()),
            ))
            .child(crate::ui::divider())
            .child(
                checkbox("tel-raw", o.raw, tr!("Raw mode (TCP without Telnet negotiation)")).on_click(cx.listener(
                    |ed, _, _, cx| {
                        ed.telnet.raw = !ed.telnet.raw;
                        cx.notify();
                    },
                )),
            )
            .child(hint(tr!(
                "For ports that aren't Telnet, like a terminal server's console."
            )))
            .child(
                checkbox(
                    "tel-reconnect",
                    o.auto_reconnect,
                    tr!("Reconnect only if the connection drops"),
                )
                .on_click(cx.listener(|ed, _, _, cx| {
                    ed.telnet.auto_reconnect = !ed.telnet.auto_reconnect;
                    cx.notify();
                })),
            )
    }

    fn render_startup_page(&self, col: Div, cx: &mut Context<Self>) -> Div {
        use crate::profiles::{LocalOptions, OnExit};
        let t = theme();
        let o = &self.local;
        let hint = |text: &'static str| div().text_size(px(11.5)).text_color(to_hsla(t.muted)).child(text);
        fn check(
            id: &'static str,
            on: bool,
            label: &'static str,
            cx: &mut Context<ProfileEditor>,
            f: impl Fn(&mut LocalOptions) + 'static,
        ) -> Stateful<Div> {
            checkbox(id, on, label).on_click(cx.listener(move |ed, _, _, cx| {
                f(&mut ed.local);
                cx.notify();
            }))
        }
        let on_exit =
            OnExit::ALL
                .iter()
                .copied()
                .enumerate()
                .fold(div().flex().flex_wrap().gap(px(6.)), |d, (i, e)| {
                    d.child(
                        crate::ui::chip(("local-exit", i), e.label(), o.on_exit == e).on_click(cx.listener(
                            move |ed, _, _, cx| {
                                ed.local.on_exit = e;
                                cx.notify();
                            },
                        )),
                    )
                });
        col.child(field(tr!("Command on open"), self.startup.clone()))
            .child(hint(tr!(
                "Typed into the shell as soon as it starts, as if you typed it."
            )))
            .child(check(
                "local-login",
                !o.no_login,
                tr!("Login shell (reads .zprofile, .bash_profile…)"),
                cx,
                |o| o.no_login = !o.no_login,
            ))
            .child(hint(tr!(
                "Only when there are no arguments: arguments are used as they are."
            )))
            .child(check(
                "local-inherit",
                o.inherit_cwd,
                tr!("Open in the current tab's folder"),
                cx,
                |o| o.inherit_cwd = !o.inherit_cwd,
            ))
            .child(crate::ui::divider())
            .child(field(tr!("When the shell exits"), on_exit))
            .child(hint(tr!(
                "Keeping it open lets you read the last message; Return or Esc closes it."
            )))
    }

    fn render_terminal_page(&self, col: Div, cx: &mut Context<Self>) -> Div {
        use crate::term_options::{Bell, FONT_SIZES, SCROLLBACKS, TermOptions};
        let t = theme();
        let o = &self.term_opts;
        let row = || div().flex().flex_wrap().gap(px(6.));
        let hint = |text: &'static str| div().text_size(px(11.5)).text_color(to_hsla(t.muted)).child(text);
        fn pick(
            id: impl Into<ElementId>,
            label: impl Into<SharedString>,
            on: bool,
            cx: &mut Context<ProfileEditor>,
            f: impl Fn(&mut TermOptions) + 'static,
        ) -> Stateful<Div> {
            crate::ui::chip(id, label, on).on_click(cx.listener(move |ed, _, _, cx| {
                f(&mut ed.term_opts);
                cx.notify();
            }))
        }
        fn check(
            id: &'static str,
            on: bool,
            label: &'static str,
            cx: &mut Context<ProfileEditor>,
            f: impl Fn(&mut TermOptions) + 'static,
        ) -> Stateful<Div> {
            checkbox(id, on, label).on_click(cx.listener(move |ed, _, _, cx| {
                f(&mut ed.term_opts);
                cx.notify();
            }))
        }
        let themes = crate::theme::THEMES.iter().enumerate().fold(
            row().child(pick("term-theme-app", tr!("The app's"), o.theme.is_empty(), cx, |o| {
                o.theme.clear()
            })),
            |d, (i, th)| {
                let name = th.name;
                d.child(pick(("term-theme", i), name, o.theme == name, cx, move |o| {
                    o.theme = name.to_string()
                }))
            },
        );
        let sizes = FONT_SIZES.iter().copied().enumerate().fold(row(), |d, (i, sz)| {
            let label = if sz == 0.0 {
                tr!("Default size").to_string()
            } else {
                format!("{sz}")
            };
            d.child(pick(("term-size", i), label, o.font_size == sz, cx, move |o| {
                o.font_size = sz
            }))
        });
        let scroll = SCROLLBACKS.iter().copied().enumerate().fold(row(), |d, (i, n)| {
            let label = if n == 0 {
                tr!("The app's").to_string()
            } else {
                tr!("{n} lines", n = n)
            };
            d.child(pick(("term-scroll", i), label, o.scrollback == n, cx, move |o| {
                o.scrollback = n
            }))
        });
        let bell = Bell::ALL.iter().copied().enumerate().fold(row(), |d, (i, b)| {
            d.child(pick(("term-bell", i), b.label(), o.bell == b, cx, move |o| o.bell = b))
        });
        col.child(field(tr!("Theme"), themes))
            .child(hint(tr!(
                "A different theme helps tell production from testing at a glance."
            )))
            .child(field(tr!("Font"), self.font.clone()))
            .child(field(tr!("Font size"), sizes))
            .child(crate::ui::divider())
            .child(field(tr!("Highlighted words"), self.words.clone()))
            .child(hint(tr!("Comma-separated; case doesn't matter.")))
            .child(field(tr!("Bell"), bell))
            .child(field(tr!("Scrollback"), scroll))
            .child(check(
                "term-bs",
                o.backspace_ctrl_h,
                tr!("Backspace sends ^H (for old systems)"),
                cx,
                |o| o.backspace_ctrl_h = !o.backspace_ctrl_h,
            ))
            .child(crate::ui::divider())
            .child(check(
                "term-log",
                o.log,
                tr!("Save the session to a text file"),
                cx,
                |o| o.log = !o.log,
            ))
            .when(o.log, |d| {
                d.child(field(
                    tr!("Log folder"),
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(div().flex_1().child(self.log_dir.clone()))
                        .child(
                            crate::ui::btn("term-log-pick", tr!("Choose…"), crate::ui::ButtonKind::Secondary).on_click(
                                cx.listener(|ed, _, _, cx| {
                                    let input = ed.log_dir.clone();
                                    ed.pick_folder_into(input, tr!("Log folder"), cx);
                                }),
                            ),
                        ),
                ))
                .child(hint(tr!(
                    "One file per tab, with the name and time, without colors or codes."
                )))
            })
    }

    /// Everything except the General page.
    fn render_tab_page(&self, tab: EditorTab, cx: &mut Context<Self>) -> Div {
        let col = div().flex().flex_col().gap(px(12.));
        match tab {
            EditorTab::General => self.render_kind_fields(cx),
            EditorTab::Network => self.render_ssh_page(
                tab,
                col.child(field(tr!("Jump through (ProxyJump)"), self.jump.clone()))
                    .child(field(tr!("Connect through"), self.render_proxy(cx)))
                    .child(crate::ui::divider()),
                cx,
            ),
            EditorTab::Security | EditorTab::Session | EditorTab::Files => self.render_ssh_page(tab, col, cx),
            EditorTab::Text if self.kind == KindTag::Telnet => self.render_telnet_page(col, cx),
            EditorTab::Forwards => col
                .child(field(tr!("Port forwarding"), self.render_forwards(cx)))
                .child(
                    div()
                        .flex()
                        .gap(px(18.))
                        .child(
                            checkbox("agent", self.agent_forward, tr!("Forward the SSH agent")).on_click(cx.listener(
                                |ed, _, _, cx| {
                                    ed.agent_forward = !ed.agent_forward;
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            checkbox("x11", self.x11, tr!("Forward X11 (XQuartz)")).on_click(cx.listener(
                                |ed, _, _, cx| {
                                    ed.x11 = !ed.x11;
                                    cx.notify();
                                },
                            )),
                        ),
                ),
            EditorTab::Login => col.child(field(tr!("Login script"), self.render_script(cx))),
            EditorTab::Startup => self.render_startup_page(col, cx),
            EditorTab::Terminal => self.render_terminal_page(col, cx),
            EditorTab::Port | EditorTab::Text => self.render_serial_page(tab, col, cx),
            EditorTab::Display | EditorTab::Control if self.kind == KindTag::Vnc => self.render_vnc_page(tab, col, cx),
            EditorTab::Control => col,
            EditorTab::Display | EditorTab::Devices | EditorTab::Experience | EditorTab::Input => {
                self.render_rdp_page(tab, col, cx)
            }
        }
    }

    /// How many settings on a page differ from the defaults, for its tab label.
    fn tab_count(&self, tab: EditorTab, cx: &App) -> usize {
        let d = crate::rdp_client::RdpOptions::default();
        let o = &self.rdp;
        let n = |b: bool| usize::from(b);
        match tab {
            EditorTab::General => 0,
            EditorTab::Text if self.kind == KindTag::Telnet => {
                let d = crate::telnet::TelnetOptions::default();
                let o = &self.telnet;
                n(o.enter != d.enter)
                    + n(o.local_echo != d.local_echo)
                    + n(!self.term.read(cx).text().trim().is_empty())
                    + n(o.raw != d.raw)
                    + n(o.auto_reconnect != d.auto_reconnect)
            }
            EditorTab::Display | EditorTab::Control if self.kind == KindTag::Vnc => {
                let d = crate::vnc_client::VncOptions::default();
                let o = &self.vnc;
                if tab == EditorTab::Display {
                    n(o.actual_size != d.actual_size) + n(o.quality != d.quality) + n(o.local_cursor != d.local_cursor)
                } else {
                    n(o.view_only != d.view_only)
                        + n(o.clipboard != d.clipboard)
                        + n(o.cmd_as_ctrl != d.cmd_as_ctrl)
                        + n(o.shared != d.shared)
                        + n(o.auto_reconnect != d.auto_reconnect)
                }
            }
            EditorTab::Security => {
                let d = crate::ssh::SshOptions::default();
                let o = &self.ssh;
                n(o.host_key != d.host_key)
                    + n(o.identities_only != d.identities_only)
                    + n(o.legacy_algorithms != d.legacy_algorithms)
            }
            EditorTab::Files => {
                let d = crate::sftp_panel::SftpOptions::default();
                let o = &self.ssh.sftp;
                n(!self.sftp_remote.read(cx).text().trim().is_empty())
                    + n(!self.sftp_local.read(cx).text().trim().is_empty())
                    + n(o.show_hidden != d.show_hidden)
                    + n(o.on_exists != d.on_exists)
                    + n(o.preserve != d.preserve)
                    + n(o.parallel != d.parallel)
            }
            EditorTab::Session => {
                n(self.ssh.auto_reconnect)
                    + n(!self.term.read(cx).text().trim().is_empty())
                    + n(!self.env.read(cx).text().trim().is_empty())
            }
            EditorTab::Port | EditorTab::Text => {
                let d = crate::serial::SerialOptions::default();
                let s = &self.serial;
                if tab == EditorTab::Port {
                    n(s.data_bits != d.data_bits)
                        + n(s.parity != d.parity)
                        + n(s.stop_bits != d.stop_bits)
                        + n(s.flow != d.flow)
                        + n(s.dtr != d.dtr)
                        + n(s.rts != d.rts)
                        + n(s.auto_reopen != d.auto_reopen)
                } else {
                    n(s.send_newline != d.send_newline)
                        + n(s.lf_is_newline != d.lf_is_newline)
                        + n(s.local_echo != d.local_echo)
                        + n(s.char_delay_ms != d.char_delay_ms)
                        + n(s.line_delay_ms != d.line_delay_ms)
                        + n(s.hex_view != d.hex_view)
                        + n(s.timestamps != d.timestamps)
                }
            }
            EditorTab::Network => {
                let d = crate::ssh::SshOptions::default();
                let o = &self.ssh;
                n(!self.jump.read(cx).text().trim().is_empty())
                    + n(self.proxy_kind != ProxyKind::None)
                    + n(o.keepalive_secs != d.keepalive_secs)
                    + n(o.connect_timeout_secs != d.connect_timeout_secs)
                    + n(o.compression != d.compression)
            }
            EditorTab::Forwards => self.forwards.len() + n(self.agent_forward) + n(self.x11),
            EditorTab::Login => self.script.len(),
            EditorTab::Startup => {
                let d = crate::profiles::LocalOptions::default();
                let o = &self.local;
                n(!self.startup.read(cx).text().trim().is_empty())
                    + n(o.no_login != d.no_login)
                    + n(o.on_exit != d.on_exit)
                    + n(o.inherit_cwd != d.inherit_cwd)
            }
            EditorTab::Terminal => {
                let d = crate::term_options::TermOptions::default();
                let o = &self.term_opts;
                n(o.theme != d.theme)
                    + n(!self.font.read(cx).text().trim().is_empty())
                    + n(o.font_size != d.font_size)
                    + n(o.scrollback != d.scrollback)
                    + n(o.log != d.log)
                    + n(o.backspace_ctrl_h != d.backspace_ctrl_h)
                    + n(!self.words.read(cx).text().trim().is_empty())
                    + n(o.bell != d.bell)
            }
            EditorTab::Control => 0,
            EditorTab::Display => {
                n(o.width != d.width || o.height != d.height || self.rdp_custom)
                    + n(o.follow_resize != d.follow_resize)
                    + n(o.retina != d.retina)
                    + n(o.scale != d.scale)
                    + n(o.color_depth != d.color_depth)
            }
            EditorTab::Devices => {
                n(o.clipboard != d.clipboard)
                    + n(o.audio != d.audio)
                    + n(o.microphone != d.microphone)
                    + n(!self.rdp_folder.read(cx).text().trim().is_empty())
                    + n(o.printer != d.printer)
            }
            EditorTab::Experience => {
                n(o.speed != d.speed)
                    + n(o.wallpaper != d.wallpaper)
                    + n(o.font_smoothing != d.font_smoothing)
                    + n(o.composition != d.composition)
                    + n(o.menu_animations != d.menu_animations)
                    + n(o.window_drag != d.window_drag)
                    + n(o.themes != d.themes)
                    + n(o.cursor_shadow != d.cursor_shadow)
                    + n(o.compression != d.compression)
            }
            EditorTab::Input => {
                n(o.keyboard_layout != d.keyboard_layout)
                    + n(o.swap_mouse_buttons != d.swap_mouse_buttons)
                    + n(o.auto_reconnect != d.auto_reconnect)
            }
        }
    }

    fn render_kind_fields(&self, cx: &mut Context<Self>) -> Div {
        let t = theme();
        let col = div().flex().flex_col().gap(px(12.));
        match self.kind {
            KindTag::Local => {
                let cur_shell = self.shell.read(cx).text().trim().to_string();
                let mut shell_chips = div().flex().flex_wrap().gap(px(6.)).child(
                    crate::ui::chip("shell-default", tr!("Default"), cur_shell.is_empty()).on_click(cx.listener(
                        |ed, _, _, cx| {
                            ed.shell.update(cx, |i, cx| {
                                i.set_text("");
                                cx.notify();
                            });
                            cx.notify();
                        },
                    )),
                );
                for (i, path) in self.shells.iter().enumerate() {
                    let label = shell_chip_label(path, &self.shells);
                    let short = shell_short_name(path);
                    let path_c = path.clone();
                    shell_chips =
                        shell_chips.child(crate::ui::chip(("shell-opt", i), label, cur_shell == *path).on_click(
                            cx.listener(move |ed, _, _, cx| {
                                ed.shell.update(cx, |inp, cx| {
                                    inp.set_text(path_c.clone());
                                    cx.notify();
                                });
                                let cur_name = ed.name.read(cx).text().trim().to_string();
                                let auto_name = cur_name.is_empty()
                                    || cur_name == tr!("Local terminal")
                                    || ed.shells.iter().any(|s| shell_short_name(s) == cur_name);
                                if auto_name {
                                    ed.name.update(cx, |inp, cx| {
                                        inp.set_text(short.clone());
                                        cx.notify();
                                    });
                                }
                                cx.notify();
                            }),
                        ));
                }
                col.child(field(
                    "Shell",
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(self.shell.clone())
                        .child(shell_chips),
                ))
                .child(field(
                    tr!("Starting folder"),
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(div().flex_1().child(self.cwd.clone()))
                        .child(
                            crate::ui::btn("pick-cwd", tr!("Choose…"), crate::ui::ButtonKind::Secondary)
                                .on_click(cx.listener(|ed, _, _, cx| ed.pick_cwd(cx))),
                        ),
                ))
                .child(field(tr!("Arguments"), self.args.clone()))
                .child(field(tr!("Environment variables"), self.env.clone()))
            }
            KindTag::Ssh => {
                let auth_row = AuthMethod::ALL
                    .iter()
                    .fold(div().flex().flex_wrap().gap(px(6.)), |d, &m| {
                        d.child(
                            crate::ui::chip(
                                SharedString::from(format!("auth-{}", m.label())),
                                m.label(),
                                self.auth == m,
                            )
                            .on_click(cx.listener(move |ed, _, _, cx| {
                                ed.auth = m;
                                cx.notify();
                            })),
                        )
                    });
                let show_key = matches!(self.auth, AuthMethod::Auto | AuthMethod::Key);
                let show_pw = matches!(self.auth, AuthMethod::Auto | AuthMethod::Password);
                let cur_ssh_shell = self.ssh_shell.read(cx).text().trim().to_string();
                let mut ssh_shell_chips = div().flex().flex_wrap().gap(px(6.)).child(
                    crate::ui::chip("ssh-sh-default", tr!("Default"), cur_ssh_shell.is_empty()).on_click(cx.listener(
                        |ed, _, _, cx| {
                            ed.ssh_shell.update(cx, |i, cx| {
                                i.set_text("");
                                cx.notify();
                            });
                            cx.notify();
                        },
                    )),
                );
                for sh in ["zsh", "bash", "sh", "fish"] {
                    ssh_shell_chips = ssh_shell_chips.child(
                        crate::ui::chip(SharedString::from(format!("ssh-sh-{sh}")), sh, cur_ssh_shell == sh).on_click(
                            cx.listener(move |ed, _, _, cx| {
                                ed.ssh_shell.update(cx, |i, cx| {
                                    i.set_text(sh);
                                    cx.notify();
                                });
                                cx.notify();
                            }),
                        ),
                    );
                }
                col.child(field("Host", self.host.clone()))
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .child(div().w(px(96.)).child(field(tr!("Port"), self.port.clone())))
                            .child(div().flex_1().child(field(tr!("User"), self.user.clone()))),
                    )
                    .child(field(
                        "Shell",
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(ssh_shell_chips)
                            .child(self.ssh_shell.clone()),
                    ))
                    .child(field(tr!("Authentication"), auth_row))
                    .when(show_key, |d| {
                        d.child(field(
                            tr!("Private key"),
                            div()
                                .flex()
                                .gap(px(6.))
                                .child(div().flex_1().child(self.identity.clone()))
                                .child(
                                    crate::ui::btn("pick-key", tr!("Choose…"), crate::ui::ButtonKind::Secondary)
                                        .on_click(cx.listener(|ed, _, _, cx| ed.pick_key(cx))),
                                ),
                        ))
                    })
                    .when(show_pw, |d| {
                        d.child(
                            checkbox(
                                "save-pw",
                                self.save_password,
                                tr!("Save the password in the macOS Keychain"),
                            )
                            .on_click(cx.listener(|ed, _, _, cx| {
                                ed.save_password = !ed.save_password;
                                cx.notify();
                            })),
                        )
                    })
            }
            KindTag::Vnc | KindTag::Rdp => {
                let rdp = self.kind == KindTag::Rdp;
                let user_label = if rdp {
                    tr!("User")
                } else {
                    tr!("macOS user (empty = VNC password)")
                };
                col.child(field("Host", self.host.clone()))
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .child(div().w(px(90.)).child(field(tr!("Port"), self.port.clone())))
                            .child(div().flex_1().child(field(user_label, self.user.clone()))),
                    )
                    .when(rdp, |d| d.child(field(tr!("Domain"), self.domain.clone())))
                    .child(
                        checkbox(
                            "save-pw-remote",
                            self.save_password,
                            tr!("Save the password in the macOS Keychain"),
                        )
                        .on_click(cx.listener(|ed, _, _, cx| {
                            ed.save_password = !ed.save_password;
                            cx.notify();
                        })),
                    )
                    .child(div().text_size(px(11.5)).text_color(to_hsla(t.muted)).child(if rdp {
                        tr!("Resolution, clipboard, sound and more in the tabs above.")
                    } else {
                        tr!("For another Mac: turn on “Screen Sharing” and enter your macOS user.")
                    }))
            }
            KindTag::Telnet => col
                .child(field("Host", self.host.clone()))
                .child(div().w(px(120.)).child(field(tr!("Port"), self.port.clone()))),
            KindTag::Serial => {
                let devs =
                    self.devices
                        .iter()
                        .enumerate()
                        .fold(div().flex().flex_wrap().gap(px(6.)), |d, (i, dev)| {
                            let dev = dev.clone();
                            let input = self.device.clone();
                            d.child(
                                crate::ui::chip(("dev", i), dev.trim_start_matches("/dev/").to_string(), false)
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        input.update(cx, |i, cx| {
                                            i.set_text(dev.clone());
                                            cx.notify();
                                        })
                                    })),
                            )
                        });
                let bauds = BAUDS.iter().fold(div().flex().flex_wrap().gap(px(6.)), |d, &b| {
                    let input = self.baud.clone();
                    let current = self.baud.read(cx).text() == b.to_string()
                        || (self.baud.read(cx).text().is_empty() && b == 115_200);
                    d.child(
                        crate::ui::chip(("baud", b as usize), b.to_string(), current).on_click(cx.listener(
                            move |_, _, _, cx| {
                                input.update(cx, |i, cx| {
                                    i.set_text(b.to_string());
                                    cx.notify();
                                })
                            },
                        )),
                    )
                });
                col.child(field(tr!("Device"), self.device.clone()))
                    .when(!self.devices.is_empty(), |d| d.child(devs))
                    .when(self.devices.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(to_hsla(t.muted))
                                .child(tr!("No serial port found.")),
                        )
                    })
                    .child(field(tr!("Baud rate"), self.baud.clone()))
                    .child(bauds)
            }
        }
    }
}

impl Focusable for ProfileEditor {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ProfileEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        // Behind a gateway only remote connections make sense.
        let through_gateway = self.through_gateway();
        let kinds = KindTag::ALL
            .iter()
            .filter(|k| k.uses_gateway() || !through_gateway || self.kind == **k)
            .fold(div().flex().flex_wrap().gap(px(6.)), |d, &k| {
                d.child(
                    crate::ui::chip(
                        SharedString::from(format!("kind-{}", k.label())),
                        k.label(),
                        self.kind == k,
                    )
                    .on_click(cx.listener(move |ed, _, _, cx| {
                        ed.kind = k;
                        ed.error = None;
                        ed.tab = EditorTab::General;
                        ed.update_port_placeholder(cx);
                        cx.notify();
                    })),
                )
            });

        let containers = self.containers();
        let folder_field = folder_selector_control(
            "prof-folder-picker",
            self.group.as_deref(),
            &containers,
            |ed, window, cx| {
                ed.folder_picker = Some(FolderPicker::new(ed.group.clone()));
                window.focus(&ed.focus);
                cx.notify();
            },
            |ed, cx| {
                ed.group = None;
                cx.notify();
            },
            cx,
        );

        let mut colors = div().flex().items_center().gap(px(8.)).child(
            div()
                .id("color-none")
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
                .on_click(cx.listener(|ed, _, _, cx| {
                    ed.color = None;
                    cx.notify();
                })),
        );
        for c in COLORS {
            let on = self.color.as_deref() == Some(c);
            colors = colors.child(
                div()
                    .id(SharedString::from(format!("color-{c}")))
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
                    .on_click(cx.listener(move |ed, _, _, cx| {
                        ed.color = Some(c.to_string());
                        cx.notify();
                    })),
            );
        }

        // Tabs for the pages this protocol needs; a count shows on pages with changes.
        let tabs = EditorTab::for_kind(self.kind);
        let tab = if tabs.contains(&self.tab) {
            self.tab
        } else {
            EditorTab::General
        };
        let tab_bar = (tabs.len() > 1).then(|| {
            tabs.iter().copied().fold(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .p(px(3.))
                    .rounded(px(8.))
                    .bg(to_hsla(t.background))
                    .border_1()
                    .border_color(crate::theme::hairline(t)),
                |d, tb| {
                    let count = self.tab_count(tb, cx);
                    let label = if count > 0 {
                        format!("{} ({count})", tb.label())
                    } else {
                        tb.label().to_string()
                    };
                    d.child(
                        crate::ui::chip(("editor-tab", tb as usize), label, tb == tab)
                            .h(px(24.))
                            .px(px(8.))
                            .on_click(cx.listener(move |ed, _, _, cx| {
                                ed.tab = tb;
                                // The error belongs to the page it pointed at.
                                ed.error = None;
                                cx.notify();
                            })),
                    )
                },
            )
        });

        let footer = crate::ui::sheet_footer()
            .when(self.existing, |d| {
                d.child(
                    crate::ui::btn("delete", tr!("Delete…"), crate::ui::ButtonKind::Danger)
                        .on_click(cx.listener(|ed, _, window, cx| ed.delete(window, cx))),
                )
                .child(
                    crate::ui::btn("duplicate", tr!("Duplicate"), crate::ui::ButtonKind::Ghost)
                        .on_click(cx.listener(|ed, _, window, cx| ed.duplicate(window, cx))),
                )
            })
            .child(div().flex_1())
            .child(
                crate::ui::btn("cancel", tr!("Cancel"), crate::ui::ButtonKind::Ghost)
                    .on_click(cx.listener(|ed, _, window, cx| ed.request_close(window, cx))),
            )
            .child(
                crate::ui::btn("save", tr!("Save"), crate::ui::ButtonKind::Secondary)
                    .on_click(cx.listener(|ed, _, window, cx| ed.save(false, window, cx))),
            )
            .child(
                crate::ui::btn(
                    "save-connect",
                    if self.kind == KindTag::Local {
                        tr!("Open")
                    } else {
                        tr!("Connect")
                    },
                    crate::ui::ButtonKind::Primary,
                )
                .on_click(cx.listener(|ed, _, window, cx| ed.save(true, window, cx))),
            );

        let picker_overlay = self.folder_picker.as_ref().map(|picker| {
            render_folder_picker(
                tr!("Choose folder"),
                &containers,
                None,
                picker,
                |ed: &mut ProfileEditor| &mut ed.folder_picker,
                |ed: &mut ProfileEditor, chosen| ed.group = chosen,
                cx,
            )
        });

        // Wide enough for the eight SSH pages in one row, and as tall on every
        // page, so the tabs don't move under the pointer when changing page.
        let main_dialog = crate::ui::sheet_frame(620.)
            .id("profile-editor")
            .h(px(620.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|ed, ev: &KeyDownEvent, window, cx| {
                if ed.folder_picker.is_some() {
                    if ev.keystroke.key == "escape" {
                        ed.folder_picker = None;
                        cx.stop_propagation();
                        cx.notify();
                    } else if ev.keystroke.key == "enter" {
                        if let Some(p) = ed.folder_picker.take() {
                            ed.group = p.selected;
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }
                    return;
                }
                if ev.keystroke.key == "escape" {
                    ed.request_close(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .px(px(18.))
                    .pt(px(16.))
                    .pb(px(12.))
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(10.))
                    .border_b_1()
                    .border_color(crate::theme::hairline(t))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if self.existing {
                                tr!("Edit connection")
                            } else {
                                tr!("New connection")
                            }),
                    )
                    // Protocol first; its pages go in their own band below.
                    .child(div().w_full().child(field(tr!("Protocol"), kinds))),
            )
            .when_some(tab_bar, |d, bar| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(18.))
                        .py(px(8.))
                        .border_b_1()
                        .border_color(crate::theme::hairline(t))
                        .bg(to_hsla(t.background).opacity(0.35))
                        .child(bar),
                )
            })
            .child(
                div()
                    // Keyed by page, so a change of page starts at the top.
                    .id(("editor-body", (self.kind as usize) * 32 + tab as usize))
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .p(px(18.))
                    .overflow_y_scroll()
                    .when(tab == EditorTab::General, |d| {
                        d.child(field(tr!("Name"), self.name.clone()))
                            .child(field(tr!("Location"), folder_field))
                            .child(field(tr!("Color"), colors))
                            .child(crate::ui::divider())
                    })
                    .child(self.render_tab_page(tab, cx)),
            )
            .when_some(self.error.clone(), |d, e| d.child(crate::ui::error_bar(e)))
            .child(footer);

        div()
            .size_full()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .child(main_dialog)
            .children(picker_overlay)
    }
}

// ---- folder dialog ------------------------------------------------------------------

pub struct GroupDialog {
    workspace: WeakEntity<Workspace>,
    /// Some(id) when editing an existing folder.
    id: Option<String>,
    parent: Option<String>,
    /// Folders and gateways it can hang from.
    containers: Vec<Group>,
    folder_picker: Option<FolderPicker>,
    name: Entity<TextInput>,
    error: Option<String>,
    focus: FocusHandle,
    _sub: Subscription,
}

impl GroupDialog {
    pub fn new(
        workspace: WeakEntity<Workspace>,
        existing: Option<Group>,
        default_parent: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let store = Store::load().unwrap_or_default();
        let text = existing.as_ref().map(|g| g.name.clone()).unwrap_or_default();
        let parent = existing.as_ref().map(|g| g.parent.clone()).unwrap_or(default_parent);
        let id = existing.map(|g| g.id);
        let name = cx.new(|cx| TextInput::new(tr!("Production, Europe, Customers…"), cx).with_text(text));
        let sub = cx.subscribe_in(&name, window, |d, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Submit => {
                if let Some(p) = d.folder_picker.take() {
                    d.parent = p.selected;
                    cx.notify();
                } else {
                    d.save(window, cx);
                }
            }
            InputEvent::Cancel => {
                if d.folder_picker.take().is_some() {
                    cx.notify();
                } else {
                    close_modal(&d.workspace, window, cx);
                }
            }
            InputEvent::Changed if d.error.take().is_some() => cx.notify(),
            _ => {}
        });
        name.read(cx).focus(window);
        Self {
            workspace,
            id,
            parent,
            containers: store.containers(),
            folder_picker: None,
            name,
            error: None,
            focus: cx.focus_handle(),
            _sub: sub,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim().to_string();
        if name.is_empty() {
            self.error = Some(tr!("Enter a name for the folder.").into());
            cx.notify();
            return;
        }
        let id = self.id.clone();
        let parent = self.parent.clone();
        let res = Store::load().and_then(|mut s| {
            let valid_parent = parent.filter(|pid| s.container_exists(pid));
            if s.groups
                .iter()
                .any(|g| g.name == name && g.parent == valid_parent && Some(&g.id) != id.as_ref())
            {
                return Err(tr!("There is already a folder “{name}” here.", name = name));
            }
            match &id {
                Some(id) => {
                    if let Some(g) = s.groups.iter_mut().find(|g| &g.id == id) {
                        g.name = name.clone();
                    }
                    // Guards against cycles and local shells behind a gateway.
                    s.move_folder(id, valid_parent)?;
                }
                None => {
                    s.create_folder(&name, valid_parent);
                }
            }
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

impl Render for GroupDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        let title = if self.id.is_some() {
            tr!("Edit folder")
        } else if self.parent.is_some() {
            tr!("New subfolder")
        } else {
            tr!("New folder")
        };

        let location_field = folder_selector_control(
            "grp-parent-picker",
            self.parent.as_deref(),
            &self.containers,
            |d, window, cx| {
                d.folder_picker = Some(FolderPicker::new(d.parent.clone()));
                window.focus(&d.focus);
                cx.notify();
            },
            |d, cx| {
                d.parent = None;
                cx.notify();
            },
            cx,
        );
        let picker_overlay = self.folder_picker.as_ref().map(|picker| {
            render_folder_picker(
                tr!("Choose location"),
                &self.containers,
                self.id.as_deref(),
                picker,
                |d: &mut GroupDialog| &mut d.folder_picker,
                |d: &mut GroupDialog, chosen| d.parent = chosen,
                cx,
            )
        });

        let main_dialog = crate::ui::sheet_frame(440.)
            .id("group-dialog")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|d, ev: &KeyDownEvent, window, cx| {
                if d.folder_picker.is_some() {
                    if ev.keystroke.key == "escape" {
                        d.folder_picker = None;
                        cx.stop_propagation();
                        cx.notify();
                    } else if ev.keystroke.key == "enter" {
                        if let Some(p) = d.folder_picker.take() {
                            d.parent = p.selected;
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }
                    return;
                }
                if ev.keystroke.key == "escape" {
                    close_modal(&d.workspace, window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex_none()
                    .px(px(18.))
                    .pt(px(16.))
                    .pb(px(12.))
                    .border_b_1()
                    .border_color(crate::theme::hairline(t))
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .id("group-dialog-body")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(18.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(field(tr!("Name"), self.name.clone()))
                    .child(field(tr!("Location"), location_field)),
            )
            .when_some(self.error.clone(), |d, e| d.child(crate::ui::error_bar(e)))
            .child(
                crate::ui::sheet_footer()
                    .child(div().flex_1())
                    .child(
                        crate::ui::btn("g-cancel", tr!("Cancel"), crate::ui::ButtonKind::Ghost)
                            .on_click(cx.listener(|d, _, window, cx| close_modal(&d.workspace, window, cx))),
                    )
                    .child(
                        crate::ui::btn("g-save", tr!("Save"), crate::ui::ButtonKind::Primary)
                            .on_click(cx.listener(|d, _, window, cx| d.save(window, cx))),
                    ),
            );

        div()
            .size_full()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .child(main_dialog)
            .children(picker_overlay)
    }
}

/// Split a line into words like a shell would: whitespace separates, single
/// and double quotes group, and a backslash takes the next character as is.
/// "A=1 B='dos tres'" into a map.
fn parse_env(line: &str) -> Result<BTreeMap<String, String>, String> {
    let mut env = BTreeMap::new();
    for pair in split_words(line)? {
        let (k, v) = pair
            .split_once('=')
            .ok_or_else(|| tr!("Variable without “=”: “{pair}”", pair = pair))?;
        env.insert(k.to_string(), v.to_string());
    }
    Ok(env)
}

fn split_words(line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut started = false;
    let mut quote: Option<char> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') => match chars.next() {
                Some(n @ ('"' | '\\')) => word.push(n),
                Some(n) => {
                    word.push('\\');
                    word.push(n);
                }
                None => word.push('\\'),
            },
            (Some(_), c) => word.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                started = true;
            }
            (None, '\\') => {
                word.push(chars.next().unwrap_or('\\'));
                started = true;
            }
            (None, c) if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            (None, c) => {
                word.push(c);
                started = true;
            }
        }
    }
    if quote.is_some() {
        return Err(tr!("Missing closing quote").into());
    }
    if started {
        words.push(word);
    }
    Ok(words)
}

/// The inverse of `split_words` for one word.
fn quote_word(word: &str) -> String {
    let plain = !word.is_empty()
        && !word
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '\'' | '"' | '\\'));
    if plain {
        word.to_string()
    } else if !word.contains('\'') {
        format!("'{word}'")
    } else {
        format!("\"{}\"", word.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

#[cfg(test)]
mod word_tests {
    use super::{quote_word, split_words};

    #[test]
    fn quoting_round_trips() {
        assert_eq!(split_words("-l  -c 'echo hola'").unwrap(), ["-l", "-c", "echo hola"]);
        assert_eq!(split_words(r#"A="x y" B=z\ w ''"#).unwrap(), ["A=x y", "B=z w", ""]);
        assert!(split_words("'sin cerrar").is_err());
        for w in ["simple", "con espacio", "it's", r#"both ' and ""#, "", r"back\slash"] {
            assert_eq!(split_words(&quote_word(w)).unwrap(), [w], "{w:?}");
        }
    }
}
