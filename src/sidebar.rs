//! Profiles and groups (profiles.toml) plus ~/.ssh/config hosts, with fuzzy
//! search and quick connect.

use std::collections::HashSet;

use alacritty_terminal::vte::ansi::Rgb;
use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::profiles::{Group, KindTag, Launch, Profile, ProfileKind, Store, new_id};
use crate::ssh::{AuthMethod, SshTarget};
use crate::ssh_config::SshConfig;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{color_by_name, kind_color, theme, to_hsla};
use crate::workspace::Workspace;

pub const SIDEBAR_W: f32 = 264.0;

const UNGROUPED: &str = "_none";
const SSH_CONFIG: &str = "_ssh_config";

#[derive(Clone)]
struct Item {
    name: String,
    subtitle: String,
    group: String,
    color: Rgb,
    kind: KindTag,
    /// Saved profile, or None for a ~/.ssh/config host.
    profile: Option<Profile>,
    launch: Launch,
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
                for p in store.profiles {
                    let group = p
                        .group
                        .clone()
                        .filter(|g| store.groups.iter().any(|x| &x.id == g))
                        .unwrap_or_else(|| UNGROUPED.into());
                    items.push(Item {
                        name: p.name.clone(),
                        subtitle: p.subtitle(),
                        group,
                        color: p
                            .color
                            .as_deref()
                            .map(color_by_name)
                            .unwrap_or_else(|| kind_color(p.kind.tag())),
                        kind: p.kind.tag(),
                        launch: p.launch(&ssh),
                        profile: Some(p),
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

    /// Sections in display order: (key, title).
    fn sections(&self) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = self.groups.iter().map(|g| (g.id.clone(), g.name.clone())).collect();
        if self.items.iter().any(|i| i.group == UNGROUPED) {
            v.push((
                UNGROUPED.into(),
                if self.groups.is_empty() {
                    "Perfiles".into()
                } else {
                    "Sin grupo".into()
                },
            ));
        }
        if self.items.iter().any(|i| i.group == SSH_CONFIG) {
            v.push((SSH_CONFIG.into(), "~/.ssh/config".into()));
        }
        v
    }

    /// Items matching the query, best first.
    fn visible(&self) -> Vec<Item> {
        let mut v: Vec<(usize, usize, Item)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let s = fuzzy(&self.query, &h.name).or_else(|| fuzzy(&self.query, &h.subtitle).map(|s| s + 1000))?;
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
            // Not a known host: treat the text as user@host[:port].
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

    fn row(&self, id: impl Into<ElementId>, item: &Item, selected: bool) -> Stateful<Div> {
        let t = theme();
        div()
            .id(id)
            .group("row")
            .mx(px(8.))
            .px(px(9.))
            .py(px(7.))
            .rounded(px(8.))
            .flex()
            .items_center()
            .gap(px(10.))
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
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_hsla(t.foreground))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(item.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(to_hsla(t.muted))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(item.subtitle.clone()),
                    ),
            )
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
            .gap(px(1.));

        if filtering {
            let vis = self.visible();
            for (i, item) in vis.iter().enumerate() {
                let it = item.clone();
                list = list.child(
                    self.row(("hit", i), item, i == self.selected)
                        .on_click(cx.listener(move |sb, _, window, cx| sb.open(&it, window, cx))),
                );
            }
            if vis.is_empty() {
                list = list.child(
                    div()
                        .px(px(14.))
                        .py(px(8.))
                        .text_size(px(11.5))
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
                        color: t.muted,
                        kind: KindTag::Local,
                        profile: None,
                        launch: Launch::local(),
                    },
                    false,
                )
                .on_click(
                    cx.listener(|sb, _, window, cx| sb.with_ws(cx, |ws, cx| ws.open_tab(Launch::local(), window, cx))),
                ),
            );
            for (gi, (key, title)) in self.sections().into_iter().enumerate() {
                let collapsed = self.collapsed.contains(&key);
                let members: Vec<(usize, Item)> = self
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, i)| i.group == key)
                    .map(|(i, x)| (i, x.clone()))
                    .collect();
                let real_group = self.groups.iter().find(|g| g.id == key).cloned();
                let k = key.clone();
                let mut header = div()
                    .id(("group", gi))
                    .group("ghead")
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .pl(px(12.))
                    .pr(px(10.))
                    .pt(px(14.))
                    .pb(px(5.))
                    .cursor_pointer()
                    .child(crate::ui::icon(
                        if collapsed { "chevron-right" } else { "chevron-down" },
                        12.,
                        to_hsla(t.muted),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_hsla(t.muted))
                            .child(title.to_uppercase()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(5.))
                            .bg(to_hsla(t.surface_hover))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_hsla(t.muted))
                            .child(members.len().to_string()),
                    )
                    .on_click(cx.listener(move |sb, _, _, cx| {
                        if !sb.collapsed.remove(&k) {
                            sb.collapsed.insert(k.clone());
                        }
                        cx.notify();
                    }));
                if key != SSH_CONFIG {
                    let g_new = real_group.as_ref().map(|g| g.id.clone());
                    let actions = div()
                        .flex()
                        .gap(px(2.))
                        .invisible()
                        .group_hover("ghead", |s| s.visible())
                        .child(
                            icon_button(("g-add", gi), "plus").on_click(cx.listener(move |sb, _, window, cx| {
                                cx.stop_propagation();
                                sb.new_profile(g_new.clone(), window, cx)
                            })),
                        )
                        .when_some(real_group, |d, g| {
                            let g2 = g.clone();
                            d.child(
                                icon_button(("g-ren", gi), "edit").on_click(cx.listener(move |sb, _, window, cx| {
                                    cx.stop_propagation();
                                    let g = g.clone();
                                    sb.with_ws(cx, |ws, cx| ws.group_dialog(Some(g), window, cx));
                                })),
                            )
                            .child(
                                icon_button(("g-del", gi), "trash").on_click(cx.listener(move |sb, _, window, cx| {
                                    cx.stop_propagation();
                                    let g = g2.clone();
                                    sb.with_ws(cx, |ws, cx| ws.delete_group(g, window, cx));
                                })),
                            )
                        });
                    header = header.child(actions);
                }
                list = list.child(header);
                if collapsed {
                    continue;
                }
                if members.is_empty() {
                    list = list.child(
                        div()
                            .px(px(18.))
                            .py(px(5.))
                            .text_size(px(11.5))
                            .text_color(to_hsla(t.muted))
                            .child("Sin conexiones · pulsa + para añadir"),
                    );
                }
                for (i, item) in members {
                    let open_item = item.clone();
                    let edit_item = item.clone();
                    let is_profile = item.profile.is_some();
                    list = list.child(
                        self.row(("item", i), &item, false)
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
                            .on_click(cx.listener(move |sb, _, window, cx| sb.open(&open_item, window, cx))),
                    );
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
            .border_color(crate::theme::hairline(t))
            .child(
                footer_btn("new-profile", "plus", "Perfil")
                    .on_click(cx.listener(|sb, _, window, cx| sb.new_profile(None, window, cx))),
            )
            .child(footer_btn("new-group", "folder-plus", "Grupo").on_click(
                cx.listener(|sb, _, window, cx| sb.with_ws(cx, |ws, cx| ws.group_dialog(None, window, cx))),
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
                        .border_color(crate::theme::hairline(t))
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
            .border_color(crate::theme::hairline(t))
            .child(search_bar)
            .when_some(self.error.clone(), |d, e| {
                d.child(
                    div()
                        .px(px(12.))
                        .pb(px(6.))
                        .text_size(px(11.))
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
