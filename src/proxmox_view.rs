//! Interactive Proxmox VE Server / Cluster dashboard tab.
//!
//! Displays live cluster vs standalone topology, lists running and stopped
//! VMs/containers with their auto-detected video/console hardware, lets the
//! user start stopped machines (or "Start & connect"), open consoles in tabs
//! or splits, and save individual machines as linked profiles.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::profiles::{Profile, ProfileKind, Store, new_id};
use crate::proxmox::{
    ClusterSnapshot, ClusterTopology, ConsoleKind, ListError, PowerAction, ProxmoxAuth, ProxmoxMode, ProxmoxResource,
    ProxmoxTarget, ResolvedConsole, ResourceKind, VideoTag,
};
use crate::session::{LINK_CONNECTING, LINK_DOWN, LINK_UP, Link};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{Rgb, hairline, hairline_strong, mono_font, surface_elevated, theme, to_hsla};

pub enum ProxmoxViewEvent {
    OpenMachine { target: Box<ProxmoxTarget>, in_split: bool },
    ProfilesChanged,
}

impl EventEmitter<ProxmoxViewEvent> for ProxmoxView {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StatusFilter {
    All,
    Running,
    Stopped,
}

struct UntrustedPrompt {
    host: String,
    key_id: String,
    fingerprint: String,
    changed: bool,
}

pub struct ProxmoxView {
    target: ProxmoxTarget,
    link: Link,
    loading: bool,
    snapshot: Option<ClusterSnapshot>,
    error: Option<String>,
    notice: Option<(std::time::Instant, String)>,
    untrusted: Option<UntrustedPrompt>,
    /// Shown when no secret is stored in Keychain (or stored secret was rejected).
    needs_secret: bool,
    secret_input: Entity<TextInput>,
    save_secret: bool,
    session_secret: Option<String>,
    /// Filters.
    search: Entity<TextInput>,
    node_filter: Option<String>,
    status_filter: StatusFilter,
    show_incompatible: bool,
    /// `(node, vmid)` currently starting or stopping, mapped to whether to auto-connect when running.
    busy_vms: HashMap<(String, u32), bool>,
    /// Saved machine profile VMIDs already linked to this server (for visual feedback).
    saved_vmids: HashSet<(String, u32)>,
    req_seq: u64,
    _subs: Vec<Subscription>,
}

fn fmt_mem(used: Option<u64>, max: Option<u64>) -> Option<String> {
    let max = max.filter(|&m| m > 0)?;
    let gib = |b: u64| b as f64 / (1024.0 * 1024.0 * 1024.0);
    let mib = |b: u64| b as f64 / (1024.0 * 1024.0);
    let fmt = |b: u64| {
        if b >= 1024 * 1024 * 1024 {
            format!("{:.1} GB", gib(b))
        } else {
            format!("{:.0} MB", mib(b))
        }
    };
    match used {
        Some(u) if u > 0 => Some(format!("{} / {}", fmt(u), fmt(max))),
        _ => Some(fmt(max)),
    }
}

fn video_badge_color(tag: VideoTag, t: &crate::theme::Theme) -> Rgb {
    match tag {
        VideoTag::Serial | VideoTag::SerialHeadless | VideoTag::LxcTerminal | VideoTag::NodeShell => t.accent,
        VideoTag::NovncAndSerial => t.ansi[2],
        VideoTag::NovncQxl => t.ansi[3],
        VideoTag::NoConsole | VideoTag::Template => t.ansi[1],
        VideoTag::Novnc | VideoTag::AutoUnknown => t.foreground,
    }
}

impl ProxmoxView {
    pub fn new(target: ProxmoxTarget, link: Link, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new(tr!("Filter by name, VMID, node or video…"), cx));
        let secret_ph = match target.auth {
            ProxmoxAuth::ApiToken => tr!("API token secret"),
            ProxmoxAuth::Password => tr!("Password"),
        };
        let secret_input = cx.new(|cx| TextInput::new(secret_ph, cx).masked().revealable());

        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(&search, window, |_v, input, ev: &InputEvent, _, cx| {
            match ev {
                InputEvent::Cancel => {
                    input.update(cx, |i, cx| {
                        i.set_text("");
                        cx.notify();
                    });
                }
                InputEvent::Changed => {}
                _ => return,
            }
            cx.notify();
        }));
        subs.push(
            cx.subscribe_in(&secret_input, window, |v, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::Submit) {
                    v.submit_secret(window, cx);
                } else if matches!(ev, InputEvent::Changed) && v.error.take().is_some() {
                    cx.notify();
                }
            }),
        );

        let mut this = Self {
            target,
            link,
            loading: false,
            snapshot: None,
            error: None,
            notice: None,
            untrusted: None,
            needs_secret: false,
            secret_input,
            save_secret: true,
            session_secret: None,
            search,
            node_filter: None,
            status_filter: StatusFilter::All,
            show_incompatible: false,
            busy_vms: HashMap::new(),
            saved_vmids: HashSet::new(),
            req_seq: 0,
            _subs: subs,
        };
        this.refresh_saved_vmids();
        this.refresh(window, cx);
        this
    }

    fn refresh_saved_vmids(&mut self) {
        self.saved_vmids.clear();
        let Ok(store) = Store::load() else { return };
        for p in &store.profiles {
            if let ProfileKind::Proxmox {
                mode: ProxmoxMode::Machine,
                server_id,
                host,
                node,
                vmid: Some(id),
                ..
            } = &p.kind
            {
                let same_server = (self.target.server_id.is_some() && *server_id == self.target.server_id)
                    || (!host.is_empty() && host.eq_ignore_ascii_case(&self.target.host));
                if same_server {
                    self.saved_vmids.insert((node.clone(), *id));
                }
            }
        }
    }

    fn show_notice(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        let msg = text.into();
        let until = std::time::Instant::now() + Duration::from_millis(2400);
        self.notice = Some((until, msg.clone()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(2400)).await;
            let _ = this.update(cx, |v, cx| {
                if v.notice.as_ref().is_some_and(|(u, _)| *u == until) {
                    v.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn submit_secret(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.secret_input.read(cx).text().trim().to_string();
        if s.is_empty() {
            self.error = Some(tr!("Enter the API token secret or password.").into());
            cx.notify();
            return;
        }
        self.session_secret = Some(s.clone());
        if self.save_secret
            && let Some(id) = self
                .target
                .keychain_id
                .clone()
                .or_else(|| self.target.server_id.clone())
        {
            let _ = crate::keychain::try_set(&id, &s);
            self.target.keychain_id = Some(id);
        }
        self.needs_secret = false;
        self.error = None;
        self.refresh(window, cx);
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.req_seq = self.req_seq.wrapping_add(1);
        let req_id = self.req_seq;
        self.loading = true;
        self.error = None;
        self.untrusted = None;
        crate::session::set_link(&self.link, LINK_CONNECTING);
        cx.notify();

        let target = self.target.clone();
        let cached_secret = self.session_secret.clone();
        let (tx, rx) = flume::bounded(1);
        crate::ssh::runtime().spawn(async move {
            let secret = match cached_secret {
                Some(s) if !s.is_empty() => s,
                _ => crate::keychain::get_async(target.keychain_id.clone())
                    .await
                    .unwrap_or_default(),
            };
            if secret.is_empty() {
                let _ = tx.send(Err(None));
                return;
            }
            let res = crate::proxmox::discover_cluster(
                &target.host,
                target.port,
                &target.fallback_hosts,
                target.auth,
                &target.user,
                &secret,
                target.gateway.as_ref(),
                true,
            )
            .await;
            let _ = tx.send(res.map(|s| (s, secret)).map_err(Some));
        });

        cx.spawn_in(window, async move |this, cx| {
            let Ok(res) = rx.recv_async().await else { return };
            let _ = this.update_in(cx, |v, window, cx| {
                if v.req_seq != req_id {
                    return;
                }
                v.loading = false;
                match res {
                    Ok((snap, used_secret)) => {
                        v.session_secret = Some(used_secret);
                        v.needs_secret = false;
                        v.error = None;
                        v.untrusted = None;
                        crate::session::set_link(&v.link, LINK_UP);
                        // Persist discovered cluster failover node IPs if this is a saved Server profile.
                        if !snap.fallback_hosts.is_empty() {
                            v.target.fallback_hosts = snap.fallback_hosts.clone();
                            if let Some(sid) = v.target.server_id.clone() {
                                let fbs = snap.fallback_hosts.clone();
                                cx.background_executor()
                                    .spawn(async move {
                                        if let Ok(mut st) = Store::load()
                                            && st.update_proxmox_fallbacks(&sid, fbs)
                                        {
                                            let _ = st.save();
                                        }
                                    })
                                    .detach();
                            }
                        }
                        v.snapshot = Some(snap);
                    }
                    Err(None) => {
                        v.needs_secret = true;
                        crate::session::set_link(&v.link, LINK_DOWN);
                        v.secret_input.read(cx).focus(window);
                    }
                    Err(Some(ListError::UntrustedCert {
                        host,
                        key_id,
                        fingerprint,
                        changed,
                    })) => {
                        crate::session::set_link(&v.link, LINK_DOWN);
                        v.untrusted = Some(UntrustedPrompt {
                            host,
                            key_id,
                            fingerprint,
                            changed,
                        });
                    }
                    Err(Some(ListError::Other(msg))) => {
                        crate::session::set_link(&v.link, LINK_DOWN);
                        v.error = Some(msg);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn trust_cert_and_retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(u) = self.untrusted.take() else { return };
        if let Err(e) = crate::proxmox::trust_host_fingerprint(
            self.target.gateway.as_ref(),
            &u.host,
            self.target.port,
            &u.fingerprint,
        ) {
            self.error = Some(format!("{e:#}"));
            cx.notify();
            return;
        }
        self.refresh(window, cx);
    }

    fn open_console(&mut self, res: &ProxmoxResource, console: ConsoleKind, in_split: bool, cx: &mut Context<Self>) {
        let mut machine = self.target.machine_target(res, console);
        if let Some(snap) = &self.snapshot
            && !snap.active_host.is_empty()
        {
            machine.host = snap.active_host.clone();
        }
        cx.emit(ProxmoxViewEvent::OpenMachine {
            target: Box::new(machine),
            in_split,
        });
    }

    fn open_node_shell(&mut self, node: String, in_split: bool, cx: &mut Context<Self>) {
        let res = ProxmoxResource {
            node: node.clone(),
            resource: ResourceKind::Node,
            vmid: None,
            name: node,
            status: "online".into(),
            template: false,
            cpu: None,
            mem: None,
            maxmem: None,
            probe: crate::proxmox::probe_for_node(),
        };
        self.open_console(&res, ConsoleKind::Terminal, in_split, cx);
    }

    fn trigger_power(
        &mut self,
        res: ProxmoxResource,
        action: PowerAction,
        auto_connect: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(vmid) = res.vmid else { return };
        let key = (res.node.clone(), vmid);
        if self.busy_vms.contains_key(&key) {
            return;
        }
        self.busy_vms.insert(key.clone(), auto_connect);
        self.error = None;
        cx.notify();

        let target = self.target.clone();
        let cached_secret = self.session_secret.clone();
        let node = res.node.clone();
        let kind = res.resource;
        let (tx, rx) = flume::bounded(1);
        crate::ssh::runtime().spawn(async move {
            let secret = match cached_secret {
                Some(s) if !s.is_empty() => s,
                _ => crate::keychain::get_async(target.keychain_id.clone())
                    .await
                    .unwrap_or_default(),
            };
            let act = crate::proxmox::power_action(
                &target.host,
                target.port,
                &target.fallback_hosts,
                target.auth,
                &target.user,
                &secret,
                target.gateway.as_ref(),
                kind,
                &node,
                vmid,
                action,
            )
            .await;
            if let Err(e) = act {
                let _ = tx.send(Err(e));
                return;
            }
            if matches!(action, PowerAction::Start | PowerAction::Resume) {
                let wait = crate::proxmox::wait_until_running(
                    &target.host,
                    target.port,
                    &target.fallback_hosts,
                    target.auth,
                    &target.user,
                    &secret,
                    target.gateway.as_ref(),
                    kind,
                    &node,
                    vmid,
                    Duration::from_secs(45),
                )
                .await;
                let _ = tx.send(wait);
            } else {
                let _ = tx.send(Ok(()));
            }
        });

        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = rx.recv_async().await else { return };
            let _ = this.update_in(cx, |v, window, cx| {
                v.busy_vms.remove(&key);
                match result {
                    Ok(()) => match action {
                        PowerAction::Start | PowerAction::Resume => {
                            if let Some(snap) = &mut v.snapshot
                                && let Some(item) = snap
                                    .resources
                                    .iter_mut()
                                    .find(|r| r.node == res.node && r.vmid == res.vmid)
                            {
                                item.status = "running".into();
                            }
                            if auto_connect {
                                v.open_console(&res, ConsoleKind::Auto, false, cx);
                            } else {
                                v.show_notice(tr!("Started “{}”.", res.name), cx);
                            }
                        }
                        PowerAction::Shutdown => {
                            v.show_notice(tr!("Sent shutdown signal to “{}”.", res.name), cx);
                            v.refresh(window, cx);
                        }
                        PowerAction::Reboot => {
                            v.show_notice(tr!("Rebooting “{}”…", res.name), cx);
                            v.refresh(window, cx);
                        }
                    },
                    Err(ListError::Other(e)) => {
                        v.error = Some(e);
                    }
                    Err(ListError::UntrustedCert {
                        host,
                        key_id,
                        fingerprint,
                        changed,
                    }) => {
                        v.untrusted = Some(UntrustedPrompt {
                            host,
                            key_id,
                            fingerprint,
                            changed,
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_as_machine_profile(&mut self, res: &ProxmoxResource, cx: &mut Context<Self>) {
        let Some(vmid) = res.vmid else { return };
        let linked = self.target.server_id.clone();
        let parent_group = linked
            .as_deref()
            .and_then(|sid| Store::load().ok()?.profiles.into_iter().find(|p| p.id == sid)?.group);
        let profile = Profile {
            id: new_id("p"),
            name: res.name.clone(),
            group: parent_group,
            color: None,
            login_script: Vec::new(),
            terminal: Default::default(),
            gateway: None,
            kind: ProfileKind::Proxmox {
                mode: ProxmoxMode::Machine,
                host: if linked.is_some() {
                    String::new()
                } else {
                    self.target.host.clone()
                },
                port: self.target.port,
                fallback_hosts: if linked.is_some() {
                    Vec::new()
                } else {
                    self.target.fallback_hosts.clone()
                },
                server_id: linked,
                node: res.node.clone(),
                resource: res.resource,
                vmid: Some(vmid),
                console: ConsoleKind::Auto,
                auto_start: false,
                auth: self.target.auth,
                user: if self.target.server_id.is_some() {
                    String::new()
                } else {
                    self.target.user.clone()
                },
                save_password: false,
                vnc_options: self.target.vnc_options.clone(),
            },
        };
        let save_res = Store::load().and_then(|mut s| {
            s.upsert(profile.clone());
            s.save()
        });
        match save_res {
            Ok(()) => {
                self.saved_vmids.insert((res.node.clone(), vmid));
                cx.emit(ProxmoxViewEvent::ProfilesChanged);
                self.show_notice(tr!("Saved profile “{}”.", res.name), cx);
            }
            Err(e) => {
                self.error = Some(tr!("Couldn't save: {e}", e = e));
                cx.notify();
            }
        }
    }

    fn render_machine_row(&self, res: &ProxmoxResource, show_node: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = theme();
        let vmid = res.vmid.unwrap_or(0);
        let key = (res.node.clone(), vmid);
        let busy = self.busy_vms.contains_key(&key);
        let running = res.status == "running";
        let paused = res.status == "paused";
        let compat = res.probe.compatible;
        let already_saved = self.saved_vmids.contains(&key);

        let status_dot = if busy {
            to_hsla(t.ansi[3])
        } else if running {
            to_hsla(t.ansi[2])
        } else if paused {
            to_hsla(t.ansi[3])
        } else {
            to_hsla(t.muted).opacity(0.45)
        };

        let badge_col = to_hsla(video_badge_color(res.probe.tag, t));
        let mut meta_parts: Vec<String> = Vec::new();
        if show_node {
            meta_parts.push(res.node.clone());
        }
        if !res.probe.detail.is_empty() {
            meta_parts.push(res.probe.detail.clone());
        }
        if running {
            if let Some(cpu) = res.cpu {
                meta_parts.push(format!("CPU {:.0}%", cpu * 100.0));
            }
            if let Some(mem) = fmt_mem(res.mem, res.maxmem) {
                meta_parts.push(format!("RAM {mem}"));
            }
        } else if busy {
            meta_parts.push(tr!("Starting… waiting for VM to boot").into());
        } else if paused {
            meta_parts.push(tr!("Paused").into());
        } else {
            meta_parts.push(tr!("Stopped").into());
        }

        let r_connect = res.clone();
        let r_alt = res.clone();
        let r_start = res.clone();
        let r_start_con = res.clone();
        let r_shutdown = res.clone();
        let r_reboot = res.clone();
        let r_save = res.clone();
        let row_id = SharedString::from(format!("pve-vm-{}-{vmid}", res.node));

        div()
            .id(row_id)
            .px(px(14.))
            .py(px(10.))
            .rounded(px(10.))
            .bg(to_hsla(t.surface))
            .border_1()
            .border_color(hairline(t))
            .when(!compat, |d| d.opacity(0.65))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().flex_none().size(px(8.)).rounded_full().bg(status_dot))
                    .child(
                        div()
                            .flex_none()
                            .w(px(36.))
                            .py(px(2.))
                            .rounded(px(5.))
                            .bg(to_hsla(t.surface_hover))
                            .flex()
                            .justify_center()
                            .font_family(mono_font())
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_hsla(t.muted))
                            .child(res.resource.short()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(44.))
                            .font_family(mono_font())
                            .text_size(px(12.))
                            .text_color(to_hsla(t.muted))
                            .child(vmid.to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_hsla(t.foreground))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .child(res.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .px(px(6.))
                                            .py(px(1.))
                                            .rounded(px(5.))
                                            .bg(to_hsla(t.background))
                                            .border_1()
                                            .border_color(badge_col.opacity(0.35))
                                            .font_family(mono_font())
                                            .text_size(px(10.5))
                                            .text_color(badge_col)
                                            .child(res.probe.tag.badge()),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(to_hsla(t.muted))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(meta_parts.join(" · ")),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(!compat, |d| {
                        d.child(
                            div()
                                .px(px(8.))
                                .text_size(px(11.5))
                                .text_color(to_hsla(t.muted))
                                .child(tr!("Not connectable")),
                        )
                    })
                    .when(compat && busy, |d| {
                        d.child(
                            div()
                                .px(px(10.))
                                .py(px(5.))
                                .rounded(px(7.))
                                .bg(to_hsla(t.surface_hover))
                                .text_size(px(12.))
                                .text_color(to_hsla(t.ansi[3]))
                                .child(tr!("Starting…")),
                        )
                    })
                    .when(compat && !busy && running, |d| {
                        let primary_lbl = res.probe.primary.map(ResolvedConsole::label).unwrap_or("Auto");
                        let connect_label = tr!("Connect · {mode}", mode = primary_lbl);
                        d.when_some(res.probe.secondary, |d, sec| {
                            let r_alt = r_alt.clone();
                            d.child(
                                crate::ui::btn(
                                    SharedString::from(format!("pve-alt-{}-{vmid}", res.node)),
                                    sec.label(),
                                    crate::ui::ButtonKind::Secondary,
                                )
                                .on_click(cx.listener(
                                    move |v, ev: &ClickEvent, _, cx| {
                                        v.open_console(&r_alt, sec.as_kind(), ev.modifiers().alt, cx);
                                    },
                                )),
                            )
                        })
                        .child(
                            crate::ui::btn(
                                SharedString::from(format!("pve-con-{}-{vmid}", res.node)),
                                connect_label,
                                crate::ui::ButtonKind::Primary,
                            )
                            .on_click(cx.listener(move |v, ev: &ClickEvent, _, cx| {
                                v.open_console(&r_connect, ConsoleKind::Auto, ev.modifiers().alt, cx);
                            })),
                        )
                        .child(
                            crate::ui::btn(
                                SharedString::from(format!("pve-reboot-{}-{vmid}", res.node)),
                                tr!("Reboot"),
                                crate::ui::ButtonKind::Ghost,
                            )
                            .on_click(cx.listener(move |v, _, window, cx| {
                                v.trigger_power(r_reboot.clone(), PowerAction::Reboot, false, window, cx);
                            })),
                        )
                        .child(
                            crate::ui::btn(
                                SharedString::from(format!("pve-down-{}-{vmid}", res.node)),
                                tr!("Shutdown"),
                                crate::ui::ButtonKind::Ghost,
                            )
                            .on_click(cx.listener(move |v, _, window, cx| {
                                v.trigger_power(r_shutdown.clone(), PowerAction::Shutdown, false, window, cx);
                            })),
                        )
                    })
                    .when(compat && !busy && !running, |d| {
                        let act = if paused {
                            PowerAction::Resume
                        } else {
                            PowerAction::Start
                        };
                        d.child(
                            crate::ui::btn(
                                SharedString::from(format!("pve-start-{}-{vmid}", res.node)),
                                if paused { tr!("Resume") } else { tr!("Start") },
                                crate::ui::ButtonKind::Secondary,
                            )
                            .on_click(cx.listener(move |v, _, window, cx| {
                                v.trigger_power(r_start.clone(), act, false, window, cx);
                            })),
                        )
                        .child(
                            crate::ui::btn(
                                SharedString::from(format!("pve-start-con-{}-{vmid}", res.node)),
                                if paused {
                                    tr!("Resume & connect")
                                } else {
                                    tr!("Start & connect")
                                },
                                crate::ui::ButtonKind::Primary,
                            )
                            .on_click(cx.listener(move |v, _, window, cx| {
                                v.trigger_power(r_start_con.clone(), act, true, window, cx);
                            })),
                        )
                    })
                    .when(compat, |d| {
                        d.child(
                            crate::ui::btn(
                                SharedString::from(format!("pve-save-{}-{vmid}", res.node)),
                                if already_saved { tr!("Saved") } else { tr!("+ Profile") },
                                crate::ui::ButtonKind::Ghost,
                            )
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.save_as_machine_profile(&r_save, cx);
                            })),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Render for ProxmoxView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        let accent = to_hsla(t.accent);

        // Header metadata derived from live snapshot (or target before loaded).
        let (topo_badge, topo_ok, is_cluster, cluster_nodes, default_shell_node) = match &self.snapshot {
            Some(snap) => match &snap.topology {
                ClusterTopology::Standalone { node, online } => (
                    if *online {
                        tr!("Standalone server · {node} · online", node = node)
                    } else {
                        tr!("Standalone server · {node} · offline", node = node)
                    },
                    *online,
                    false,
                    Vec::new(),
                    Some(node.clone()),
                ),
                ClusterTopology::Cluster { name, quorate, nodes } => {
                    let online_n = nodes.iter().filter(|n| n.online).count();
                    let total_n = nodes.len();
                    let q_str = match quorate {
                        Some(true) => tr!("Quorum OK"),
                        Some(false) => tr!("No quorum"),
                        None => "",
                    };
                    let badge = match (name.as_deref(), q_str.is_empty()) {
                        (Some(cname), false) => tr!(
                            "Cluster “{cname}” · {online_n}/{total_n} nodes · {q_str}",
                            cname = cname,
                            online_n = online_n,
                            total_n = total_n,
                            q_str = q_str
                        ),
                        (Some(cname), true) => tr!(
                            "Cluster “{cname}” · {online_n}/{total_n} nodes",
                            cname = cname,
                            online_n = online_n,
                            total_n = total_n
                        ),
                        (None, false) => tr!(
                            "Cluster · {online_n}/{total_n} nodes · {q_str}",
                            online_n = online_n,
                            total_n = total_n,
                            q_str = q_str
                        ),
                        (None, true) => tr!(
                            "Cluster · {online_n}/{total_n} nodes",
                            online_n = online_n,
                            total_n = total_n
                        ),
                    };
                    let first_online = self
                        .node_filter
                        .clone()
                        .or_else(|| nodes.iter().find(|n| n.online).map(|n| n.name.clone()))
                        .or_else(|| nodes.first().map(|n| n.name.clone()));
                    (
                        badge,
                        quorate.unwrap_or(true) && online_n > 0,
                        true,
                        nodes.clone(),
                        first_online,
                    )
                }
            },
            None => (
                if self.loading {
                    tr!("Connecting…").into()
                } else {
                    tr!("Proxmox VE").into()
                },
                true,
                false,
                Vec::new(),
                None,
            ),
        };

        let active_host = self
            .snapshot
            .as_ref()
            .map(|s| s.active_host.as_str())
            .unwrap_or(self.target.host.as_str());
        let subtitle = format!(
            "https://{}:{active_port} · {}",
            active_host,
            self.target.user,
            active_port = self.target.port
        );

        let header = div()
            .flex_none()
            .px(px(22.))
            .py(px(16.))
            .border_b_1()
            .border_color(hairline(t))
            .bg(to_hsla(t.surface).opacity(0.65))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .flex_wrap()
                            .child(crate::ui::icon("proxmox", 16., accent))
                            .child(
                                div()
                                    .text_size(px(15.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_hsla(t.foreground))
                                    .child(self.target.label()),
                            )
                            .child(
                                div()
                                    .px(px(8.))
                                    .py(px(2.))
                                    .rounded_full()
                                    .bg(to_hsla(t.background))
                                    .border_1()
                                    .border_color(if topo_ok {
                                        to_hsla(t.ansi[2]).opacity(0.45)
                                    } else {
                                        to_hsla(t.ansi[3]).opacity(0.55)
                                    })
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if topo_ok {
                                        to_hsla(t.ansi[2])
                                    } else {
                                        to_hsla(t.ansi[3])
                                    })
                                    .child(topo_badge),
                            ),
                    )
                    .child(
                        div()
                            .font_family(mono_font())
                            .text_size(px(11.5))
                            .text_color(to_hsla(t.muted))
                            .child(subtitle),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when_some(default_shell_node, |d, n| {
                        d.child(
                            crate::ui::btn("pve-node-shell", tr!("Node shell"), crate::ui::ButtonKind::Secondary)
                                .on_click(cx.listener(move |v, ev: &ClickEvent, _, cx| {
                                    v.open_node_shell(n.clone(), ev.modifiers().alt, cx);
                                })),
                        )
                    })
                    .child(
                        crate::ui::btn(
                            "pve-refresh",
                            if self.loading {
                                tr!("Loading…")
                            } else {
                                tr!("Refresh")
                            },
                            crate::ui::ButtonKind::Secondary,
                        )
                        .when(self.loading, |d| d.opacity(0.55).cursor_default())
                        .on_click(cx.listener(|v, _, window, cx| {
                            if !v.loading {
                                v.refresh(window, cx);
                            }
                        })),
                    ),
            );

        // Body: Untrusted cert prompt, secret prompt, loading spinner, or live machine list.
        let body: AnyElement = if let Some(u) = &self.untrusted {
            let warn_col = to_hsla(if u.changed { t.ansi[1] } else { t.ansi[3] });
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .p(px(24.))
                .child(
                    div()
                        .w(px(500.))
                        .max_w(relative(0.95))
                        .p(px(20.))
                        .rounded(px(12.))
                        .bg(surface_elevated(t))
                        .border_1()
                        .border_color(hairline_strong(t))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(warn_col)
                                .child(if u.changed {
                                    tr!("The Proxmox server certificate has changed!")
                                } else {
                                    tr!("Untrusted Proxmox certificate")
                                }),
                        )
                        .child(div().text_size(px(12.5)).text_color(to_hsla(t.muted)).child(if u.changed {
                            tr!(
                                "Server {id} presented a different TLS certificate. Only trust it if you regenerated it.",
                                id = u.key_id
                            )
                        } else {
                            tr!(
                                "Server {id} uses a self-signed certificate. Verify its SHA-256 fingerprint before trusting it.",
                                id = u.key_id
                            )
                        }))
                        .child(
                            div()
                                .p(px(10.))
                                .rounded(px(7.))
                                .bg(to_hsla(t.background))
                                .border_1()
                                .border_color(hairline(t))
                                .font_family(mono_font())
                                .text_size(px(11.5))
                                .child(u.fingerprint.clone()),
                        )
                        .child(
                            div().flex().justify_end().gap(px(8.)).child(
                                crate::ui::btn(
                                    "pve-dash-trust",
                                    tr!("Trust certificate"),
                                    if u.changed {
                                        crate::ui::ButtonKind::Danger
                                    } else {
                                        crate::ui::ButtonKind::Primary
                                    },
                                )
                                .on_click(cx.listener(|v, _, window, cx| v.trust_cert_and_retry(window, cx))),
                            ),
                        ),
                )
                .into_any_element()
        } else if self.needs_secret {
            let label = match self.target.auth {
                ProxmoxAuth::ApiToken => tr!("API token secret"),
                ProxmoxAuth::Password => tr!("Password"),
            };
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .p(px(24.))
                .child(
                    div()
                        .w(px(440.))
                        .max_w(relative(0.95))
                        .p(px(20.))
                        .rounded(px(12.))
                        .bg(surface_elevated(t))
                        .border_1()
                        .border_color(hairline_strong(t))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tr!("Sign in to Proxmox")),
                        )
                        .child(div().text_size(px(12.)).text_color(to_hsla(t.muted)).child(label))
                        .child(self.secret_input.clone())
                        .child(
                            div()
                                .id("pve-dash-save-sec")
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .cursor_pointer()
                                .text_size(px(12.))
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.save_secret = !v.save_secret;
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .size(px(16.))
                                        .rounded(px(4.))
                                        .border_1()
                                        .border_color(if self.save_secret { accent } else { hairline_strong(t) })
                                        .when(self.save_secret, |d| {
                                            d.bg(accent)
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(crate::ui::icon("check", 10., crate::theme::on_accent(t)))
                                        }),
                                )
                                .child(tr!("Save in the macOS Keychain")),
                        )
                        .child(
                            div().flex().justify_end().child(
                                crate::ui::btn("pve-dash-login", tr!("Connect"), crate::ui::ButtonKind::Primary)
                                    .on_click(cx.listener(|v, _, window, cx| v.submit_secret(window, cx))),
                            ),
                        ),
                )
                .into_any_element()
        } else if self.snapshot.is_none() && self.loading {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.))
                .text_color(to_hsla(t.muted))
                .child(tr!("Loading VMs and containers from Proxmox…"))
                .into_any_element()
        } else if let Some(snap) = &self.snapshot {
            let query = self.search.read(cx).text().trim().to_ascii_lowercase();
            let guests: Vec<&ProxmoxResource> = snap
                .resources
                .iter()
                .filter(|r| r.resource != ResourceKind::Node)
                .collect();
            let compat_guests: Vec<&ProxmoxResource> = guests.iter().copied().filter(|r| r.probe.compatible).collect();
            let running_count = compat_guests.iter().filter(|r| r.status == "running").count();
            let stopped_count = compat_guests.len().saturating_sub(running_count);
            let incompat_count = guests.len().saturating_sub(compat_guests.len());

            let matches = |r: &&ProxmoxResource| -> bool {
                if !self.show_incompatible && !r.probe.compatible {
                    return false;
                }
                if is_cluster
                    && let Some(nf) = &self.node_filter
                    && r.node != *nf
                {
                    return false;
                }
                match self.status_filter {
                    StatusFilter::All => {}
                    StatusFilter::Running if r.status != "running" => return false,
                    StatusFilter::Stopped if r.status == "running" => return false,
                    _ => {}
                }
                if !query.is_empty() {
                    let hit = r.name.to_ascii_lowercase().contains(&query)
                        || r.node.to_ascii_lowercase().contains(&query)
                        || r.vmid.is_some_and(|id| id.to_string().contains(&query))
                        || r.probe.tag.badge().to_ascii_lowercase().contains(&query)
                        || r.probe.detail.to_ascii_lowercase().contains(&query);
                    if !hit {
                        return false;
                    }
                }
                true
            };

            let filtered: Vec<&ProxmoxResource> = guests.into_iter().filter(matches).collect();
            let running_rows: Vec<&ProxmoxResource> = filtered
                .iter()
                .copied()
                .filter(|r| r.probe.compatible && r.status == "running")
                .collect();
            let stopped_rows: Vec<&ProxmoxResource> = filtered
                .iter()
                .copied()
                .filter(|r| r.probe.compatible && r.status != "running")
                .collect();
            let incompat_rows: Vec<&ProxmoxResource> =
                filtered.iter().copied().filter(|r| !r.probe.compatible).collect();

            // Cluster node chips (only shown in cluster mode).
            let node_bar = is_cluster.then(|| {
                let mut bar = div().flex().flex_wrap().items_center().gap(px(6.)).child(
                    crate::ui::chip(
                        "pve-node-all",
                        tr!("All nodes ({n})", n = cluster_nodes.len()),
                        self.node_filter.is_none(),
                    )
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.node_filter = None;
                        cx.notify();
                    })),
                );
                for (i, n) in cluster_nodes.iter().enumerate() {
                    let selected = self.node_filter.as_deref() == Some(n.name.as_str());
                    let nname = n.name.clone();
                    let label = if !n.online {
                        format!("{} ({})", n.name, tr!("offline"))
                    } else if let Some(cpu) = n.cpu {
                        format!("{} · {:.0}%", n.name, cpu * 100.0)
                    } else {
                        n.name.clone()
                    };
                    bar = bar.child(crate::ui::chip(("pve-node", i), label, selected).on_click(cx.listener(
                        move |v, _, _, cx| {
                            v.node_filter = Some(nname.clone());
                            cx.notify();
                        },
                    )));
                }
                bar
            });

            let filter_bar = div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            crate::ui::chip(
                                "pve-st-all",
                                tr!("All ({n})", n = compat_guests.len()),
                                self.status_filter == StatusFilter::All,
                            )
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.status_filter = StatusFilter::All;
                                cx.notify();
                            })),
                        )
                        .child(
                            crate::ui::chip(
                                "pve-st-run",
                                tr!("Running ({n})", n = running_count),
                                self.status_filter == StatusFilter::Running,
                            )
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.status_filter = StatusFilter::Running;
                                cx.notify();
                            })),
                        )
                        .child(
                            crate::ui::chip(
                                "pve-st-stop",
                                tr!("Stopped ({n})", n = stopped_count),
                                self.status_filter == StatusFilter::Stopped,
                            )
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.status_filter = StatusFilter::Stopped;
                                cx.notify();
                            })),
                        )
                        .when(incompat_count > 0, |d| {
                            d.child(
                                crate::ui::chip(
                                    "pve-toggle-incompat",
                                    tr!("Incompatible ({n})", n = incompat_count),
                                    self.show_incompatible,
                                )
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.show_incompatible = !v.show_incompatible;
                                    cx.notify();
                                })),
                            )
                        }),
                )
                .child(div().w(px(260.)).child(self.search.clone()));

            let section_heading = |title: String| {
                div()
                    .pt(px(6.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_hsla(t.muted))
                    .child(title)
            };

            let mut list = div()
                .id("pve-dashboard-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(px(22.))
                .py(px(14.))
                .flex()
                .flex_col()
                .gap(px(10.));

            if let Some(nb) = node_bar {
                list = list.child(nb);
            }
            list = list.child(filter_bar);

            if !running_rows.is_empty() {
                list = list.child(section_heading(tr!("READY TO CONNECT ({n})", n = running_rows.len())));
                for r in running_rows {
                    list = list.child(self.render_machine_row(r, is_cluster, cx));
                }
            }
            if !stopped_rows.is_empty() {
                list = list.child(section_heading(tr!("STOPPED ({n})", n = stopped_rows.len())));
                for r in stopped_rows {
                    list = list.child(self.render_machine_row(r, is_cluster, cx));
                }
            }
            if !incompat_rows.is_empty() {
                list = list.child(section_heading(tr!(
                    "INCOMPATIBLE / TEMPLATES ({n})",
                    n = incompat_rows.len()
                )));
                for r in incompat_rows {
                    list = list.child(self.render_machine_row(r, is_cluster, cx));
                }
            }
            if filtered.is_empty() {
                list = list.child(
                    div()
                        .py(px(36.))
                        .flex()
                        .justify_center()
                        .text_size(px(12.5))
                        .text_color(to_hsla(t.muted))
                        .child(tr!("No matching machines.")),
                );
            }
            list.into_any_element()
        } else {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .p(px(24.))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(to_hsla(t.muted))
                        .child(tr!("Couldn't connect to Proxmox.")),
                )
                .child(
                    crate::ui::btn("pve-retry-empty", tr!("Retry"), crate::ui::ButtonKind::Primary)
                        .on_click(cx.listener(|v, _, window, cx| v.refresh(window, cx))),
                )
                .into_any_element()
        };

        let notice_pill = self.notice.as_ref().map(|(_, text)| {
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
                        .child(crate::ui::icon("check", 12., to_hsla(t.ansi[2])))
                        .child(text.clone()),
                )
        });

        div()
            .id("proxmox-dashboard")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(to_hsla(t.background))
            .font_family(".SystemUIFont")
            .text_color(to_hsla(t.foreground))
            .child(header)
            .child(body)
            .when_some(self.error.clone(), |d, e| d.child(crate::ui::error_bar(e)))
            .children(notice_pill)
    }
}
