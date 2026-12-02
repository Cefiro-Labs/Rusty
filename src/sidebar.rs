//! Connection sidebar with nested folder tree, drag-and-drop organization,
//! `~/.ssh/config` import, fuzzy search, and quick connect.

use std::collections::HashSet;

use alacritty_terminal::vte::ansi::Rgb;
use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::profiles::{Group, KindTag, Launch, Profile, ProfileKind, Store, new_id};
use crate::ssh::{AuthMethod, SshTarget};
use crate::ssh_config::SshConfig;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{color_by_name, hairline, hairline_strong, kind_color, surface_elevated, theme, to_hsla};
use crate::workspace::Workspace;

pub const SIDEBAR_W: f32 = 268.0;

const UNGROUPED: &str = "_none";
const SSH_CONFIG: &str = "_ssh_config";

#[derive(Clone)]
struct Item {
    name: String,
    subtitle: String,
    group: String,
    folder_path: String,
    color: Rgb,
    kind: KindTag,
    /// Saved profile, or None for a ~/.ssh/config host.
    profile: Option<Profile>,
    launch: Launch,
}

#[derive(Clone)]
enum DraggedNode {
    Profile { id: String, label: String },
    Folder { id: String, label: String },
}

impl Render for DraggedNode {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        let (icon_name, label) = match self {
            DraggedNode::Profile { label, .. } => ("server", label.clone()),
            DraggedNode::Folder { label, .. } => ("folder", label.clone()),
        };
        div()
            .px(px(10.))
            .py(px(6.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(8.))
            .bg(surface_elevated(t))
            .border_1()
            .border_color(to_hsla(t.accent).opacity(0.6))
            .shadow_md()
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(to_hsla(t.foreground))
            .font_family(".SystemUIFont")
            .child(crate::ui::icon(icon_name, 13., to_hsla(t.accent)))
            .child(label)
    }
}

pub struct Sidebar {
    workspace: WeakEntity<Workspace>,
    groups: Vec<Group>,
    items: Vec<Item>,
    error: Option<String>,
    search: Entity<TextInput>,
    query: String,
    selected: usize,
    collapsed: HashSet<String>,
    _sub: Subscription,
}

/// Subsequence match; lower score is better. None = no match.
fn fuzzy(query: &str, text: &str) -> Option<usize> {
    if query.is_empty() {
        return Some(0);
    }
    let text = text.to_lowercase();
    let mut score = 0;
    let mut last = 0;
    let mut chars = text.char_indices();
    for q in query.to_lowercase().chars() {
        loop {
            let (i, c) = chars.next()?;
            if c == q {
                score += i - last;
                last = i;
                break;
            }
        }
    }
    Some(score)
}

fn icon_button(id: impl Into<ElementId>, icon_name: &'static str) -> Stateful<Div> {
    crate::ui::icon_btn(id, icon_name, 22., false)
}

