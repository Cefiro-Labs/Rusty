//! Connection sidebar behaving like a native macOS file explorer:
//! nested folders, left-click to select/expand, double-click to connect,
//! right-click context menus, drag-and-drop organization, and fuzzy search.
//! Gateways sit in the same tree as profiles (in folders or at the root).

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use alacritty_terminal::vte::ansi::Rgb;
use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::menu::{Entry as MenuEntry, context_menu};
use crate::profiles::{Group, KindTag, Launch, Profile, Store};
use crate::ssh::SshTarget;
use crate::ssh_config::SshConfig;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{color_by_name, hairline, kind_color, mono_font, surface_elevated, theme, to_hsla};
use crate::workspace::Workspace;

const UNGROUPED: &str = "_none";
const SSH_CONFIG: &str = "_ssh_config";
/// Interval between background checks for changes to profiles.toml and ~/.ssh/config.
const AUTO_RELOAD_INTERVAL: Duration = Duration::from_secs(5);

type WatchStamp = Vec<(PathBuf, Option<(SystemTime, u64, u64)>)>;

fn watch_signature(paths: &[PathBuf]) -> WatchStamp {
    paths
        .iter()
        .map(|p| {
            let meta = std::fs::metadata(p).ok().map(|m| {
                #[cfg(unix)]
                let ino = std::os::unix::fs::MetadataExt::ino(&m);
                #[cfg(not(unix))]
                let ino = 0u64;
                (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len(), ino)
            });
            (p.clone(), meta)
        })
        .collect()
}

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

#[derive(Clone, PartialEq, Eq)]
enum SelectedNode {
    Folder(String),
    Profile(String),
    SshHost(String),
    Gateway(String),
}

#[derive(Clone)]
enum ContextTarget {
    Root,
    Local,
    LocalSection,
    LocalProfile(Box<Profile>),
    Folder(Group),
    Profile(Box<Profile>),
    SshHost(Box<Item>),
    Gateway(Box<crate::gateway::Gateway>),
}

#[derive(Clone)]
enum DraggedNode {
    Profile { id: String, label: String },
    Folder { id: String, label: String },
    Gateway { id: String, label: String },
}

impl Render for DraggedNode {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        let (icon_name, label) = match self {
            DraggedNode::Profile { label, .. } => ("server", label.clone()),
            DraggedNode::Folder { label, .. } => ("folder", label.clone()),
            DraggedNode::Gateway { label, .. } => ("gateway", label.clone()),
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
    gateways: Vec<crate::gateway::Gateway>,
    items: Vec<Item>,
    error: Option<String>,
    search: Entity<TextInput>,
    query: String,
    /// Selected index while filtering with the search box.
    selected: usize,
    /// Selected node in file-explorer mode.
    selected_node: Option<SelectedNode>,
    collapsed: HashSet<String>,
    /// Profiles per folder, subfolders included (computed on reload).
    totals: std::collections::HashMap<String, usize>,
    menu: Option<(ContextTarget, Point<Pixels>)>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// Children added to the list in the last render, and where each
    /// selectable node landed: for ↑ ↓ and scrolling it into view.
    child_count: Cell<usize>,
    rows: RefCell<Vec<(SelectedNode, usize)>>,
    watch_paths: Vec<PathBuf>,
    watch_sig: WatchStamp,
    _sub: Subscription,
    _watch: Task<()>,
    _tunnels: Task<()>,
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

impl Sidebar {
    pub fn new(workspace: WeakEntity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new(tr!("Search or user@host…"), cx));
        let sub = cx.subscribe_in(&search, window, |sb, input, ev: &InputEvent, window, cx| {
            match ev {
                InputEvent::Changed => {
                    sb.query = input.read(cx).text().to_string();
                    sb.selected = 0;
                }
                InputEvent::Up => {
                    if !sb.query.is_empty() {
                        sb.selected = sb.selected.saturating_sub(1);
                        sb.scroll.scroll_to_item(sb.selected);
                    }
                }
                InputEvent::Down => {
                    if !sb.query.is_empty() {
                        sb.selected = (sb.selected + 1).min(sb.visible().len().saturating_sub(1));
                        sb.scroll.scroll_to_item(sb.selected);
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
        // VPN tunnel states change on their own: redraw when they do.
        let tunnels = cx.spawn(async move |this, cx| {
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
        });
        let watch = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AUTO_RELOAD_INTERVAL).await;
                let Ok((paths, prev_sig)) = this.update(cx, |sb, _| (sb.watch_paths.clone(), sb.watch_sig.clone()))
                else {
                    break;
                };
                let next_sig = cx
                    .background_executor()
                    .spawn(async move { watch_signature(&paths) })
                    .await;
                if next_sig != prev_sig
                    && this
                        .update(cx, |sb, cx| {
                            sb.reload();
                            cx.notify();
                        })
                        .is_err()
                {
                    break;
                }
            }
        });
        let mut s = Self {
            workspace,
            groups: Vec::new(),
            gateways: Vec::new(),
            items: Vec::new(),
            error: None,
            search,
            query: String::new(),
            selected: 0,
            selected_node: None,
            collapsed: crate::settings::get().collapsed_folders.into_iter().collect(),
            totals: Default::default(),
            menu: None,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            child_count: Cell::new(0),
            rows: RefCell::new(Vec::new()),
            watch_paths: Vec::new(),
            watch_sig: Vec::new(),
            _sub: sub,
            _watch: watch,
            _tunnels: tunnels,
        };
        s.reload();
        s
    }

    fn counted(&self, list: Stateful<Div>) -> Stateful<Div> {
        self.child_count.set(self.child_count.get() + 1);
        list
    }

    fn toggle_folder(&mut self, id: &str) {
        if !self.collapsed.remove(id) {
            self.collapsed.insert(id.to_string());
        }
        self.save_collapsed();
    }

    /// Folded folders survive restarts.
    fn save_collapsed(&self) {
        let mut v: Vec<String> = self.collapsed.iter().cloned().collect();
        v.sort();
        crate::settings::update(|s| s.collapsed_folders = v);
    }

    fn select_node(&mut self, node: SelectedNode) {
        if let Some((_, ix)) = self.rows.borrow().iter().find(|(n, _)| *n == node) {
            self.scroll.scroll_to_item(*ix);
        }
        self.selected_node = Some(node);
    }

    fn item_for(&self, node: &SelectedNode) -> Option<Item> {
        self.items
            .iter()
            .find(|i| match (node, &i.profile) {
                (SelectedNode::Profile(id), Some(p)) => &p.id == id,
                (SelectedNode::SshHost(name), None) => &i.name == name && i.group == SSH_CONFIG,
                _ => false,
            })
            .cloned()
    }