impl Sidebar {
    pub fn new(workspace: WeakEntity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("Buscar o user@host…", cx));
        let sub = cx.subscribe_in(&search, window, |sb, input, ev: &InputEvent, window, cx| {
            match ev {
                InputEvent::Changed => {
                    sb.query = input.read(cx).text().to_string();
                    sb.selected = 0;
                }
                InputEvent::Up => {
                    if !sb.query.is_empty() {
                        sb.selected = sb.selected.saturating_sub(1);
                    }
                }
                InputEvent::Down => {
                    if !sb.query.is_empty() {
                        sb.selected = (sb.selected + 1).min(sb.visible().len().saturating_sub(1));
                    }
                }
                InputEvent::Submit => sb.submit(window, cx),
                InputEvent::Cancel => {
                    sb.clear_search(cx);
                    if let Some(ws) = sb.workspace.upgrade() {
                        ws.update(cx, |ws, cx| ws.focus_active(window, cx));
                    }
                }
            }
            cx.notify();
        });
        let mut s = Self {
            workspace,
            groups: Vec::new(),
            items: Vec::new(),
            error: None,
            search,
            query: String::new(),
            selected: 0,
            collapsed: HashSet::new(),
            _sub: sub,
        };
        s.reload();
        s
    }

    pub fn reload(&mut self) {
        let ssh = SshConfig::load_default();
        let mut items = Vec::new();
        match Store::load() {
            Ok(store) => {
                self.error = None;
                self.groups = store.groups.clone();
                for p in &store.profiles {
                    let valid_folder = p
                        .group
                        .clone()
                        .filter(|g| store.groups.iter().any(|x| &x.id == g));
                    let folder_path = valid_folder
                        .as_deref()
                        .map(|fid| store.folder_path(fid))
                        .unwrap_or_default();
                    let group = valid_folder.unwrap_or_else(|| UNGROUPED.into());
                    items.push(Item {
                        name: p.name.clone(),
                        subtitle: p.subtitle(),
                        group,
                        folder_path,
                        color: p
                            .color
                            .as_deref()
                            .map(color_by_name)
                            .unwrap_or_else(|| kind_color(p.kind.tag())),
                        kind: p.kind.tag(),
                        launch: p.launch(&ssh),
                        profile: Some(p.clone()),
                    });
                }
            }
            Err(e) => self.error = Some(e),
        }
        for alias in ssh.hosts() {
            let t = SshTarget::resolve(&alias, &ssh);
            items.push(Item {
                subtitle: format!("{}@{}", t.user, t.host),
                name: alias,
                group: SSH_CONFIG.into(),
                folder_path: "~/.ssh/config".into(),
                color: kind_color(KindTag::Ssh),
                kind: KindTag::Ssh,
                profile: None,
                launch: Launch::Ssh(t),
            });
        }
        self.items = items;
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_search(cx);
        self.search.read(cx).focus(window);
        cx.notify();
    }

    fn clear_search(&mut self, cx: &mut Context<Self>) {
        self.query.clear();
        self.selected = 0;
        self.search.update(cx, |s, cx| {
            s.set_text("");
            cx.notify();
        });
    }

    /// Items matching the query (name, subtitle, or folder path), best first.
    fn visible(&self) -> Vec<Item> {
        let mut v: Vec<(usize, usize, Item)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let s = fuzzy(&self.query, &h.name)
                    .or_else(|| fuzzy(&self.query, &h.subtitle).map(|s| s + 1000))
                    .or_else(|| {
                        (!h.folder_path.is_empty())
                            .then(|| fuzzy(&self.query, &h.folder_path).map(|s| s + 2000))
                            .flatten()
                    })?;
                Some((s, i, h.clone()))
            })
            .collect();
        v.sort_by_key(|(s, i, _)| (*s, *i));
        v.into_iter().map(|(_, _, h)| h).collect()
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let vis = self.visible();
        if let Some(item) = vis.get(self.selected).cloned() {
            self.open(&item, window, cx);
        } else if !self.query.trim().is_empty() {
            let t = SshTarget::resolve(self.query.trim(), &SshConfig::load_default());
            self.clear_search(cx);
            if let Some(ws) = self.workspace.upgrade() {
                ws.update(cx, |ws, cx| ws.open_tab(Launch::Ssh(t), window, cx));
            }
        }
    }

    fn open(&mut self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_search(cx);
        let Some(ws) = self.workspace.upgrade() else { return };
        let item = item.clone();
        ws.update(cx, |ws, cx| match &item.profile {
            Some(p) => ws.open_profile(p, window, cx),
            None => ws.open_tab(item.launch.clone(), window, cx),
        });
        cx.notify();
    }

    fn with_ws(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Workspace, &mut Context<Workspace>)) {
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, f);
        }
    }

    fn handle_drop(&mut self, dragged: &DraggedNode, target_folder: Option<String>, cx: &mut Context<Self>) {
        let res = Store::load().and_then(|mut s| {
            let changed = match dragged {
                DraggedNode::Profile { id, .. } => s.move_profile(id, target_folder.clone()),
                DraggedNode::Folder { id, .. } => s.move_folder(id, target_folder.clone())?,
            };
            if changed {
                s.save()?;
            }
            Ok(changed)
        });
        match res {
            Ok(true) => {
                if let Some(fid) = &target_folder {
                    self.collapsed.remove(fid);
                }
                self.error = None;
                self.with_ws(cx, |ws, cx| ws.profiles_changed(cx));
            }
            Ok(false) => {}
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }

    fn new_profile(&self, group: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let p = Profile {
            id: new_id("p"),
            name: String::new(),
            group,
            color: None,
            login_script: Vec::new(),
            kind: ProfileKind::Ssh {
                host: String::new(),
                port: 22,
                user: String::new(),
                auth: AuthMethod::Auto,
                identity_file: String::new(),
                proxy_jump: String::new(),
                save_password: false,
                forwards: Vec::new(),
                agent_forward: false,
                x11: false,
                proxy: Default::default(),
            },
        };
        self.with_ws(cx, |ws, cx| ws.edit_profile(p, false, window, cx));
    }

    /// A ~/.ssh/config host copied into a new, editable profile.
    fn save_as_profile(&self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        let p = Profile {
            id: new_id("p"),
            name: item.name.clone(),
            group: None,
            color: None,
            login_script: Vec::new(),
            kind: ProfileKind::Ssh {
                host: item.name.clone(),
                port: 22,
                user: String::new(),
                auth: AuthMethod::Auto,
                identity_file: String::new(),
                proxy_jump: String::new(),
                save_password: false,
                forwards: Vec::new(),
                agent_forward: false,
                x11: false,
                proxy: Default::default(),
            },
        };
        self.with_ws(cx, |ws, cx| ws.edit_profile(p, false, window, cx));
    }

    /// Total profiles inside `folder_id` including all nested subfolders.
    fn folder_total(&self, folder_id: &str, visited: &mut HashSet<String>) -> usize {
        if !visited.insert(folder_id.to_string()) {
            return 0;
        }
        let direct = self.items.iter().filter(|i| i.group == folder_id).count();
        let nested: usize = self
            .groups
            .iter()
            .filter(|g| g.parent.as_deref() == Some(folder_id))
            .map(|child| self.folder_total(&child.id, visited))
            .sum();
        direct + nested
    }

    fn row(
        &self,
        id: impl Into<ElementId>,
        item: &Item,
        selected: bool,
        indent_px: f32,
        show_path: bool,
    ) -> Stateful<Div> {
        let t = theme();
        let subtitle = if show_path && !item.folder_path.is_empty() {
            format!("{} · {}", item.folder_path, item.subtitle)
        } else {
            item.subtitle.clone()
        };
        div()
            .id(id)
            .group("row")
            .mx(px(8.))
            .pl(px(9. + indent_px))
            .pr(px(8.))
            .py(px(6.))
            .rounded(px(8.))
            .flex()
            .items_center()
            .gap(px(9.))
            .cursor_pointer()
            .when(selected, |d| {
                d.bg(to_hsla(t.accent).opacity(0.14))
                    .border_1()
                    .border_color(to_hsla(t.accent).opacity(0.32))
            })
            .when(!selected, |d| d.hover(|d| d.bg(to_hsla(t.surface_hover))))
            .child(kind_badge(item.kind, item.color))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_hsla(t.foreground))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(item.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(to_hsla(t.muted))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(subtitle),
                    ),
            )
    }

    fn profile_row(&self, i: usize, item: &Item, indent_px: f32, cx: &mut Context<Self>) -> AnyElement {
        let open_item = item.clone();
        let edit_item = item.clone();
        let is_profile = item.profile.is_some();
        let base = self
            .row(("item", i), item, false, indent_px, false)
            .child(
                icon_button(("edit", i), if is_profile { "edit" } else { "plus" })
                    .invisible()
                    .group_hover("row", |s| s.visible())
                    .on_click(cx.listener(move |sb, _, window, cx| {
                        cx.stop_propagation();
                        match edit_item.profile.clone() {
                            Some(p) => sb.with_ws(cx, |ws, cx| ws.edit_profile(p, true, window, cx)),
                            None => sb.save_as_profile(&edit_item, window, cx),
                        }
                    })),
            )
            .on_click(cx.listener(move |sb, _, window, cx| sb.open(&open_item, window, cx)));

        if let Some(p) = &item.profile {
            let drag = DraggedNode::Profile {
                id: p.id.clone(),
                label: p.name.clone(),
            };
            base.on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone())).into_any_element()
        } else {
            base.into_any_element()
        }
    }

    fn render_folder_branch(
        &self,
        parent: Option<&str>,
        depth: usize,
        valid_ids: &HashSet<&str>,
        visited: &mut HashSet<String>,
        list: &mut Stateful<Div>,
        cx: &mut Context<Self>,
    ) {
        let t = theme();
        let children: Vec<Group> = self
            .groups
            .iter()
            .filter(|g| {
                let eff_parent = g.parent.as_deref().filter(|p| valid_ids.contains(p));
                eff_parent == parent
            })
            .cloned()
            .collect();

        for g in children {
            if !visited.insert(g.id.clone()) {
                continue;
            }
            let collapsed = self.collapsed.contains(&g.id);
            let total = self.folder_total(&g.id, &mut HashSet::new());
            let indent = (depth as f32) * 14.0;
            let gid_toggle = g.id.clone();
            let gid_drop = g.id.clone();
            let gid_new_profile = g.id.clone();
            let gid_new_sub = g.id.clone();
            let g_edit = g.clone();
            let g_del = g.clone();
            let drag_folder = DraggedNode::Folder {
                id: g.id.clone(),
                label: g.name.clone(),
            };

            let folder_row = div()
                .id(SharedString::from(format!("folder-{}", g.id)))
                .group("fhead")
                .mx(px(8.))
                .pl(px(8. + indent))
                .pr(px(6.))
                .h(px(30.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .hover(|d| d.bg(to_hsla(t.surface_hover)))
                .drag_over::<DraggedNode>(move |s, _, _, _| {
                    s.bg(to_hsla(t.accent).opacity(0.18))
                        .border_1()
                        .border_color(to_hsla(t.accent).opacity(0.55))
                })
                .on_drop(cx.listener(move |sb, d: &DraggedNode, _, cx| {
                    sb.handle_drop(d, Some(gid_drop.clone()), cx);
                }))
                .on_drag(drag_folder, |d, _, _, cx| cx.new(|_| d.clone()))
                .child(crate::ui::icon(
                    if collapsed { "chevron-right" } else { "chevron-down" },
                    12.,
                    to_hsla(t.muted),
                ))
                .child(crate::ui::icon(
                    "folder",
                    14.,
                    if collapsed {
                        to_hsla(t.muted)
                    } else {
                        to_hsla(t.accent)
                    },
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_hsla(t.foreground))
                        .child(g.name.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(5.))
                        .bg(to_hsla(t.surface_hover))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_hsla(t.muted))
                        .child(total.to_string()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(1.))
                        .invisible()
                        .group_hover("fhead", |s| s.visible())
                        .child(
                            icon_button(SharedString::from(format!("f-add-{}", g.id)), "plus").on_click(cx.listener(
                                move |sb, _, window, cx| {
                                    cx.stop_propagation();
                                    sb.new_profile(Some(gid_new_profile.clone()), window, cx);
                                },
                            )),
                        )
                        .child(
                            icon_button(SharedString::from(format!("f-sub-{}", g.id)), "folder-plus").on_click(
                                cx.listener(move |sb, _, window, cx| {
                                    cx.stop_propagation();
                                    let p = gid_new_sub.clone();
                                    sb.with_ws(cx, |ws, cx| ws.group_dialog(None, Some(p), window, cx));
                                }),
                            ),
                        )
                        .child(
                            icon_button(SharedString::from(format!("f-ren-{}", g.id)), "edit").on_click(cx.listener(
                                move |sb, _, window, cx| {
                                    cx.stop_propagation();
                                    let folder = g_edit.clone();
                                    sb.with_ws(cx, |ws, cx| ws.group_dialog(Some(folder), None, window, cx));
                                },
                            )),
                        )
                        .child(
                            icon_button(SharedString::from(format!("f-del-{}", g.id)), "trash").on_click(cx.listener(
                                move |sb, _, window, cx| {
                                    cx.stop_propagation();
                                    let folder = g_del.clone();
                                    sb.with_ws(cx, |ws, cx| ws.delete_group(folder, window, cx));
                                },
                            )),
                        ),
                )
                .on_click(cx.listener(move |sb, _, _, cx| {
                    if !sb.collapsed.remove(&gid_toggle) {
                        sb.collapsed.insert(gid_toggle.clone());
                    }
                    cx.notify();
                }));

            *list = std::mem::replace(list, div().id("tmp")).child(folder_row);

            if collapsed {
                continue;
            }

            let has_subfolders = self.groups.iter().any(|c| c.parent.as_deref() == Some(g.id.as_str()));
            self.render_folder_branch(Some(g.id.as_str()), depth + 1, valid_ids, visited, list, cx);

            let members: Vec<(usize, Item)> = self
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| item.group == g.id)
                .map(|(i, item)| (i, item.clone()))
                .collect();

            let child_indent = ((depth + 1) as f32) * 14.0;
            if members.is_empty() && !has_subfolders {
                *list = std::mem::replace(list, div().id("tmp")).child(
                    div()
                        .pl(px(22. + child_indent))
                        .py(px(4.))
                        .text_size(px(11.5))
                        .text_color(to_hsla(t.muted))
                        .child("Carpeta vacía"),
                );
            } else {
                for (i, item) in members {
                    let row = self.profile_row(i, &item, child_indent, cx);
                    *list = std::mem::replace(list, div().id("tmp")).child(row);
                }
            }
        }
    }
}