    /// Arrow keys walk the tree like Finder's list view: ← folds or goes to
    /// the parent folder, → unfolds, Intro opens a connection or toggles a folder.
    fn on_tree_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.query.is_empty() || ev.keystroke.modifiers.modified() {
            return;
        }
        let order: Vec<SelectedNode> = self.rows.borrow().iter().map(|(n, _)| n.clone()).collect();
        if order.is_empty() {
            return;
        }
        let pos = self
            .selected_node
            .as_ref()
            .and_then(|s| order.iter().position(|n| n == s));
        // The folder or gateway a node hangs from, as a node.
        let folder_of = |sb: &Self, n: &SelectedNode| -> Option<SelectedNode> {
            let parent = match n {
                SelectedNode::Folder(id) => sb.groups.iter().find(|g| &g.id == id)?.parent.clone(),
                SelectedNode::Profile(_) => sb.item_for(n).map(|i| i.group),
                SelectedNode::Gateway(id) => sb.gateways.iter().find(|g| &g.id == id)?.group.clone(),
                SelectedNode::SshHost(_) => None,
            }?;
            if sb.gateways.iter().any(|g| g.id == parent) {
                Some(SelectedNode::Gateway(parent))
            } else if sb.groups.iter().any(|g| g.id == parent) {
                Some(SelectedNode::Folder(parent))
            } else {
                None
            }
        };
        match ev.keystroke.key.as_str() {
            "down" => {
                let next = pos.map_or(0, |p| (p + 1).min(order.len() - 1));
                self.select_node(order[next].clone());
            }
            "up" => {
                let next = pos.map_or(order.len() - 1, |p| p.saturating_sub(1));
                self.select_node(order[next].clone());
            }
            "left" => match self.selected_node.clone() {
                Some(SelectedNode::Folder(id) | SelectedNode::Gateway(id)) if !self.collapsed.contains(&id) => {
                    self.toggle_folder(&id)
                }
                Some(n) => {
                    if let Some(parent) = folder_of(self, &n) {
                        self.select_node(parent);
                    }
                }
                None => return,
            },
            "right" => match self.selected_node.clone() {
                Some(SelectedNode::Folder(id) | SelectedNode::Gateway(id)) if self.collapsed.contains(&id) => {
                    self.toggle_folder(&id)
                }
                Some(_) => {
                    if let Some(p) = pos.filter(|p| p + 1 < order.len()) {
                        self.select_node(order[p + 1].clone());
                    }
                }
                None => return,
            },
            "enter" => match self.selected_node.clone() {
                Some(SelectedNode::Folder(id)) => self.toggle_folder(&id),
                Some(SelectedNode::Gateway(id)) => {
                    if let Some(g) = self.gateways.iter().find(|g| g.id == id).cloned() {
                        self.with_ws(cx, |ws, cx| ws.gateway_dialog(Some(g), None, window, cx));
                    }
                }
                Some(n) => {
                    if let Some(item) = self.item_for(&n) {
                        self.open(&item, window, cx);
                    }
                }
                None => return,
            },
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Show an error from an operation started elsewhere (e.g. the workspace).
    pub fn show_error(&mut self, error: String, cx: &mut Context<Self>) {
        self.error = Some(error);
        cx.notify();
    }

    pub fn reload(&mut self) {
        let ssh = SshConfig::load_default();
        let mut watch_paths = vec![crate::profiles::path()];
        for p in ssh.watch_paths() {
            if !watch_paths.contains(p) {
                watch_paths.push(p.clone());
            }
        }
        self.watch_sig = watch_signature(&watch_paths);
        self.watch_paths = watch_paths;
        let mut items = Vec::new();
        match Store::load() {
            Ok(store) => {
                self.error = None;
                self.groups = store.groups.clone();
                self.gateways = store.gateways.clone();
                for p in &store.profiles {
                    let valid_folder = p.group.clone().filter(|g| store.container_exists(g));
                    let folder_path = valid_folder
                        .as_deref()
                        .map(|fid| store.folder_path(fid))
                        .unwrap_or_default();
                    let group = valid_folder.unwrap_or_else(|| UNGROUPED.into());
                    let launch = store.launch(p, &ssh);
                    let subtitle = p.subtitle();
                    items.push(Item {
                        name: p.name.clone(),
                        subtitle,
                        group,
                        folder_path,
                        color: p
                            .color
                            .as_deref()
                            .map(color_by_name)
                            .unwrap_or_else(|| kind_color(p.kind.tag())),
                        kind: p.kind.tag(),
                        launch,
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
        self.totals = self
            .groups
            .iter()
            .map(|g| (g.id.clone(), self.folder_total(&g.id, &mut HashSet::new())))
            .collect();
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_search(cx);
        self.search.read(cx).focus(window);
        cx.notify();
    }

    /// Configured local terminal profiles (cached from the last reload).
    pub fn local_profiles(&self) -> Vec<Profile> {
        self.items
            .iter()
            .filter_map(|i| i.profile.as_ref())
            .filter(|p| p.kind.tag() == KindTag::Local)
            .cloned()
            .collect()
    }

    /// Saved non-local connection profiles (cached from the last reload).
    pub fn remote_profiles(&self) -> Vec<Profile> {
        self.items
            .iter()
            .filter_map(|i| i.profile.as_ref())
            .filter(|p| p.kind.tag() != KindTag::Local)
            .cloned()
            .collect()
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
                DraggedNode::Profile { id, .. } => s.move_profile(id, target_folder.clone())?,
                DraggedNode::Folder { id, .. } => s.move_folder(id, target_folder.clone())?,
                DraggedNode::Gateway { id, .. } => s.move_gateway(id, target_folder.clone())?,
            };
            if changed {
                s.save()?;
            }
            Ok(changed)
        });
        match res {
            Ok(true) => {
                if let Some(fid) = &target_folder
                    && self.collapsed.remove(fid)
                {
                    self.save_collapsed();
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
        let p = Profile::new_ssh(group, "");
        self.with_ws(cx, |ws, cx| ws.edit_profile(p, false, window, cx));
    }

    /// A ~/.ssh/config host copied into a new, editable profile.
    fn save_as_profile(&self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        let p = Profile::new_ssh(None, item.name.clone());
        self.with_ws(cx, |ws, cx| ws.edit_profile(p, false, window, cx));
    }

    /// Connections and gateways inside the folder or gateway `folder_id`,
    /// counting everything nested in it.
    fn folder_total(&self, folder_id: &str, visited: &mut HashSet<String>) -> usize {
        if !visited.insert(folder_id.to_string()) {
            return 0;
        }
        let direct = self.items.iter().filter(|i| i.group == folder_id).count()
            + self
                .gateways
                .iter()
                .filter(|g| g.group.as_deref() == Some(folder_id))
                .count();
        let nested: usize = self
            .groups
            .iter()
            .filter(|g| g.parent.as_deref() == Some(folder_id))
            .map(|child| child.id.clone())
            .chain(
                self.gateways
                    .iter()
                    .filter(|g| g.group.as_deref() == Some(folder_id))
                    .map(|g| g.id.clone()),
            )
            .collect::<Vec<_>>()
            .iter()
            .map(|child| self.folder_total(child, visited))
            .sum();
        direct + nested
    }

    fn render_context_menu(&self, target: ContextTarget, pos: Point<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.entity().downgrade();
        let w = weak.clone();
        let on_close = Rc::new(move |_: &mut Window, cx: &mut App| {
            let _ = w.update(cx, |sb, cx| {
                sb.menu = None;
                cx.notify();
            });
        });

        let entries: Vec<MenuEntry> = match target {
            ContextTarget::Folder(g) => {
                let (w1, w2, w3, w4, w5) = (weak.clone(), weak.clone(), weak.clone(), weak.clone(), weak.clone());
                let (id_prof, id_sub, id_gw) = (g.id.clone(), g.id.clone(), g.id.clone());
                let (g_edit, g_del) = (g.clone(), g);
                vec![
                    MenuEntry::item(tr!("New connection here…"), move |window, cx| {
                        let _ = w1.update(cx, |sb, cx| sb.new_profile(Some(id_prof.clone()), window, cx));
                    }),
                    MenuEntry::item(tr!("New gateway here…"), move |window, cx| {
                        let f = id_gw.clone();
                        let _ = w5.update(cx, |sb, cx| {
                            sb.with_ws(cx, |ws, cx| ws.gateway_dialog(None, Some(f), window, cx))
                        });
                    }),
                    MenuEntry::item(tr!("New subfolder…"), move |window, cx| {
                        let p = id_sub.clone();
                        let _ = w2.update(cx, |sb, cx| {
                            sb.with_ws(cx, |ws, cx| ws.group_dialog(None, Some(p), window, cx))
                        });
                    }),
                    MenuEntry::Separator,
                    MenuEntry::item(tr!("Rename / move…"), move |window, cx| {
                        let f = g_edit.clone();
                        let _ = w3.update(cx, |sb, cx| {
                            sb.with_ws(cx, |ws, cx| ws.group_dialog(Some(f), None, window, cx))
                        });
                    }),
                    MenuEntry::item(tr!("Delete folder…"), move |window, cx| {
                        let f = g_del.clone();
                        let _ = w4.update(cx, |sb, cx| sb.with_ws(cx, |ws, cx| ws.delete_group(f, window, cx)));
                    })
                    .danger(),
                ]
            }
            ContextTarget::Profile(p) => {
                let p = *p;
                let (w1, w2, w3, w4, w5) = (weak.clone(), weak.clone(), weak.clone(), weak.clone(), weak.clone());
                let (p1, p2, p3, p4, p5) = (p.clone(), p.clone(), p.clone(), p.clone(), p);
                vec![
                    MenuEntry::item(tr!("Connect"), move |window, cx| {
                        let _ = w1.update(cx, |sb, cx| sb.with_ws(cx, |ws, cx| ws.open_profile(&p1, window, cx)));
                    }),
                    MenuEntry::item(tr!("Open in split pane"), move |window, cx| {
                        let _ = w2.update(cx, |sb, cx| {
                            sb.with_ws(cx, |ws, cx| ws.open_profile_in_split(&p2, window, cx))
                        });
                    }),
                    MenuEntry::Separator,
                    MenuEntry::item(tr!("Edit connection…"), move |window, cx| {
                        let p = p3.clone();
                        let _ = w3.update(cx, |sb, cx| {
                            sb.with_ws(cx, |ws, cx| ws.edit_profile(p, true, window, cx))
                        });
                    }),
                    MenuEntry::item(tr!("Duplicate"), move |_, cx| {
                        let p = p4.clone();
                        let _ = w4.update(cx, |sb, cx| sb.with_ws(cx, |ws, cx| ws.duplicate_profile(p, cx)));
                    }),
                    MenuEntry::Separator,
                    MenuEntry::item(tr!("Delete connection…"), move |window, cx| {
                        let p = p5.clone();
                        let _ = w5.update(cx, |sb, cx| sb.with_ws(cx, |ws, cx| ws.delete_profile(p, window, cx)));
                    })
                    .danger(),
                ]
            }
            ContextTarget::SshHost(item) => {
                let item = *item;
                let (w1, w2, w3) = (weak.clone(), weak.clone(), weak.clone());
                let (i1, i2, i3) = (item.clone(), item.clone(), item);
                vec![
                    MenuEntry::item(tr!("Connect"), move |window, cx| {
                        let _ = w1.update(cx, |sb, cx| sb.open(&i1, window, cx));
                    }),
                    MenuEntry::item(tr!("Open in split pane"), move |window, cx| {
                        let launch = i2.launch.clone();
                        let title = Some(i2.name.clone());
                        let _ = w2.update(cx, |sb, cx| {
                            sb.with_ws(cx, |ws, cx| {
                                ws.open_in_split(launch, title, None, Default::default(), window, cx)
                            })
                        });
                    }),
                    MenuEntry::Separator,
                    MenuEntry::item(tr!("Save as connection…"), move |window, cx| {
                        let _ = w3.update(cx, |sb, cx| sb.save_as_profile(&i3, window, cx));
                    }),
                ]
            }
            ContextTarget::Local => {
                let (w1, w2, w4) = (weak.clone(), weak.clone(), weak.clone());
                vec![
                    MenuEntry::item(tr!("Open new tab"), move |window, cx| {
                        let _ = w1.update(cx, |sb, cx| {
                            sb.with_ws(cx, |ws, cx| ws.open_tab(Launch::local(), window, cx))
                        });
                    }),
                    MenuEntry::item(tr!("Open in split pane"), move |window, cx| {
                        let _ = w2.update(cx, |sb, cx| {
                            sb.with_ws(cx, |ws, cx| {
                                ws.open_in_split(Launch::local(), None, None, Default::default(), window, cx)
                            })
                        });
                    }),
                    MenuEntry::Separator,
                    MenuEntry::item(tr!("Change default shell…"), move |window, cx| {
                        let _ = w4.update(cx, |sb, cx| {
                            sb.with_ws(cx, |ws, cx| {
                                ws.open_settings_tab(crate::settings_dialog::Tab::Behavior, window, cx)
                            })
                        });
                    }),
                ]
            }
            ContextTarget::LocalSection => {
                let w2 = weak.clone();
                vec![MenuEntry::item(tr!("Change default shell…"), move |window, cx| {
                    let _ = w2.update(cx, |sb, cx| {
                        sb.with_ws(cx, |ws, cx| {
                            ws.open_settings_tab(crate::settings_dialog::Tab::Behavior, window, cx)
                        })
                    });
                })]
            }
            ContextTarget::LocalProfile(p) => {
                let p = *p;
                let (w1, w2, w3, w4, w6) = (weak.clone(), weak.clone(), weak.clone(), weak.clone(), weak.clone());
                let (p1, p2, p3, p4, p5) = (p.clone(), p.clone(), p.clone(), p.clone(), p);
                vec![
                    MenuEntry::item(tr!("Open new tab"), move |window, cx| {
                        let _ = w1.update(cx, |sb, cx| sb.with_ws(cx, |ws, cx| ws.open_profile(&p1, window, cx)));
                    }),
                    MenuEntry::item(tr!("Open in split pane"), move |window, cx| {
                        let _ = w2.update(cx, |sb, cx| {
                            sb.with_ws(cx, |ws, cx| ws.open_profile_in_split(&p2, window, cx))
                        });
                    }),
                    MenuEntry::Separator,
                    MenuEntry::item(tr!("Edit…"), move |window, cx| {
                        let p = p3.clone();
                        let _ = w3.update(cx, |sb, cx| {
                            sb.with_ws(cx, |ws, cx| ws.edit_profile(p, true, window, cx))
                        });
                    }),
                    MenuEntry::item(tr!("Duplicate"), move |_, cx| {
                        let p = p4.clone();
                        let _ = w4.update(cx, |sb, cx| sb.with_ws(cx, |ws, cx| ws.duplicate_profile(p, cx)));
                    }),
                    MenuEntry::Separator,
                    MenuEntry::item(tr!("Delete…"), move |window, cx| {
                        let p = p5.clone();
                        let _ = w6.update(cx, |sb, cx| sb.with_ws(cx, |ws, cx| ws.delete_profile(p, window, cx)));
                    })
                    .danger(),
                ]
            }
            ContextTarget::Gateway(g) => {
                let g = *g;
                let (w1, w2, w3) = (weak.clone(), weak.clone(), weak.clone());
                let in_vm = g.kind.in_vm();
                let st = in_vm.then(|| crate::vmd::state(&g.id));
                let can_connect = matches!(
                    st,
                    Some(crate::vmd::TunnelState::Off | crate::vmd::TunnelState::Down(_))
                );
                let connected = matches!(
                    st,
                    Some(
                        crate::vmd::TunnelState::Up
                            | crate::vmd::TunnelState::Connecting
                            | crate::vmd::TunnelState::Down(_)
                    )
                );
                let log_of = Some((g.id.clone(), g.name.clone()));
                let (g1, g2, g3, g4) = (g.clone(), g.clone(), g.clone(), g);
                let (w5, w6, w7) = (weak.clone(), weak.clone(), weak.clone());
                let (id_prof, id_gw, id_dir) = (g4.id.clone(), g4.id.clone(), g4.id.clone());
                // What hangs from a gateway goes out through it.
                let mut entries = vec![
                    MenuEntry::item(tr!("New connection here…"), move |window, cx| {
                        let _ = w5.update(cx, |sb, cx| sb.new_profile(Some(id_prof.clone()), window, cx));
                    }),
                    MenuEntry::item(tr!("New gateway here…"), move |window, cx| {
                        let f = id_gw.clone();
                        let _ = w6.update(cx, |sb, cx| {
                            sb.with_ws(cx, |ws, cx| ws.gateway_dialog(None, Some(f), window, cx))
                        });
                    }),
                    MenuEntry::item(tr!("New folder here…"), move |window, cx| {
                        let f = id_dir.clone();
                        let _ = w7.update(cx, |sb, cx| {
                            sb.with_ws(cx, |ws, cx| ws.group_dialog(None, Some(f), window, cx))
                        });
                    }),
                    MenuEntry::Separator,
                ];
                if can_connect {
                    let label = if matches!(st, Some(crate::vmd::TunnelState::Down(_))) {
                        tr!("Reconnect VPN")
                    } else {
                        tr!("Connect VPN")
                    };
                    entries.push(MenuEntry::item(label, move |window, cx| {
                        let id = g4.id.clone();
                        let _ = w3.update(cx, |sb, cx| {
                            sb.with_ws(cx, |ws, cx| ws.connect_gateway(&id, window, cx))
                        });
                    }));
                }
                if connected {
                    entries.push(MenuEntry::item(tr!("Disconnect VPN"), move |_, _| {
                        let g = g3.clone();
                        std::thread::spawn(move || crate::vmd::disconnect(&g));
                    }));
                }
                if can_connect || connected {
                    entries.push(MenuEntry::Separator);
                }
                entries.push(MenuEntry::item(tr!("Edit gateway…"), move |window, cx| {
                    let g = g1.clone();
                    let _ = w1.update(cx, |sb, cx| {
                        sb.with_ws(cx, |ws, cx| ws.gateway_dialog(Some(g), None, window, cx))
                    });
                }));
                if in_vm {
                    entries.push(MenuEntry::item(tr!("Logs…"), move |window, cx| {
                        let log_of = log_of.clone();
                        window.defer(cx, move |window, cx| crate::logs_dialog::open(log_of, window, cx));
                    }));
                }
                entries.extend([
                    MenuEntry::Separator,
                    MenuEntry::item(tr!("Delete gateway…"), move |window, cx| {
                        let g = g2.clone();
                        let _ = w2.update(cx, |sb, cx| sb.with_ws(cx, |ws, cx| ws.delete_gateway(g, window, cx)));
                    })
                    .danger(),
                ]);
                entries
            }
            ContextTarget::Root => {
                let (w1, w3, w4) = (weak.clone(), weak.clone(), weak.clone());
                vec![
                    MenuEntry::item(tr!("New connection…"), move |window, cx| {
                        let _ = w1.update(cx, |sb, cx| sb.new_profile(None, window, cx));
                    }),
                    MenuEntry::item(tr!("New folder…"), move |window, cx| {
                        let _ = w3.update(cx, |sb, cx| {
                            sb.with_ws(cx, |ws, cx| ws.group_dialog(None, None, window, cx))
                        });
                    }),
                    MenuEntry::item(tr!("New gateway…"), move |window, cx| {
                        let _ = w4.update(cx, |sb, cx| {
                            sb.with_ws(cx, |ws, cx| ws.gateway_dialog(None, None, window, cx))
                        });
                    }),
                ]
            }
        };

        context_menu(pos, entries, on_close).into_any_element()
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
        // Long names and addresses get cut with "…": show them whole on hover.
        let long = subtitle.chars().count() > 28 || item.name.chars().count() > 24;
        let full = format!("{}\n{}", item.name, subtitle);
        div()
            .id(id)
            .when(long, |d| d.tooltip(crate::ui::tooltip(full)))
            .relative()
            .flex_none()
            .mx(px(8.))
            .pl(px(10. + indent_px))
            .pr(px(8.))
            .py(px(5.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap(px(9.))
            .cursor_pointer()
            .when(selected, |d| {
                d.bg(to_hsla(t.surface_hover)).child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(5.))
                        .bottom(px(5.))
                        .w(px(2.))
                        .rounded_full()
                        .bg(to_hsla(t.accent)),
                )
            })
            .when(!selected, |d| d.hover(|d| d.bg(to_hsla(t.surface_hover).opacity(0.75))))
            .child(kind_icon(item.kind, item.color))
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
                            .font_family(mono_font())
                            .text_size(px(11.))
                            .text_color(to_hsla(t.muted))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(subtitle),
                    ),
            )
    }

    /// A gateway in the tree (or in the search results). In the tree it is a
    /// container like a folder: a click folds it, what hangs from it goes out
    /// through it, and things can be dropped on it. Double-click edits it.
    fn gateway_row(
        &self,
        i: usize,
        g: crate::gateway::Gateway,
        indent_px: f32,
        tree: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme();
        let collapsed = self.collapsed.contains(&g.id);
        let has_children = self.container_has_children(&g.id);
        let (gid_toggle, gid_drop) = (g.id.clone(), g.id.clone());
        let node_id = SelectedNode::Gateway(g.id.clone());
        let is_selected = self.selected_node.as_ref() == Some(&node_id);
        self.rows.borrow_mut().push((node_id.clone(), self.child_count.get()));
        let (sel_click, sel_right) = (node_id.clone(), node_id);
        let drag = DraggedNode::Gateway {
            id: g.id.clone(),
            label: g.name.clone(),
        };
        let color = g.color.as_deref().map(color_by_name).unwrap_or(t.accent);
        let (edit, menu) = (g.clone(), g.clone());
        let raw_subtitle = g.subtitle();
        let mut subtitle = raw_subtitle.clone();
        // VPN gateways: the tunnel's state, with a high-contrast dot (or hollow ring when off).
        let tunnel = g.kind.in_vm().then(|| crate::vmd::state(&g.id));
        let mut tip = format!("{}\n{}", g.name, raw_subtitle);
        let dot = tunnel.as_ref().map(|st| {
            let (label, indicator) = match st {
                crate::vmd::TunnelState::Up => (
                    tr!("connected"),
                    div().flex_none().size(px(7.)).rounded_full().bg(to_hsla(t.ansi[2])),
                ),
                crate::vmd::TunnelState::Connecting => (
                    tr!("connecting"),
                    div().flex_none().size(px(7.)).rounded_full().bg(to_hsla(t.ansi[3])),
                ),
                crate::vmd::TunnelState::Down(reason) => {
                    tip = tr!("{}\n{}\nStatus: {}", g.name, raw_subtitle, reason);
                    (
                        tr!("down"),
                        div().flex_none().size(px(7.)).rounded_full().bg(to_hsla(t.ansi[1])),
                    )
                }
                crate::vmd::TunnelState::Off => (
                    tr!("disconnected"),
                    div()
                        .flex_none()
                        .size(px(7.))
                        .rounded_full()
                        .border_1()
                        .border_color(to_hsla(t.muted).opacity(0.8)),
                ),
            };
            subtitle = tr!("{} · {label}", g.kind.label(), label = label);
            if !matches!(st, crate::vmd::TunnelState::Down(_)) {
                tip = tr!("{}\n{}\nStatus: {label}", g.name, raw_subtitle, label = label);
            }
            indicator
        });
        div()
            .id((if tree { "gateway" } else { "gateway-hit" }, i))
            .tooltip(crate::ui::tooltip(tip))
            .relative()
            .flex_none()
            .mx(px(8.))
            // In the tree the chevron starts where a folder's does.
            .pl(px(if tree { 8. } else { 10. } + indent_px))
            .pr(px(8.))
            .py(px(5.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap(px(9.))
            .cursor_pointer()
            .when(is_selected, |d| {
                d.bg(to_hsla(t.surface_hover)).child(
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
            .when(!is_selected, |d| {
                d.hover(|d| d.bg(to_hsla(t.surface_hover).opacity(0.75)))
            })
            .border_1()
            .border_color(gpui::transparent_black())
            .when(tree, |d| {
                d.drag_over::<DraggedNode>(move |s, _, _, _| {
                    s.bg(to_hsla(t.accent).opacity(0.14))
                        .border_color(to_hsla(t.accent).opacity(0.55))
                })
                .on_drop(cx.listener(move |sb, d: &DraggedNode, _, cx| {
                    sb.handle_drop(d, Some(gid_drop.clone()), cx);
                }))
                // Pulled in so the icon lines up with a folder's (rows of
                // folders have a narrower gap).
                .child(div().flex_none().mr(px(-3.)).child(expander(collapsed, has_children)))
            })
            .child(crate::ui::icon("gateway", 14.5, to_hsla(color)))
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
                            .child(g.name.clone()),
                    )
                    .child(
                        div()
                            .font_family(mono_font())
                            .text_size(px(11.))
                            .text_color(to_hsla(t.muted))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(subtitle),
                    ),
            )
            .when_some(dot, |d, dot| d.child(dot))
            .on_click(cx.listener(move |sb, ev: &ClickEvent, window, cx| {
                cx.stop_propagation();
                sb.selected_node = Some(sel_click.clone());
                sb.menu = None;
                // A click folds it like a folder; the second click of a
                // double-click undoes that and opens the editor.
                if tree && ev.click_count() <= 2 {
                    sb.toggle_folder(&gid_toggle);
                }
                if ev.click_count() >= 2 {
                    let g = edit.clone();
                    sb.with_ws(cx, |ws, cx| ws.gateway_dialog(Some(g), None, window, cx));
                } else {
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |sb, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    sb.selected_node = Some(sel_right.clone());
                    sb.menu = Some((ContextTarget::Gateway(Box::new(menu.clone())), ev.position));
                    cx.notify();
                }),
            )
            .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
            .into_any_element()
    }

    fn profile_row(&self, i: usize, item: &Item, indent_px: f32, cx: &mut Context<Self>) -> AnyElement {
        let node_id = match &item.profile {
            Some(p) => SelectedNode::Profile(p.id.clone()),
            None => SelectedNode::SshHost(item.name.clone()),
        };
        let is_selected = self.selected_node.as_ref() == Some(&node_id);
        self.rows.borrow_mut().push((node_id.clone(), self.child_count.get()));
        let open_item = item.clone();
        let ctx_target = match &item.profile {
            Some(p) => ContextTarget::Profile(Box::new(p.clone())),
            None => ContextTarget::SshHost(Box::new(item.clone())),
        };
        let sel_click = node_id.clone();
        let sel_right = node_id;

        let base = self
            .row(("item", i), item, is_selected, indent_px, false)
            .on_click(cx.listener(move |sb, ev: &ClickEvent, window, cx| {
                cx.stop_propagation();
                sb.selected_node = Some(sel_click.clone());
                sb.menu = None;
                if ev.click_count() >= 2 {
                    sb.open(&open_item, window, cx);
                } else {
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |sb, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    sb.selected_node = Some(sel_right.clone());
                    sb.menu = Some((ctx_target.clone(), ev.position));
                    cx.notify();
                }),
            );

        if let Some(p) = &item.profile {
            let drag = DraggedNode::Profile {
                id: p.id.clone(),
                label: p.name.clone(),
            };
            base.on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                .into_any_element()
        } else {
            base.into_any_element()
        }
    }

    /// The row of folder `g` at `depth` in the tree.
    fn folder_row(&self, g: Group, depth: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = theme();
        let collapsed = self.collapsed.contains(&g.id);
        let has_children = self.container_has_children(&g.id);
        let is_selected = self.selected_node.as_ref() == Some(&SelectedNode::Folder(g.id.clone()));
        let total = self.totals.get(&g.id).copied().unwrap_or(0);
        let indent = (depth as f32) * 14.0;
        let gid_toggle = g.id.clone();
        let gid_drop = g.id.clone();
        let g_ctx = g.clone();
        let drag_folder = DraggedNode::Folder {
            id: g.id.clone(),
            label: g.name.clone(),
        };

        let folder_row = div()
            .id(SharedString::from(format!("folder-{}", g.id)))
            .relative()
            .flex_none()
            .mx(px(8.))
            .pl(px(8. + indent))
            .pr(px(9.))
            .h(px(28.))
            .rounded(px(6.))
            .border_1()
            .border_color(gpui::transparent_black())
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .when(is_selected, |d| {
                d.bg(to_hsla(t.surface_hover)).child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(5.))
                        .bottom(px(5.))
                        .w(px(2.))
                        .rounded_full()
                        .bg(to_hsla(t.accent)),
                )
            })
            .when(!is_selected, |d| {
                d.hover(|d| d.bg(to_hsla(t.surface_hover).opacity(0.75)))
            })
            .drag_over::<DraggedNode>(move |s, _, _, _| {
                s.bg(to_hsla(t.accent).opacity(0.14))
                    .border_color(to_hsla(t.accent).opacity(0.55))
            })
            .on_drop(cx.listener(move |sb, d: &DraggedNode, _, cx| {
                sb.handle_drop(d, Some(gid_drop.clone()), cx);
            }))
            .on_drag(drag_folder, |d, _, _, cx| cx.new(|_| d.clone()))
            .child(expander(collapsed, has_children))
            .child(crate::ui::icon(
                "folder",
                13.5,
                if collapsed { to_hsla(t.muted) } else { to_hsla(t.accent) },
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
                    .font_family(mono_font())
                    .text_size(px(11.))
                    .text_color(to_hsla(t.muted))
                    .child(total.to_string()),
            )
            .on_click(cx.listener(move |sb, _, _, cx| {
                cx.stop_propagation();
                sb.selected_node = Some(SelectedNode::Folder(gid_toggle.clone()));
                sb.menu = None;
                sb.toggle_folder(&gid_toggle);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |sb, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    sb.selected_node = Some(SelectedNode::Folder(g_ctx.id.clone()));
                    sb.menu = Some((ContextTarget::Folder(g_ctx.clone()), ev.position));
                    cx.notify();
                }),
            );
        self.rows
            .borrow_mut()
            .push((SelectedNode::Folder(g.id.clone()), self.child_count.get()));
        folder_row.into_any_element()
    }

    /// The connections tree (see [`tree_rows`]).
    fn render_tree(&self, list: &mut Stateful<Div>, cx: &mut Context<Self>) {
        let parents: Vec<&str> = self
            .items
            .iter()
            .map(|i| {
                // Local shells at the root have their own section.
                if i.group == UNGROUPED && i.kind == KindTag::Local {
                    ""
                } else {
                    i.group.as_str()
                }
            })
            .collect();
        let rows = tree_rows(&self.groups, &self.gateways, &parents, &self.collapsed);
        // With folders or gateways about, a connection's icon lines up with
        // theirs (past their chevron) at every level.
        let shift = if self.groups.is_empty() && self.gateways.is_empty() {
            0.
        } else {
            15.5
        };
        for (node, depth) in rows {
            let indent = depth as f32 * 14.0;
            let row = match node {
                TreeNode::Folder(i) => self.folder_row(self.groups[i].clone(), depth, cx),
                TreeNode::Gateway(i) => self.gateway_row(i, self.gateways[i].clone(), indent, true, cx),
                TreeNode::Item(i) => self.profile_row(i, &self.items[i].clone(), indent + shift, cx),
            };
            *list = self.counted(std::mem::replace(list, div().id("tmp"))).child(row);
        }
    }

    /// Whether anything hangs from the folder or gateway `id`.
    fn container_has_children(&self, id: &str) -> bool {
        self.groups.iter().any(|c| c.parent.as_deref() == Some(id))
            || self.gateways.iter().any(|g| g.group.as_deref() == Some(id))
            || self.items.iter().any(|i| i.group == id)
    }
}

/// A row of the connections tree: an index into the folders, gateways or
/// connections of the sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TreeNode {
    Folder(usize),
    Gateway(usize),
    Item(usize),
}

/// The rows of the connections tree, in order, with their depth. At each
/// level come the folders, then the gateways, then the connections;
/// `item_parents[i]` is the container of connection `i` ([`UNGROUPED`] at
/// the root; anything else that is not a container leaves it out). What
/// hangs from a collapsed container is not shown. A container whose parent
/// does not exist, or whose parents loop, is shown at the root, so nothing
/// is ever lost from the tree.
fn tree_rows(
    groups: &[Group],
    gateways: &[crate::gateway::Gateway],
    item_parents: &[&str],
    collapsed: &HashSet<String>,
) -> Vec<(TreeNode, usize)> {
    struct Walk<'a> {
        groups: &'a [Group],
        gateways: &'a [crate::gateway::Gateway],
        item_parents: &'a [&'a str],
        collapsed: &'a HashSet<String>,
        valid: HashSet<&'a str>,
        reached: HashSet<&'a str>,
        out: Vec<(TreeNode, usize)>,
    }
    impl<'a> Walk<'a> {
        fn parent_of(&self, parent: Option<&'a str>, id: &str) -> Option<&'a str> {
            parent.filter(|p| *p != id && self.valid.contains(p))
        }
        /// Container `id` (already shown as `node` unless `hidden`) and what hangs from it.
        fn container(&mut self, node: TreeNode, id: &'a str, depth: usize, hidden: bool) {
            if !self.reached.insert(id) {
                return;
            }
            if !hidden {
                self.out.push((node, depth));
            }
            let hidden = hidden || self.collapsed.contains(id);
            self.level(Some(id), depth + 1, hidden);
        }
        fn level(&mut self, parent: Option<&'a str>, depth: usize, hidden: bool) {
            for (i, g) in self.groups.iter().enumerate() {
                if self.parent_of(g.parent.as_deref(), &g.id) == parent {
                    self.container(TreeNode::Folder(i), &g.id, depth, hidden);
                }
            }
            for (i, g) in self.gateways.iter().enumerate() {
                if self.parent_of(g.group.as_deref(), &g.id) == parent {
                    self.container(TreeNode::Gateway(i), &g.id, depth, hidden);
                }
            }
            if hidden {
                return;
            }
            for (i, p) in self.item_parents.iter().enumerate() {
                let here = match parent {
                    Some(c) => *p == c,
                    None => *p == UNGROUPED,
                };
                if here {
                    self.out.push((TreeNode::Item(i), depth));
                }
            }
        }
    }
    let mut w = Walk {
        groups,
        gateways,
        item_parents,
        collapsed,
        valid: groups
            .iter()
            .map(|g| g.id.as_str())
            .chain(gateways.iter().map(|g| g.id.as_str()))
            .collect(),
        reached: HashSet::new(),
        out: Vec::new(),
    };
    w.level(None, 0, false);
    // Loops of parents never reach the root: show them there.
    for (i, g) in groups.iter().enumerate() {
        w.container(TreeNode::Folder(i), &g.id, 0, false);
    }
    for (i, g) in gateways.iter().enumerate() {
        w.container(TreeNode::Gateway(i), &g.id, 0, false);
    }
    w.out
}

/// The chevron that opens or closes a folder or gateway; an empty one has
/// nothing to open, so it gets a blank of the same width instead.
fn expander(collapsed: bool, has_children: bool) -> AnyElement {
    if has_children {
        crate::ui::icon(
            if collapsed { "chevron-right" } else { "chevron-down" },
            11.5,
            to_hsla(theme().muted),
        )
        .into_any_element()
    } else {
        div().flex_none().w(px(11.5)).into_any_element()
    }
}

/// Direct monochrome protocol icon without decorative box clutter.
fn kind_icon(kind: KindTag, color: Rgb) -> Svg {
    crate::ui::icon(kind.icon(), 14.5, to_hsla(color))
}

impl Render for Sidebar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        let filtering = !self.query.is_empty();
        self.child_count.set(0);
        self.rows.borrow_mut().clear();
        let mut list = div()
            .id("hostlist")
            .track_focus(&self.focus)
            .track_scroll(&self.scroll)
            .on_key_down(cx.listener(Self::on_tree_key))
            .capture_any_mouse_down(cx.listener(|sb, _, window, _| window.focus(&sb.focus)))
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .py(px(4.))
            .gap(px(2.))
            .on_click(cx.listener(|sb, _, _, cx| {
                sb.selected_node = None;
                sb.menu = None;
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|sb, ev: &MouseDownEvent, _, cx| {
                    sb.menu = Some((ContextTarget::Root, ev.position));
                    cx.notify();
                }),
            );

        if filtering {
            let vis = self.visible();
            for (i, item) in vis.iter().enumerate() {
                let it = item.clone();
                list = self
                    .counted(list)
                    .child(
                        self.row(("hit", i), item, i == self.selected, 0.0, true)
                            .on_click(cx.listener(move |sb, _, window, cx| {
                                cx.stop_propagation();
                                sb.open(&it, window, cx);
                            })),
                    );
            }
            let q = self.query.to_lowercase();
            let matching_gws: Vec<crate::gateway::Gateway> = self
                .gateways
                .iter()
                .filter(|g| {
                    g.name.to_lowercase().contains(&q)
                        || g.subtitle().to_lowercase().contains(&q)
                        || g.kind.label().to_lowercase().contains(&q)
                })
                .cloned()
                .collect();
            if !matching_gws.is_empty() {
                list = self.counted(list).child(
                    div()
                        .px(px(16.))
                        .pt(px(8.))
                        .pb(px(2.))
                        .font_family(mono_font())
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_hsla(t.muted))
                        .child(tr!("GATEWAYS")),
                );
                for (i, g) in matching_gws.into_iter().enumerate() {
                    let row = self.gateway_row(10_000 + i, g, 0.0, false, cx);
                    list = self.counted(list).child(row);
                }
            }
            if vis.is_empty()
                && !self.gateways.iter().any(|g| {
                    g.name.to_lowercase().contains(&q)
                        || g.subtitle().to_lowercase().contains(&q)
                        || g.kind.label().to_lowercase().contains(&q)
                })
            {
                list = self.counted(list).child(
                    div()
                        .px(px(14.))
                        .py(px(10.))
                        .text_size(px(12.))
                        .text_color(to_hsla(t.muted))
                        .child(tr!("Press Return to connect over SSH to “{}”", self.query)),
                );
            }
        } else {
            let default_shell = crate::settings::effective_default_shell();
            let root_locals: Vec<(usize, Item)> = self
                .items
                .iter()
                .enumerate()
                .filter(|(_, i)| i.group == UNGROUPED && i.kind == KindTag::Local)
                .map(|(i, x)| (i, x.clone()))
                .collect();
            let covers_default = root_locals.iter().any(|(_, item)| {
                item.profile
                    .as_ref()
                    .is_some_and(|p| p.is_plain_default_shell(&default_shell))
            });

            if !root_locals.is_empty() {
                list = self.counted(list).child(
                    div()
                        .id("local-section-header")
                        .flex_none()
                        .mx(px(8.))
                        .mt(px(2.))
                        .px(px(8.))
                        .h(px(24.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|sb, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                sb.menu = Some((ContextTarget::LocalSection, ev.position));
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_hsla(t.muted))
                                .child(tr!("LOCAL")),
                        ),
                );
            }

            if root_locals.is_empty() || !covers_default {
                list = self.counted(list).child(
                    self.row(
                        "local",
                        &Item {
                            name: tr!("Local terminal").into(),
                            subtitle: default_shell,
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
                    .active(|d| d.bg(to_hsla(t.accent).opacity(0.16)))
                    .on_click(cx.listener(|sb, _, window, cx| {
                        cx.stop_propagation();
                        sb.selected_node = None;
                        sb.menu = None;
                        sb.with_ws(cx, |ws, cx| ws.open_tab(Launch::local(), window, cx));
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|sb, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            sb.selected_node = None;
                            sb.menu = Some((ContextTarget::Local, ev.position));
                            cx.notify();
                        }),
                    ),
                );
            }

            for (i, item) in root_locals {
                let open_item = item.clone();
                let mut row = self
                    .row(("local-prof", i), &item, false, 0.0, false)
                    .active(|d| d.bg(to_hsla(t.accent).opacity(0.16)))
                    .on_click(cx.listener(move |sb, _, window, cx| {
                        cx.stop_propagation();
                        sb.selected_node = None;
                        sb.menu = None;
                        sb.open(&open_item, window, cx);
                        cx.notify();
                    }));
                if let Some(p) = item.profile.clone() {
                    let drag = DraggedNode::Profile {
                        id: p.id.clone(),
                        label: p.name.clone(),
                    };
                    row = row
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |sb, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                sb.selected_node = None;
                                sb.menu = Some((ContextTarget::LocalProfile(Box::new(p.clone())), ev.position));
                                cx.notify();
                            }),
                        )
                        .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()));
                }
                list = self.counted(list).child(row);
            }

            // Root "CONEXIONES" header — drop zone for moving folders/profiles back to root.
            let root_profiles: Vec<(usize, Item)> = self
                .items
                .iter()
                .enumerate()
                .filter(|(_, i)| i.group == UNGROUPED && i.kind != KindTag::Local)
                .map(|(i, x)| (i, x.clone()))
                .collect();

            if !self.groups.is_empty() || !root_profiles.is_empty() || !self.gateways.is_empty() {
                list = self.counted(list).child(
                    div()
                        .id("connections-root-header")
                        .flex_none()
                        .mx(px(8.))
                        .mt(px(10.))
                        .px(px(8.))
                        .h(px(26.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .flex()
                        .items_center()
                        .drag_over::<DraggedNode>(move |s, _, _, _| {
                            s.bg(to_hsla(t.accent).opacity(0.18))
                                .border_color(to_hsla(t.accent).opacity(0.55))
                        })
                        .on_drop(cx.listener(|sb, d: &DraggedNode, _, cx| {
                            sb.handle_drop(d, None, cx);
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|sb, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                sb.menu = Some((ContextTarget::Root, ev.position));
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_hsla(t.muted))
                                .child(tr!("CONNECTIONS")),
                        ),
                );
            }

            // The tree: folders and gateways (containers), then connections.
            self.render_tree(&mut list, cx);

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
                list = self.counted(list).child(
                    div()
                        .id("ssh-config-header")
                        .flex_none()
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
                                .font_family(mono_font())
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_hsla(t.muted))
                                .child("~/.SSH/CONFIG"),
                        )
                        .child(
                            div()
                                .flex_none()
                                .font_family(mono_font())
                                .text_size(px(11.))
                                .text_color(to_hsla(t.muted))
                                .child(ssh_items.len().to_string()),
                        )
                        .on_click(cx.listener(|sb, _, _, cx| {
                            cx.stop_propagation();
                            sb.toggle_folder(SSH_CONFIG);
                            cx.notify();
                        })),
                );
                if !collapsed {
                    for (i, item) in ssh_items {
                        let row = self.profile_row(i, &item, 0.0, cx);
                        list = self.counted(list).child(row);
                    }
                }
            }
        }

        let footer_btn = |id: &'static str, icon_name: &'static str, label: &'static str| {
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .px(px(5.))
                .h(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(4.))
                .rounded(px(5.))
                .cursor_pointer()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(to_hsla(t.muted))
                .hover(|d| d.bg(to_hsla(t.surface_hover)).text_color(to_hsla(t.foreground)))
                .child(crate::ui::icon(icon_name, 12.5, to_hsla(t.muted)))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(label),
                )
        };
        // New things go into the selected folder or gateway.
        let selected_container = || match &self.selected_node {
            Some(SelectedNode::Folder(id) | SelectedNode::Gateway(id)) => Some(id.clone()),
            _ => None,
        };
        let (sel_f1, sel_f2, sel_f3) = (selected_container(), selected_container(), selected_container());
        let sep = || div().flex_none().w(px(1.)).h(px(14.)).bg(hairline(t));
        let footer = div()
            .flex_none()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(6.))
            .py(px(7.))
            .border_t_1()
            .border_color(hairline(t))
            .child(
                footer_btn("new-folder", "folder-plus", tr!("Folder"))
                    .tooltip(crate::ui::tooltip(tr!("New folder")))
                    .on_click(cx.listener(move |sb, _, window, cx| {
                        let parent = sel_f2.clone();
                        sb.with_ws(cx, |ws, cx| ws.group_dialog(None, parent, window, cx));
                    })),
            )
            .child(sep())
            .child(
                footer_btn("new-gateway", "gateway", "Gateway")
                    .tooltip(crate::ui::tooltip(tr!("New gateway: VPN, proxy or SSH jump")))
                    .on_click(cx.listener(move |sb, _, window, cx| {
                        let folder = sel_f3.clone();
                        sb.with_ws(cx, |ws, cx| ws.gateway_dialog(None, folder, window, cx));
                    })),
            )
            .child(sep())
            .child(
                footer_btn("new-profile", "server", tr!("Connection"))
                    .tooltip(crate::ui::tooltip(tr!("New connection")))
                    .on_click(cx.listener(move |sb, _, window, cx| sb.new_profile(sel_f1.clone(), window, cx))),
            );

        let search_bar = div()
            .relative()
            .flex()
            .items_center()
            .px(px(9.))
            .pt(px(9.))
            .pb(px(6.))
            .child(div().flex_1().min_w_0().child(self.search.clone()))
            .when(self.query.is_empty(), |d| {
                d.child(div().absolute().right(px(15.)).child(crate::ui::kbd("⌘P")))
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

        let menu = self
            .menu
            .clone()
            .map(|(target, pos)| self.render_context_menu(target, pos, cx));

        div()
            .w(px(crate::settings::get().sidebar_width))
            .flex_none()
            .h_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(crate::theme::chrome_bg(t))
            .border_r_1()
            .border_color(hairline(t))
            .on_key_down(cx.listener(|sb, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" && sb.menu.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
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
            .children(menu)
    }
}

#[cfg(test)]
mod tests {
    use super::{TreeNode, UNGROUPED, fuzzy, tree_rows, watch_signature};
    use crate::gateway::Gateway;
    use crate::profiles::Group;
    use std::collections::HashSet;

    fn folder(id: &str, parent: Option<&str>) -> Group {
        Group {
            id: id.into(),
            name: id.into(),
            parent: parent.map(Into::into),
            gateway: None,
        }
    }

    fn gateway(id: &str, group: Option<&str>) -> Gateway {
        let mut g = Gateway::missing(id);
        g.group = group.map(Into::into);
        g
    }

    fn closed(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn tree_orders_levels_and_depths() {
        use TreeNode::*;
        // f0 { f1 { item0 }, gw0 { item1 } }, gw1, item2
        let groups = [folder("f0", None), folder("f1", Some("f0"))];
        let gws = [gateway("gw0", Some("f0")), gateway("gw1", None)];
        let items = ["f1", "gw0", UNGROUPED];
        let rows = tree_rows(&groups, &gws, &items, &closed(&[]));
        assert_eq!(
            rows,
            vec![
                (Folder(0), 0),
                (Folder(1), 1),
                (Item(0), 2),
                (Gateway(0), 1),
                (Item(1), 2),
                (Gateway(1), 0),
                (Item(2), 0),
            ]
        );
    }

    #[test]
    fn closing_a_folder_hides_only_what_hangs_from_it() {
        use TreeNode::*;
        let groups = [folder("f0", None), folder("f1", Some("f0"))];
        let gws = [gateway("gw0", Some("f1")), gateway("gw1", None)];
        let items = ["gw0", "f0", UNGROUPED];
        let rows = tree_rows(&groups, &gws, &items, &closed(&["f0"]));
        assert_eq!(rows, vec![(Folder(0), 0), (Gateway(1), 0), (Item(2), 0)]);
        // A closed gateway hides its connections, not its siblings.
        let rows = tree_rows(&groups, &gws, &items, &closed(&["gw0"]));
        assert_eq!(
            rows,
            vec![
                (Folder(0), 0),
                (Folder(1), 1),
                (Gateway(0), 2),
                (Item(1), 1),
                (Gateway(1), 0),
                (Item(2), 0),
            ]
        );
    }

    #[test]
    fn broken_parents_end_up_at_the_root() {
        use TreeNode::*;
        // f0 and gw0 hang from each other; f1 from a folder that is gone.
        let groups = [folder("f0", Some("gw0")), folder("f1", Some("gone"))];
        let gws = [gateway("gw0", Some("f0"))];
        let items = ["gw0", "", UNGROUPED];
        let rows = tree_rows(&groups, &gws, &items, &closed(&[]));
        // Every container shows exactly once; the local shell ("") is left out.
        assert_eq!(
            rows,
            vec![
                (Folder(1), 0),
                (Item(2), 0),
                (Folder(0), 0),
                (Gateway(0), 1),
                (Item(0), 2)
            ]
        );
        // A folder that is its own parent is a root folder.
        let rows = tree_rows(&[folder("f0", Some("f0"))], &[], &["f0"], &closed(&[]));
        assert_eq!(rows, vec![(Folder(0), 0), (Item(0), 1)]);
    }

    #[test]
    fn fuzzy_matching() {
        assert!(fuzzy("pdb", "prod-db").is_some());
        assert!(fuzzy("xyz", "prod-db").is_none());
        assert!(fuzzy("prod", "prod-db").unwrap() < fuzzy("pdb", "prod-db").unwrap());
    }

    #[test]
    fn watch_signature_detects_changes() {
        let p = std::env::temp_dir().join(format!("rusty-watch-sig-{}.toml", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let missing = watch_signature(std::slice::from_ref(&p));
        std::fs::write(&p, "a = 1\n").unwrap();
        let created = watch_signature(std::slice::from_ref(&p));
        assert_ne!(missing, created);
        std::fs::write(&p, "a = 1234\n").unwrap();
        let edited = watch_signature(std::slice::from_ref(&p));
        assert_ne!(created, edited);
        let same = watch_signature(std::slice::from_ref(&p));
        assert_eq!(edited, same);
        let _ = std::fs::remove_file(&p);
    }
}