/// Refined monochrome protocol icon in a soft tinted badge.
fn kind_badge(kind: KindTag, color: Rgb) -> Div {
    let icon_name = match kind {
        KindTag::Local => "terminal",
        KindTag::Ssh => "server",
        KindTag::Telnet => "radio",
        KindTag::Serial => "cpu",
        KindTag::Vnc | KindTag::Rdp => "monitor",
    };
    div()
        .flex_none()
        .size(px(26.))
        .rounded(px(7.))
        .flex()
        .items_center()
        .justify_center()
        .bg(to_hsla(color).opacity(0.14))
        .border_1()
        .border_color(to_hsla(color).opacity(0.2))
        .child(crate::ui::icon(icon_name, 14., to_hsla(color)))
}

impl Render for Sidebar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        let filtering = !self.query.is_empty();
        let mut list = div()
            .id("hostlist")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .py(px(4.))
            .gap(px(2.));

        if filtering {
            let vis = self.visible();
            for (i, item) in vis.iter().enumerate() {
                let it = item.clone();
                list = list.child(
                    self.row(("hit", i), item, i == self.selected, 0.0, true)
                        .on_click(cx.listener(move |sb, _, window, cx| sb.open(&it, window, cx))),
                );
            }
            if vis.is_empty() {
                list = list.child(
                    div()
                        .px(px(14.))
                        .py(px(10.))
                        .text_size(px(12.))
                        .text_color(to_hsla(t.muted))
                        .child(format!("Intro para conectar por SSH a «{}»", self.query)),
                );
            }
        } else {
            let shell_sub = {
                static SHELL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
                SHELL
                    .get_or_init(|| std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into()))
                    .clone()
            };
            list = list.child(
                self.row(
                    "local",
                    &Item {
                        name: "Terminal local".into(),
                        subtitle: shell_sub,
                        group: String::new(),
                        folder_path: String::new(),
                        color: t.muted,
                        kind: KindTag::Local,
                        profile: None,
                        launch: Launch::local(),
                    },
                    false,
                    0.0,
                    false,
                )
                .on_click(
                    cx.listener(|sb, _, window, cx| sb.with_ws(cx, |ws, cx| ws.open_tab(Launch::local(), window, cx))),
                ),
            );

            // Root "CONEXIONES" header — also acts as the drop zone to move folders/profiles back to root.
            let root_profiles: Vec<(usize, Item)> = self
                .items
                .iter()
                .enumerate()
                .filter(|(_, i)| i.group == UNGROUPED)
                .map(|(i, x)| (i, x.clone()))
                .collect();

            if !self.groups.is_empty() || !root_profiles.is_empty() {
                list = list.child(
                    div()
                        .id("connections-root-header")
                        .group("rhead")
                        .mx(px(8.))
                        .mt(px(10.))
                        .px(px(8.))
                        .h(px(26.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .drag_over::<DraggedNode>(move |s, _, _, _| {
                            s.bg(to_hsla(t.accent).opacity(0.18))
                                .border_1()
                                .border_color(to_hsla(t.accent).opacity(0.55))
                        })
                        .on_drop(cx.listener(|sb, d: &DraggedNode, _, cx| {
                            sb.handle_drop(d, None, cx);
                        }))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_hsla(t.muted))
                                .child("CONEXIONES"),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(2.))
                                .invisible()
                                .group_hover("rhead", |s| s.visible())
                                .child(
                                    icon_button("root-add-prof", "plus").on_click(cx.listener(|sb, _, window, cx| {
                                        cx.stop_propagation();
                                        sb.new_profile(None, window, cx);
                                    })),
                                )
                                .child(
                                    icon_button("root-add-dir", "folder-plus").on_click(cx.listener(
                                        |sb, _, window, cx| {
                                            cx.stop_propagation();
                                            sb.with_ws(cx, |ws, cx| ws.group_dialog(None, None, window, cx));
                                        },
                                    )),
                                ),
                        ),
                );
            }

            // Recursive folder tree
            let valid_ids: HashSet<&str> = self.groups.iter().map(|g| g.id.as_str()).collect();
            let mut visited = HashSet::new();
            self.render_folder_branch(None, 0, &valid_ids, &mut visited, &mut list, cx);

            // Root (unfiled) profiles
            for (i, item) in root_profiles {
                let row = self.profile_row(i, &item, 0.0, cx);
                list = list.child(row);
            }

            // ~/.ssh/config section
            let ssh_items: Vec<(usize, Item)> = self
                .items
                .iter()
                .enumerate()
                .filter(|(_, i)| i.group == SSH_CONFIG)
                .map(|(i, x)| (i, x.clone()))
                .collect();
            if !ssh_items.is_empty() {
                let collapsed = self.collapsed.contains(SSH_CONFIG);
                list = list.child(
                    div()
                        .id("ssh-config-header")
                        .mx(px(8.))
                        .mt(px(12.))
                        .px(px(8.))
                        .h(px(26.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .cursor_pointer()
                        .hover(|d| d.bg(to_hsla(t.surface_hover)))
                        .child(crate::ui::icon(
                            if collapsed { "chevron-right" } else { "chevron-down" },
                            12.,
                            to_hsla(t.muted),
                        ))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_hsla(t.muted))
                                .child("~/.SSH/CONFIG"),
                        )
                        .child(
                            div()
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(px(5.))
                                .bg(to_hsla(t.surface_hover))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_hsla(t.muted))
                                .child(ssh_items.len().to_string()),
                        )
                        .on_click(cx.listener(|sb, _, _, cx| {
                            if !sb.collapsed.remove(SSH_CONFIG) {
                                sb.collapsed.insert(SSH_CONFIG.into());
                            }
                            cx.notify();
                        })),
                );
                if !collapsed {
                    for (i, item) in ssh_items {
                        let row = self.profile_row(i, &item, 0.0, cx);
                        list = list.child(row);
                    }
                }
            }
        }

        let footer_btn = |id: &'static str, icon_name: &'static str, label: &'static str| {
            div()
                .id(id)
                .px(px(9.))
                .h(px(28.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(7.))
                .cursor_pointer()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(to_hsla(t.muted))
                .hover(|d| d.bg(to_hsla(t.surface_hover)).text_color(to_hsla(t.foreground)))
                .child(crate::ui::icon(icon_name, 13., to_hsla(t.muted)))
                .child(label)
        };
        let footer = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(10.))
            .py(px(8.))
            .border_t_1()
            .border_color(hairline(t))
            .child(
                footer_btn("new-profile", "plus", "Perfil")
                    .on_click(cx.listener(|sb, _, window, cx| sb.new_profile(None, window, cx))),
            )
            .child(footer_btn("new-folder", "folder-plus", "Carpeta").on_click(
                cx.listener(|sb, _, window, cx| sb.with_ws(cx, |ws, cx| ws.group_dialog(None, None, window, cx))),
            ))
            .child(div().flex_1())
            .child(crate::ui::icon_btn("reload", "refresh", 28., false).on_click(cx.listener(|sb, _, _, cx| {
                sb.reload();
                cx.notify();
            })));

        let search_bar = div()
            .relative()
            .flex()
            .items_center()
            .p(px(10.))
            .child(div().flex_1().min_w_0().child(self.search.clone()))
            .when(self.query.is_empty(), |d| {
                d.child(
                    div()
                        .absolute()
                        .right(px(17.))
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(to_hsla(t.surface_hover))
                        .border_1()
                        .border_color(hairline_strong(t))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_hsla(t.muted))
                        .child("⌘P"),
                )
            })
            .when(!self.query.is_empty(), |d| {
                d.child(
                    div()
                        .id("clear-search")
                        .absolute()
                        .right(px(15.))
                        .size(px(20.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|d| d.bg(to_hsla(t.surface_hover)))
                        .child(crate::ui::icon("close", 11., to_hsla(t.muted)))
                        .on_click(cx.listener(|sb, _, _, cx| {
                            sb.clear_search(cx);
                            cx.notify();
                        })),
                )
            });

        div()
            .w(px(SIDEBAR_W))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(crate::theme::chrome_bg(t))
            .border_r_1()
            .border_color(hairline(t))
            .child(search_bar)
            .when_some(self.error.clone(), |d, e| {
                d.child(
                    div()
                        .px(px(12.))
                        .pb(px(6.))
                        .text_size(px(11.5))
                        .text_color(to_hsla(t.ansi[1]))
                        .child(e),
                )
            })
            .child(list)
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use super::fuzzy;

    #[test]
    fn fuzzy_matching() {
        assert!(fuzzy("pdb", "prod-db").is_some());
        assert!(fuzzy("xyz", "prod-db").is_none());
        assert!(fuzzy("prod", "prod-db").unwrap() < fuzzy("pdb", "prod-db").unwrap());
    }
}
