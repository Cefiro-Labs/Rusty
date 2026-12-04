//! Draws a `Session` and forwards keyboard, text input, mouse and scroll to it.

use std::ops::Range;
use std::sync::Arc;

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point as GridPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};
use alacritty_terminal::vte::ansi::{CursorShape, Rgb};
use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::keys;
use crate::menu::{Entry, context_menu};
use crate::profiles::Launch;
use crate::remote::{Input as RemoteInput, Mod, Remote};
use crate::session::{GridSize, Session, SessionEvent};
use crate::settings::RightClick;
use crate::term_options::{Bell, TermOptions};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{Theme, resolve, to_hsla};

const PADDING_X: f32 = 16.0;
const PADDING_Y: f32 = 12.0;
/// Highlight at most this many matches on screen.
const MAX_VISIBLE_MATCHES: usize = 1000;
/// Count at most this many matches in the whole scrollback.
const MAX_COUNTED_MATCHES: usize = 9999;

actions!(terminal, [Copy, Paste, SelectAll, Find, ClearBuffer, SendBreak]);

/// Shortcuts that only apply while a terminal (not a remote desktop) has focus.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-c", Copy, Some("Terminal")),
        KeyBinding::new("cmd-v", Paste, Some("Terminal")),
        KeyBinding::new("cmd-a", SelectAll, Some("Terminal")),
        KeyBinding::new("cmd-f", Find, Some("Terminal")),
        KeyBinding::new("cmd-k", ClearBuffer, Some("Terminal")),
        KeyBinding::new("cmd-shift-b", SendBreak, Some("Terminal")),
    ]);
}

pub enum TerminalEvent {
    TitleChanged,
    Exited,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

pub struct TerminalView {
    session: Session,
    focus: FocusHandle,
    scroll_accum: f32,
    pub title: SharedString,
    pub exited: bool,
    /// In-progress IME / dead-key composition (e.g. "´" before "a").
    marked: Option<String>,
    /// Where the grid was last painted, for mouse hit-testing.
    grid_origin: Point<Pixels>,
    metrics: Option<Metrics>,
    /// Mouse button held down while reporting to the app (vim, htop...).
    reporting_button: Option<MouseButton>,
    last_report_cell: Option<(usize, usize)>,
    selecting: bool,
    search: Option<Search>,
    /// URL under the mouse while ⌘ is held.
    hover_link: Option<Link>,
    /// Context menu position, while open.
    menu: Option<Point<Pixels>>,
    /// Remote desktop: last uploaded frame and where it was drawn.
    video: Option<(u64, Arc<RenderImage>)>,
    video_rect: Option<Bounds<Pixels>>,
    /// The remote pointer image, uploaded (by its generation).
    cursor_img: Option<(u64, Arc<RenderImage>)>,
    remote_buttons: u8,
    remote_mods: Modifiers,
    /// Keys sent as key-down, to send their key-up.
    remote_keys: std::collections::HashSet<String>,
    /// Highlighted words of the profile, and those on screen.
    words: Option<RegexSearch>,
    words_visible: Vec<Match>,
    /// Visual bell: flash the pane until then.
    flash_until: Option<std::time::Instant>,
    /// The shell ended and the tab stays open until Intro or Esc.
    exit_hold: bool,
    _focus_subs: Vec<Subscription>,
    _events: Task<()>,
}

struct Search {
    input: Entity<TextInput>,
    regex: Option<RegexSearch>,
    current: Option<Match>,
    /// Matches in the visible area (filled while painting).
    visible: Vec<Match>,
    /// Matches in the whole scrollback (capped) and which one is current.
    total: usize,
    index: Option<usize>,
    not_found: bool,
    _sub: Subscription,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    row: usize,
    start: usize,
    end: usize,
    uri: String,
}

#[derive(Clone, Copy)]
pub struct Metrics {
    pub cell_w: Pixels,
    pub line_h: Pixels,
}

pub fn metrics(window: &Window, opts: &TermOptions) -> Metrics {
    let st = crate::settings::get();
    let (family, font_size) = opts.font(&st);
    let ts = window.text_system();
    let mut f = font(family);
    f.weight = st.font_weight.to_gpui();
    let font_id = ts.resolve_font(&f);
    let size = px(font_size);
    let cell_w = ts
        .advance(font_id, size, 'm')
        .map(|s| s.width)
        .unwrap_or(px(font_size * 0.6));
    Metrics {
        cell_w,
        line_h: px((font_size * st.line_height).round()),
    }
}

/// Literal text -> regex.
fn regex_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if "\\.+*?()|[]{}^$".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Only allow safe web/mail URI schemes to be launched via macOS LaunchServices.
pub fn is_safe_url(uri: &str) -> bool {
    let lower = uri.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:")
}

/// URL around column `col` of a row of text.
pub fn find_url(row: &[char], col: usize) -> Option<(usize, usize, String)> {
    let text: String = row.iter().collect();
    let idx: Vec<usize> = text.char_indices().map(|(b, _)| b).collect();
    for scheme in ["https://", "http://"] {
        let mut from = 0;
        while let Some(pos) = text[from..].find(scheme) {
            let bstart = from + pos;
            let start = idx.iter().position(|&b| b == bstart)?;
            let mut end = start;
            while end < row.len() && !row[end].is_whitespace() && !"<>\"'`|".contains(row[end]) {
                end += 1;
            }
            // Trailing punctuation usually isn't part of the URL.
            while end > start && ".,;:!?".contains(row[end - 1]) {
                end -= 1;
            }
            let url: String = row[start..end].iter().collect();
            // Drop an unbalanced closing bracket: "(see http://x.com)".
            let (url, end) = if url.ends_with(')') && !url.contains('(') {
                (url[..url.len() - 1].to_string(), end - 1)
            } else {
                (url, end)
            };
            if col >= start && col < end && url.len() > scheme.len() {
                return Some((start, end, url));
            }
            from = bstart + scheme.len();
        }
    }
    None
}

impl TerminalView {
    pub fn new(session: Session, title: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _ = window;
        let events = session.events.clone();
        let words = session
            .terminal
            .highlight_pattern()
            .and_then(|p| RegexSearch::new(&p).ok());
        // Not tied to a window: a terminal can move to another window.
        let task = cx.spawn(async move |this, cx| {
            while let Ok(first) = events.recv_async().await {
                // Coalesce bursts of output into a single repaint.
                let mut batch = vec![first];
                batch.extend(events.try_iter());
                let keep_going = this.update(cx, |view, cx| {
                    for ev in batch {
                        match ev {
                            SessionEvent::Wakeup => {}
                            SessionEvent::Bell => view.ring(cx),
                            SessionEvent::Title(t) => {
                                view.title = t.into();
                                cx.emit(TerminalEvent::TitleChanged);
                            }
                            SessionEvent::ZmodemPick => view.pick_zmodem_files(cx),
                            SessionEvent::Exited => {
                                if !view.exited {
                                    view.exited = true;
                                    if view.keep_after_exit() {
                                        view.exit_hold = true;
                                    } else {
                                        cx.emit(TerminalEvent::Exited);
                                    }
                                }
                            }
                        }
                    }
                    cx.notify();
                    !view.exited
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        });
        // Key-ups never arrive once focus is gone, so anything held on the
        // remote desktop is released when the pane or the window loses it.
        let focus = cx.focus_handle();
        let focus_subs = vec![
            cx.on_blur(&focus, window, |view, _, _| view.release_remote_input()),
            cx.observe_window_activation(window, |view, window, _| {
                if !window.is_window_active() {
                    view.release_remote_input();
                }
            }),
        ];
        Self {
            session,
            focus,
            _focus_subs: focus_subs,
            scroll_accum: 0.0,
            title: title.into(),
            exited: false,
            marked: None,
            grid_origin: Point::default(),
            metrics: None,
            reporting_button: None,
            last_report_cell: None,
            selecting: false,
            search: None,
            hover_link: None,
            menu: None,
            video: None,
            video_rect: None,
            cursor_img: None,
            remote_buttons: 0,
            remote_mods: Modifiers::default(),
            remote_keys: Default::default(),
            words,
            words_visible: Vec::new(),
            flash_until: None,
            exit_hold: false,
            _events: task,
        }
    }

    /// Bell from the program: sound or a short flash, as the profile says.
    fn ring(&mut self, cx: &mut Context<Self>) {
        match self.session.terminal.bell {
            Bell::Off => {}
            Bell::Sound => crate::term_options::beep(),
            Bell::Visual => {
                let d = std::time::Duration::from_millis(150);
                self.flash_until = Some(std::time::Instant::now() + d);
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(d).await;
                    let _ = this.update(cx, |v, cx| {
                        v.flash_until = None;
                        cx.notify();
                    });
                })
                .detach();
            }
        }
    }

    /// A local shell ended: whether its profile keeps the tab open. If so,
    /// says how it ended and how to close it.
    fn keep_after_exit(&self) -> bool {
        let Some(Launch::Local(o)) = &self.session.launch else {
            return false;
        };
        if o.on_exit == crate::profiles::OnExit::Close {
            return false;
        }
        let code = self.session.exit_code();
        if o.on_exit.closes(code) {
            return false;
        }
        let how = match code {
            Some(c) if c != 0 => format!("\x1b[31m{}", tr!("The process exited with code {c}", c = c)),
            _ => format!("\x1b[2m{}", tr!("The process exited")),
        };
        let close = tr!("Press Return or Esc to close the tab.");
        self.session.write_to_screen(format!("\r\n{how}. {close}\x1b[0m\r\n"));
        true
    }

    /// `rz` on the other side: ask which files to send.
    fn pick_zmodem_files(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(tr!("Send with Zmodem").into()),
        });
        cx.spawn(async move |this, cx| {
            let files = rx.await.ok().and_then(|r| r.ok()).flatten();
            let _ = this.update(cx, |v, _| v.session.zmodem_answer(files));
        })
        .detach();
    }

    /// Directory of the local shell, if this is one.
    pub fn local_cwd(&self) -> Option<std::path::PathBuf> {
        self.session.local_cwd()
    }

    pub fn is_ssh(&self) -> bool {
        matches!(self.session.launch, Some(Launch::Ssh(_)))
    }

    pub fn session_mut(&mut self) -> &mut Session {
        &mut self.session
    }

    // ---- remote desktop -----------------------------------------------------------

    /// The remote desktop, when it is being shown.
    fn active_remote(&self) -> Option<Arc<Remote>> {
        self.session.remote.clone().filter(|r| r.is_active())
    }

    /// Window position -> remote pixel, if over the picture (or clamped when `clamp` is true).
    fn remote_point_opt(&self, r: &Remote, pos: Point<Pixels>, clamp: bool) -> Option<(u16, u16)> {
        let rect = self.video_rect?;
        let (w, h) = {
            let s = r.screen.lock().unwrap_or_else(|e| e.into_inner());
            (s.width, s.height)
        };
        let rw = f32::from(rect.size.width);
        let rh = f32::from(rect.size.height);
        if w == 0 || h == 0 || rw <= 0.0 || rh <= 0.0 {
            return None;
        }
        if !clamp && !rect.contains(&pos) {
            return None;
        }
        let x = f32::from(pos.x - rect.origin.x) / rw * w as f32;
        let y = f32::from(pos.y - rect.origin.y) / rh * h as f32;
        Some((x.clamp(0.0, w as f32 - 1.0) as u16, y.clamp(0.0, h as f32 - 1.0) as u16))
    }

    fn remote_point(&self, r: &Remote, pos: Point<Pixels>) -> Option<(u16, u16)> {
        self.remote_point_opt(r, pos, false)
    }

    fn remote_mouse(&mut self, r: &Remote, pos: Point<Pixels>) {
        if let Some((x, y)) = self.remote_point(r, pos) {
            let _ = r.input.send(RemoteInput::Mouse {
                x,
                y,
                buttons: self.remote_buttons,
            });
        }
    }

    fn button_bit(b: MouseButton) -> u8 {
        match b {
            MouseButton::Left => 1,
            MouseButton::Middle => 2,
            MouseButton::Right => 4,
            _ => 0,
        }
    }

    /// Keys for the remote desktop. Text goes through the input handler
    /// (accents, dead keys); here go special keys and Ctrl combinations.
    fn remote_key(&mut self, ev: &KeyDownEvent, r: &Remote, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = k.modifiers;
        if m.platform && r.cmd_as_ctrl.load(std::sync::atomic::Ordering::Relaxed) && !rusty_shortcut(k) {
            // ⌘ works like Ctrl on a PC: ⌘C, ⌘V, ⌘Z… (Rusty keeps its own).
            if k.key == "v"
                && r.offer_clipboard.load(std::sync::atomic::Ordering::Relaxed)
                && let Some(t) = cx.read_from_clipboard().and_then(|c| c.text())
            {
                let _ = r.input.send(RemoteInput::Clipboard(t.to_string()));
            }
            let _ = r.input.send(RemoteInput::Modifier {
                which: Mod::Control,
                down: true,
            });
            for down in [true, false] {
                let _ = r.input.send(RemoteInput::Key {
                    key: k.key.clone(),
                    down,
                });
            }
            let _ = r.input.send(RemoteInput::Modifier {
                which: Mod::Control,
                down: false,
            });
            cx.stop_propagation();
            return;
        }
        if m.platform {
            // ⌘ shortcuts stay with Rusty; ⌘V pastes into the remote desktop.
            if k.key == "v" {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    if r.clipboard_sync.load(std::sync::atomic::Ordering::Relaxed) {
                        // Shared clipboard: hand the text over and press Ctrl+V
                        // there, so the remote app pastes it as it would its own.
                        let _ = r.input.send(RemoteInput::Clipboard(t.to_string()));
                        let _ = r.input.send(RemoteInput::Modifier {
                            which: Mod::Control,
                            down: true,
                        });
                        for down in [true, false] {
                            let _ = r.input.send(RemoteInput::Key { key: "v".into(), down });
                        }
                        let _ = r.input.send(RemoteInput::Modifier {
                            which: Mod::Control,
                            down: false,
                        });
                    } else {
                        let t: String = t.chars().take(10_000).collect();
                        let _ = r.input.send(RemoteInput::Text(t));
                    }
                }
                cx.stop_propagation();
            }
            return;
        }
        let special = k.key.chars().count() > 1;
        if !special && !m.control {
            // Printable: wait for the composed text.
            return;
        }
        if m.alt {
            let _ = r.input.send(RemoteInput::Modifier {
                which: Mod::Alt,
                down: true,
            });
        }
        let _ = r.input.send(RemoteInput::Key {
            key: k.key.clone(),
            down: true,
        });
        if !ev.is_held {
            self.remote_keys.insert(k.key.clone());
        }
        if m.alt {
            let _ = r.input.send(RemoteInput::Key {
                key: k.key.clone(),
                down: false,
            });
            let _ = r.input.send(RemoteInput::Modifier {
                which: Mod::Alt,
                down: false,
            });
            self.remote_keys.remove(&k.key);
        }
        cx.stop_propagation();
    }

    /// Let go of every key and modifier held on the remote desktop.
    fn release_remote_input(&mut self) {
        let Some(r) = self.session.remote.clone() else { return };
        for key in self.remote_keys.drain() {
            let _ = r.input.send(RemoteInput::Key { key, down: false });
        }
        for (held, which) in [
            (self.remote_mods.shift, Mod::Shift),
            (self.remote_mods.control, Mod::Control),
        ] {
            if held {
                let _ = r.input.send(RemoteInput::Modifier { which, down: false });
            }
        }
        self.remote_mods = Modifiers::default();
    }

    fn on_key_up(&mut self, ev: &KeyUpEvent, _w: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.active_remote() else { return };
        if self.remote_keys.remove(&ev.keystroke.key) {
            let _ = r.input.send(RemoteInput::Key {
                key: ev.keystroke.key.clone(),
                down: false,
            });
            cx.stop_propagation();
        }
    }

    /// Shift and Ctrl follow the local keys (Alt only around special keys,
    /// so ⌥-typed symbols like @ arrive as text).
    fn remote_modifiers(&mut self, m: Modifiers, r: &Remote) {
        for (old, new, which) in [
            (self.remote_mods.shift, m.shift, Mod::Shift),
            (self.remote_mods.control, m.control, Mod::Control),
        ] {
            if old != new {
                let _ = r.input.send(RemoteInput::Modifier { which, down: new });
            }
        }
        self.remote_mods = m;
    }

    // ---- search --------------------------------------------------------------

    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = &self.search {
            s.input.update(cx, |i, cx| {
                i.select_all();
                cx.notify();
            });
            s.input.read(cx).focus(window);
            return;
        }
        // Start with the selected text, if any.
        let initial = self
            .session
            .term
            .lock()
            .selection_to_string()
            .filter(|t| !t.contains('\n'))
            .unwrap_or_default();
        let input = cx.new(|cx| TextInput::new(tr!("Search"), cx).with_text(initial.clone()));
        let sub = cx.subscribe_in(&input, window, |v, input, ev: &InputEvent, window, cx| {
            match ev {
                InputEvent::Changed => {
                    let text = input.read(cx).text().to_string();
                    v.set_query(&text);
                }
                InputEvent::Submit | InputEvent::Up => v.search_step(Direction::Left),
                InputEvent::Down => v.search_step(Direction::Right),
                InputEvent::Cancel => v.close_search(window, cx),
            }
            cx.notify();
        });
        input.update(cx, |i, _| i.select_all());
        input.read(cx).focus(window);
        self.search = Some(Search {
            input,
            regex: None,
            current: None,
            visible: Vec::new(),
            total: 0,
            index: None,
            not_found: false,
            _sub: sub,
        });
        self.set_query(&initial);
        cx.notify();
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search = None;
        window.focus(&self.focus);
        cx.notify();
    }

    fn set_query(&mut self, text: &str) {
        let Some(s) = self.search.as_mut() else { return };
        s.current = None;
        s.not_found = false;
        s.total = 0;
        s.index = None;
        s.regex = if text.is_empty() {
            None
        } else {
            RegexSearch::new(&regex_escape(text)).ok()
        };
        if s.regex.is_some() {
            self.search_step(Direction::Left);
        }
    }

    /// Jump to the next match: Left = older (up), Right = newer (down).
    fn search_step(&mut self, dir: Direction) {
        let Some(s) = self.search.as_mut() else { return };
        let Some(regex) = s.regex.as_mut() else { return };
        let mut term = self.session.term.lock();
        let origin = match (&s.current, dir) {
            (Some(m), Direction::Left) => m.start().sub(&*term, Boundary::None, 1),
            (Some(m), Direction::Right) => m.end().add(&*term, Boundary::None, 1),
            (None, _) => {
                // From the bottom of what is on screen, upwards.
                let off = term.grid().display_offset() as i32;
                GridPoint::new(Line(term.screen_lines() as i32 - 1 - off), term.last_column())
            }
        };
        let side = if dir == Direction::Left {
            Side::Right
        } else {
            Side::Left
        };
        match term.search_next(regex, origin, dir, side, None) {
            Some(m) => {
                term.scroll_to_point(*m.start());
                s.current = Some(m);
                s.not_found = false;
            }
            None => s.not_found = true,
        }
        // Count over the whole scrollback so the bar can say "i/N".
        let top = GridPoint::new(term.topmost_line(), Column(0));
        let bottom = GridPoint::new(term.bottommost_line(), term.last_column());
        let all: Vec<Match> = RegexIter::new(top, bottom, Direction::Right, &term, regex)
            .take(MAX_COUNTED_MATCHES)
            .collect();
        s.total = all.len();
        s.index = s
            .current
            .as_ref()
            .and_then(|c| all.iter().position(|m| m.start() == c.start()));
    }

    // ---- links ---------------------------------------------------------------

    fn link_at(&self, row: usize, col: usize) -> Option<Link> {
        let term = self.session.term.lock();
        if row >= term.screen_lines() || col >= term.columns() {
            return None;
        }
        let line = Line(row as i32 - term.grid().display_offset() as i32);
        let grid_row = &term.grid()[line];
        if let Some(h) = grid_row[Column(col)].hyperlink() {
            let uri = h.uri().to_string();
            if !is_safe_url(&uri) {
                return None;
            }
            // OSC 8 link: extend over neighbouring cells with the same link.
            let cols = term.columns();
            let same = |c: usize| grid_row[Column(c)].hyperlink().as_ref() == Some(&h);
            let mut start = col;
            while start > 0 && same(start - 1) {
                start -= 1;
            }
            let mut end = col + 1;
            while end < cols && same(end) {
                end += 1;
            }
            return Some(Link { row, start, end, uri });
        }
        let chars: Vec<char> = (0..term.columns()).map(|c| grid_row[Column(c)].c).collect();
        find_url(&chars, col).map(|(start, end, uri)| Link { row, start, end, uri })
    }

    // ---- context menu --------------------------------------------------------

    fn render_menu(&self, pos: Point<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        use crate::workspace::{CloseActive, SplitDown, SplitRight, ToggleSftp};
        let weak = cx.entity().downgrade();
        let has_selection = self
            .session
            .term
            .lock()
            .selection
            .as_ref()
            .is_some_and(|s| !s.is_empty());
        let w = weak.clone();
        let on_close = std::rc::Rc::new(move |_: &mut Window, cx: &mut App| {
            let _ = w.update(cx, |v, cx| {
                v.menu = None;
                cx.notify();
            });
        });
        let act = |f: fn(&mut TerminalView, &mut Window, &mut Context<TerminalView>)| {
            let w = weak.clone();
            move |window: &mut Window, cx: &mut App| {
                let _ = w.update(cx, |v, cx| f(v, window, cx));
            }
        };
        let mut entries = Vec::new();
        if let Some(link) = self.hover_link.clone().or_else(|| {
            let (row, col, _) = self.cell_at(pos)?;
            self.link_at(row, col)
        }) {
            let (u1, u2) = (link.uri.clone(), link.uri.clone());
            if is_safe_url(&u1) {
                entries.push(Entry::item(tr!("Open link"), move |_, cx| cx.open_url(&u1)));
            }
            entries.push(Entry::item(tr!("Copy link"), move |_, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(u2.clone()))
            }));
            entries.push(Entry::Separator);
        }
        entries.extend([
            Entry::item(tr!("Copy"), act(|v, _, cx| v.copy(cx)))
                .shortcut("⌘C")
                .enabled(has_selection),
            Entry::item(tr!("Paste"), act(|v, _, cx| v.paste(cx))).shortcut("⌘V"),
            Entry::item(tr!("Select all"), act(|v, _, cx| v.select_all(cx))).shortcut("⌘A"),
            Entry::item(tr!("Find…"), act(|v, w, cx| v.open_search(w, cx))).shortcut("⌘F"),
            Entry::Separator,
            Entry::item(tr!("Split right"), |w, cx| w.dispatch_action(Box::new(SplitRight), cx)).shortcut("⌘D"),
            Entry::item(tr!("Split down"), |w, cx| w.dispatch_action(Box::new(SplitDown), cx)).shortcut("⇧⌘D"),
        ]);
        if let (Some(fw), Some(Launch::Ssh(target))) = (self.session.forwards.clone(), self.session.launch.clone()) {
            let slot = self.session.ssh_handle.clone();
            entries.push(Entry::item(tr!("Port forwarding…"), move |w, cx| {
                let (fw, slot, label) = (fw.clone(), slot.clone(), target.label());
                w.defer(cx, move |w, cx| crate::forwards_dialog::open(label, fw, slot, w, cx));
            }));
        }
        if self.is_ssh() {
            entries.push(
                Entry::item(tr!("Files (SFTP)"), |w, cx| w.dispatch_action(Box::new(ToggleSftp), cx)).shortcut("⇧⌘F"),
            );
        }
        entries.extend([
            Entry::Separator,
            Entry::item(tr!("Clear Buffer"), act(|v, _, _| v.clear())).shortcut("⌘K"),
            Entry::item(tr!("Close pane"), |w, cx| w.dispatch_action(Box::new(CloseActive), cx))
                .shortcut("⌘W")
                .danger(),
        ]);
        context_menu(pos, entries, on_close).into_any_element()
    }

    /// Edit actions act on the terminal only when it has the focus; in the
    /// search box they fall through to the text field.
    fn terminal_focused(&self, window: &Window, cx: &mut Context<Self>) -> bool {
        let yes = self.focus.is_focused(window);
        if !yes {
            cx.propagate();
        }
        yes
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        let mut t = self.session.term.lock();
        let top = t.grid().topmost_line();
        let bottom = t.grid().bottommost_line();
        let last = t.grid().last_column();
        let mut sel = Selection::new(SelectionType::Simple, GridPoint::new(top, Column(0)), Side::Left);
        sel.update(GridPoint::new(bottom, last), Side::Right);
        t.selection = Some(sel);
        cx.notify();
    }

    fn clear(&mut self) {
        let mut t = self.session.term.lock();
        t.grid_mut().clear_history();
        drop(t);
        self.input(b"\x0c".to_vec());
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    fn mode(&self) -> TermMode {
        *self.session.term.lock().mode()
    }

    /// Send user input: jump to the bottom and drop any selection first.
    fn input(&mut self, bytes: impl Into<Vec<u8>>) {
        {
            let mut t = self.session.term.lock();
            t.scroll_display(Scroll::Bottom);
            t.selection = None;
        }
        self.session.write(bytes);
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Keys typed in the search box bubble up here: not for the shell.
        if !self.focus.is_focused(window) {
            if ev.keystroke.modifiers.platform && ev.keystroke.key == "f" {
                self.open_search(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        if let Some(r) = self.active_remote() {
            self.remote_key(ev, &r, cx);
            return;
        }
        let k = &ev.keystroke;
        if self.exit_hold && !k.modifiers.platform {
            if matches!(k.key.as_str(), "enter" | "escape") {
                self.exit_hold = false;
                cx.emit(TerminalEvent::Exited);
            }
            cx.stop_propagation();
            return;
        }
        if k.modifiers.platform {
            match k.key.as_str() {
                "v" if !k.modifiers.shift => self.paste(cx),
                "c" if !k.modifiers.shift => self.copy(cx),
                "a" => self.select_all(cx),
                "k" => self.clear(),
                "f" if !k.modifiers.shift => self.open_search(window, cx),
                // Everything else (cmd-t, cmd-w, cmd-d...) belongs to the workspace.
                _ => return,
            }
            cx.stop_propagation();
            return;
        }
        if self.marked.is_some() {
            // Let the platform IME handle navigation/commit/cancel during composition.
            return;
        }
        if let Some(bytes) = keys::to_bytes(k, self.mode(), crate::settings::get().option_as_meta) {
            let bytes = crate::term_options::backspace_bytes(bytes, self.session.terminal.backspace_ctrl_h);
            self.input(bytes);
            cx.stop_propagation();
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            return;
        };
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if self.mode().contains(TermMode::BRACKETED_PASTE) {
            // Strip every ESC so pasted text can't smuggle an end-marker and
            // escape the bracket (a single pass over "\x1b[201~" can be defeated
            // by nesting one marker inside another).
            let text = text.replace('\x1b', "");
            self.input(format!("\x1b[200~{text}\x1b[201~"));
        } else {
            self.input(text);
        }
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.session.term.lock().selection_to_string() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    // ---- mouse -------------------------------------------------------------

    /// Pixel position -> (viewport row, col, side).
    fn cell_at(&self, pos: Point<Pixels>) -> Option<(usize, usize, Side)> {
        let m = self.metrics?;
        let size = self.session.size();
        let x = f32::from(pos.x - self.grid_origin.x).max(0.0);
        let y = f32::from(pos.y - self.grid_origin.y).max(0.0);
        let cw = f32::from(m.cell_w);
        let col = ((x / cw) as usize).min(size.cols as usize - 1);
        let row = ((y / f32::from(m.line_h)) as usize).min(size.rows as usize - 1);
        let side = if x - col as f32 * cw > cw / 2.0 {
            Side::Right
        } else {
            Side::Left
        };
        Some((row, col, side))
    }

    fn grid_point(&self, row: usize, col: usize) -> GridPoint {
        let offset = self.session.term.lock().grid().display_offset() as i32;
        GridPoint::new(Line(row as i32 - offset), Column(col))
    }

    fn wants_mouse(&self, mods: &Modifiers) -> bool {
        // Shift forces local selection even when the app grabs the mouse.
        self.mode().intersects(TermMode::MOUSE_MODE) && !mods.shift
    }

    fn report_mouse(&mut self, code: u8, pressed: bool, row: usize, col: usize, mods: &Modifiers) {
        let mut b = code;
        if mods.shift {
            b += 4;
        }
        if mods.alt {
            b += 8;
        }
        if mods.control {
            b += 16;
        }
        let mode = self.mode();
        let seq = if mode.contains(TermMode::SGR_MOUSE) {
            format!("\x1b[<{};{};{}{}", b, col + 1, row + 1, if pressed { 'M' } else { 'm' }).into_bytes()
        } else {
            if col >= 223 || row >= 223 {
                return;
            }
            let b = if pressed { b } else { 3 + (b & !3) };
            vec![0x1b, b'[', b'M', 32 + b, 33 + col as u8, 33 + row as u8]
        };
        self.session.write(seq);
    }

    fn button_code(b: MouseButton) -> Option<u8> {
        match b {
            MouseButton::Left => Some(0),
            MouseButton::Middle => Some(1),
            MouseButton::Right => Some(2),
            _ => None,
        }
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        if let Some(r) = self.active_remote() {
            // Offer what was copied on the Mac meanwhile, so Ctrl+V works there.
            if (r.clipboard_sync.load(std::sync::atomic::Ordering::Relaxed)
                || r.offer_clipboard.load(std::sync::atomic::Ordering::Relaxed))
                && let Some(t) = cx.read_from_clipboard().and_then(|c| c.text())
            {
                let _ = r.input.send(RemoteInput::Clipboard(t.to_string()));
            }
            self.remote_buttons |= Self::button_bit(ev.button);
            self.remote_mouse(&r, ev.position);
            return;
        }
        let Some((row, col, side)) = self.cell_at(ev.position) else {
            return;
        };
        if ev.button == MouseButton::Left
            && ev.modifiers.platform
            && let Some(link) = self.link_at(row, col)
            && is_safe_url(&link.uri)
        {
            cx.open_url(&link.uri);
            return;
        }
        if ev.button == MouseButton::Right && !self.wants_mouse(&ev.modifiers) {
            match crate::settings::get().right_click {
                RightClick::Paste => self.paste(cx),
                RightClick::Menu => {
                    self.menu = Some(ev.position);
                    cx.notify();
                }
            }
            return;
        }
        if self.wants_mouse(&ev.modifiers) {
            if let Some(code) = Self::button_code(ev.button) {
                self.reporting_button = Some(ev.button);
                self.last_report_cell = Some((row, col));
                self.report_mouse(code, true, row, col, &ev.modifiers);
            }
            return;
        }
        if ev.button != MouseButton::Left {
            return;
        }
        let ty = match ev.click_count {
            2 => SelectionType::Semantic,
            n if n >= 3 => SelectionType::Lines,
            _ if ev.modifiers.alt => SelectionType::Block,
            _ => SelectionType::Simple,
        };
        let point = self.grid_point(row, col);
        let mut t = self.session.term.lock();
        let mut sel = Selection::new(ty, point, side);
        if ty != SelectionType::Simple && ty != SelectionType::Block {
            // Word / line selections are visible immediately.
            sel.update(point, side);
        }
        t.selection = Some(sel);
        drop(t);
        self.selecting = true;
        cx.notify();
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _w: &mut Window, cx: &mut Context<Self>) {
        if let Some(r) = self.active_remote() {
            self.remote_mouse(&r, ev.position);
            // The picture pans with the pointer, or the pointer is drawn here.
            if r.actual_size.load(std::sync::atomic::Ordering::Relaxed)
                || r.cursor.lock().unwrap_or_else(|e| e.into_inner()).is_some()
            {
                cx.notify();
            }
            return;
        }
        let Some((row, col, side)) = self.cell_at(ev.position) else {
            return;
        };
        let link = if ev.modifiers.platform && ev.pressed_button.is_none() {
            self.link_at(row, col)
        } else {
            None
        };
        if link != self.hover_link {
            self.hover_link = link;
            cx.notify();
        }
        if let Some(button) = self.reporting_button {
            let mode = self.mode();
            if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION)
                && self.last_report_cell != Some((row, col))
            {
                self.last_report_cell = Some((row, col));
                if let Some(code) = Self::button_code(button) {
                    self.report_mouse(code + 32, true, row, col, &ev.modifiers);
                }
            }
            return;
        }
        if ev.pressed_button.is_none() && self.mode().contains(TermMode::MOUSE_MOTION) && !ev.modifiers.shift {
            if self.last_report_cell != Some((row, col)) {
                self.last_report_cell = Some((row, col));
                self.report_mouse(3 + 32, true, row, col, &ev.modifiers);
            }
            return;
        }
        if self.selecting && ev.pressed_button == Some(MouseButton::Left) {
            let point = self.grid_point(row, col);
            if let Some(sel) = self.session.term.lock().selection.as_mut() {
                sel.update(point, side);
            }
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, ev: &MouseUpEvent, _w: &mut Window, cx: &mut Context<Self>) {
        if let Some(r) = self.active_remote() {
            self.remote_buttons &= !Self::button_bit(ev.button);
            if let Some((x, y)) = self.remote_point_opt(&r, ev.position, true) {
                let _ = r.input.send(RemoteInput::Mouse {
                    x,
                    y,
                    buttons: self.remote_buttons,
                });
            }
            return;
        }
        if self.reporting_button == Some(ev.button)
            && let Some(button) = self.reporting_button.take()
        {
            if let (Some((row, col, _)), Some(code)) = (self.cell_at(ev.position), Self::button_code(button)) {
                self.report_mouse(code, false, row, col, &ev.modifiers);
            }
            return;
        }
        if self.selecting {
            self.selecting = false;
            // A click without drag leaves an empty selection: drop it.
            let mut t = self.session.term.lock();
            if t.selection.as_ref().is_some_and(|s| s.is_empty()) {
                t.selection = None;
            }
            let copy = t.selection.is_some() && crate::settings::get().copy_on_select;
            drop(t);
            if copy {
                self.copy(cx);
            }
            cx.notify();
        }
    }

    fn on_scroll(&mut self, ev: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.metrics.unwrap_or_else(|| metrics(window, &self.session.terminal));
        let delta = ev.delta.pixel_delta(m.line_h);
        let dy: f32 = delta.y.into();
        let dx: f32 = delta.x.into();
        self.scroll_accum += dy / f32::from(m.line_h);
        let lines = self.scroll_accum.trunc() as i32;
        let cols_dx = (dx / f32::from(m.cell_w).max(1.0)).trunc() as i32;
        if lines == 0 && cols_dx == 0 {
            return;
        }
        self.scroll_accum -= lines as f32;
        if let Some(r) = self.active_remote() {
            if let Some((x, y)) = self.remote_point(&r, ev.position) {
                let _ = r.input.send(RemoteInput::Wheel {
                    x,
                    y,
                    dy: lines,
                    dx: cols_dx,
                });
            }
            return;
        }
        if lines == 0 {
            return;
        }
        let mode = self.mode();
        if self.wants_mouse(&ev.modifiers) {
            if let Some((row, col, _)) = self.cell_at(ev.position) {
                let code = if lines > 0 { 64 } else { 65 };
                for _ in 0..lines.unsigned_abs() {
                    self.report_mouse(code, true, row, col, &ev.modifiers);
                }
            }
        } else if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            // Full-screen apps without mouse support (less, man...) get arrows.
            let seq: &[u8] = match (lines > 0, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            self.session.write(seq.repeat(lines.unsigned_abs() as usize));
        } else {
            self.session.term.lock().scroll_display(Scroll::Delta(lines));
        }
        cx.notify();
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

// ---- text input (IME, dead keys, Option-symbols) ----------------------------

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let marked = self.marked.as_ref()?;
        let utf16: Vec<u16> = marked.encode_utf16().collect();
        let r = range.start.min(utf16.len())..range.end.min(utf16.len());
        *adjusted = Some(r.clone());
        Some(String::from_utf16_lossy(&utf16[r]))
    }

    fn selected_text_range(
        &mut self,
        _ignore: bool,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let len = self.marked.as_ref().map_or(0, |m| m.encode_utf16().count());
        Some(UTF16Selection {
            range: len..len,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _w: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|m| 0..m.encode_utf16().count())
    }

    fn unmark_text(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        if !text.is_empty() {
            match self.active_remote() {
                Some(r) => {
                    let _ = r.input.send(RemoteInput::Text(text.to_string()));
                }
                None => self.input(text.as_bytes().to_vec()),
            }
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _sel: Option<Range<usize>>,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!new_text.is_empty()).then(|| new_text.to_string());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // Place the IME candidate window at the cursor.
        let m = self.metrics?;
        let cursor = self.session.term.lock().grid().cursor.point;
        Some(Bounds::new(
            point(
                self.grid_origin.x + m.cell_w * cursor.column.0 as f32,
                self.grid_origin.y + m.line_h * cursor.line.0.max(0) as f32,
            ),
            size(m.cell_w, m.line_h),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _p: Point<Pixels>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

// ---- rendering --------------------------------------------------------------

/// One cell, resolved to concrete colors.
#[derive(Clone, Copy, PartialEq)]
struct VCell {
    ch: char,
    fg: Rgb,
    bg: Rgb,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

struct Frame {
    rows: Vec<Vec<VCell>>,
    cursor: Option<(usize, usize, CursorShape)>,
    marked: Option<String>,
}

#[derive(Default)]
struct Highlights<'a> {
    /// The profile's highlighted words.
    words: &'a [Match],
    matches: &'a [Match],
    current: Option<&'a Match>,
    link: Option<&'a Link>,
}

fn snapshot(session: &Session, theme: &Theme, hl: Highlights) -> Frame {
    let term = session.term.lock();
    let content = term.renderable_content();
    let size = session.size();
    let (cols, nrows) = (size.cols as usize, size.rows as usize);
    let blank = VCell {
        ch: ' ',
        fg: theme.foreground,
        bg: theme.background,
        bold: false,
        italic: false,
        underline: false,
        strike: false,
    };
    let mut rows = vec![vec![blank; cols]; nrows];
    let offset = content.display_offset as i32;
    let selection = content.selection;
    let mut match_idx = 0usize;
    let mut word_idx = 0usize;

    for ind in content.display_iter {
        let row = ind.point.line.0 + offset;
        let col = ind.point.column.0;
        if row < 0 || row as usize >= nrows || col >= cols {
            continue;
        }
        let cell = ind.cell;
        let flags = cell.flags;
        let mut fg = resolve(theme, content.colors, cell.fg);
        let mut bg = resolve(theme, content.colors, cell.bg);
        if flags.contains(Flags::DIM) {
            fg = blend(fg, theme.background, 0.35);
        }
        if flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if selection.is_some_and(|s| s.contains(ind.point)) {
            bg = theme.selection;
        }
        if !hl.words.is_empty() {
            while word_idx < hl.words.len() && *hl.words[word_idx].end() < ind.point {
                word_idx += 1;
            }
            if hl.words.get(word_idx).is_some_and(|m| m.contains(&ind.point)) {
                bg = theme.ansi[5];
                fg = theme.background;
            }
        }
        if !hl.matches.is_empty() {
            while match_idx < hl.matches.len() && *hl.matches[match_idx].end() < ind.point {
                match_idx += 1;
            }
            if hl.current.is_some_and(|m| m.contains(&ind.point)) {
                bg = theme.ansi[3];
                fg = theme.background;
            } else if hl.matches.get(match_idx).is_some_and(|m| m.contains(&ind.point)) {
                bg = blend(theme.background, theme.ansi[3], 0.35);
            }
        }
        let in_link = hl
            .link
            .is_some_and(|l| l.row == row as usize && col >= l.start && col < l.end);
        let ch = if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            || flags.contains(Flags::HIDDEN)
        {
            ' '
        } else {
            cell.c
        };
        rows[row as usize][col] = VCell {
            ch,
            fg,
            bg,
            bold: flags.contains(Flags::BOLD),
            italic: flags.contains(Flags::ITALIC),
            underline: flags.intersects(Flags::ALL_UNDERLINES) || in_link,
            strike: flags.contains(Flags::STRIKEOUT),
        };
    }

    let cursor =
        if content.mode.contains(TermMode::SHOW_CURSOR) {
            let row = content.cursor.point.line.0 + offset;
            let col = content.cursor.point.column.0;
            (row >= 0 && (row as usize) < nrows && col < cols && content.cursor.shape != CursorShape::Hidden)
                .then_some((row as usize, col, content.cursor.shape))
        } else {
            None
        };
    Frame {
        rows,
        cursor,
        marked: None,
    }
}

fn blend(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Rgb {
        r: m(a.r, b.r),
        g: m(a.g, b.g),
        b: m(a.b, b.b),
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_frame(
    frame: Frame,
    origin: Point<Pixels>,
    m: Metrics,
    focused: bool,
    theme: &Theme,
    opts: &TermOptions,
    window: &mut Window,
    cx: &mut App,
) {
    let st = crate::settings::get();
    let (family, font_size) = opts.font(&st);
    let mut base = font(family);
    base.weight = st.font_weight.to_gpui();
    let fsize = px(font_size);

    for (r, row) in frame.rows.iter().enumerate() {
        let y = origin.y + m.line_h * r as f32;

        // Backgrounds: merge runs of identical non-default colors.
        let mut c = 0;
        while c < row.len() {
            let bg = row[c].bg;
            let start = c;
            while c < row.len() && row[c].bg == bg {
                c += 1;
            }
            if bg != theme.background {
                window.paint_quad(fill(
                    Bounds::new(
                        point(origin.x + m.cell_w * start as f32, y),
                        size(m.cell_w * (c - start) as f32, m.line_h),
                    ),
                    to_hsla(bg),
                ));
            }
        }

        // Cursor goes under the glyph.
        let mut cursor_fg = None;
        if let Some((cr, cc, shape)) = frame.cursor
            && cr == r
            && frame.marked.is_none()
        {
            let cb = Bounds::new(point(origin.x + m.cell_w * cc as f32, y), size(m.cell_w, m.line_h));
            let color = to_hsla(theme.cursor);
            match (shape, focused) {
                (CursorShape::Block, true) => {
                    window.paint_quad(fill(cb, color));
                    cursor_fg = Some(cc);
                }
                (CursorShape::Beam, true) => {
                    window.paint_quad(fill(Bounds::new(cb.origin, size(px(2.), m.line_h)), color))
                }
                (CursorShape::Underline, true) => window.paint_quad(fill(
                    Bounds::new(
                        point(cb.origin.x, cb.origin.y + m.line_h - px(2.)),
                        size(m.cell_w, px(2.)),
                    ),
                    color,
                )),
                _ => window.paint_quad(quad(cb, px(0.), transparent_black(), px(1.), color, BorderStyle::Solid)),
            }
        }

        // Trim trailing blank cells to avoid shaping empty columns.
        let Some(last_col) = row
            .iter()
            .enumerate()
            .rposition(|(ci, cell)| cell.ch != ' ' || cell.underline || cell.strike || cursor_fg == Some(ci))
        else {
            continue;
        };
        let slice = &row[..=last_col];
        let mut text = String::with_capacity(slice.len());
        let mut runs: Vec<TextRun> = Vec::new();
        let mut prev_style: Option<(bool, bool, Rgb, bool, bool)> = None;
        for (ci, cell) in slice.iter().enumerate() {
            let fg = if cursor_fg == Some(ci) {
                theme.background
            } else {
                cell.fg
            };
            let style_key = (cell.bold, cell.italic, fg, cell.underline, cell.strike);
            let len = cell.ch.len_utf8();
            text.push(cell.ch);
            if prev_style == Some(style_key)
                && let Some(last) = runs.last_mut()
            {
                last.len += len;
                continue;
            }
            prev_style = Some(style_key);
            let mut f = base.clone();
            if cell.bold {
                f.weight = FontWeight::BOLD;
            }
            if cell.italic {
                f.style = FontStyle::Italic;
            }
            let color = to_hsla(fg);
            let underline = cell.underline.then(|| UnderlineStyle {
                thickness: px(1.),
                color: Some(color),
                wavy: false,
            });
            let strikethrough = cell.strike.then(|| StrikethroughStyle {
                thickness: px(1.),
                color: Some(color),
            });
            runs.push(TextRun {
                len,
                font: f,
                color,
                background_color: None,
                underline,
                strikethrough,
            });
        }
        let line = window
            .text_system()
            .shape_line(text.into(), fsize, &runs, Some(m.cell_w));
        let _ = line.paint(point(origin.x, y), m.line_h, window, cx);
    }

    // In-progress composition (dead key / IME) drawn at the cursor, underlined.
    if let (Some(marked), Some((cr, cc, _))) = (frame.marked, frame.cursor) {
        let color = to_hsla(theme.foreground);
        let o = point(origin.x + m.cell_w * cc as f32, origin.y + m.line_h * cr as f32);
        let run = TextRun {
            len: marked.len(),
            font: base.clone(),
            color,
            background_color: None,
            underline: Some(UnderlineStyle {
                thickness: px(1.),
                color: Some(color),
                wavy: false,
            }),
            strikethrough: None,
        };
        let line = window
            .text_system()
            .shape_line(marked.into(), fsize, &[run], Some(m.cell_w));
        window.paint_quad(fill(
            Bounds::new(o, size(line.width, m.line_h)),
            to_hsla(theme.background),
        ));
        let _ = line.paint(o, m.line_h, window, cx);
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(r) = self.active_remote() {
            return self.render_remote(r, cx).into_any_element();
        }
        let th = self.session.terminal.theme();
        let own_theme = !self.session.terminal.theme.is_empty();
        let flash = self.flash_until.is_some_and(|t| t > std::time::Instant::now());
        let entity = cx.entity();
        let focused = self.focus.is_focused(window);
        let focus = self.focus.clone();
        let link_cursor = self.hover_link.is_some();
        let scrolled_up = self.session.term.lock().grid().display_offset() > 0;
        let search_bar = self.search.as_ref().map(|s| {
            let status = if s.regex.is_none() {
                String::new()
            } else if s.not_found && s.total == 0 {
                tr!("No results").into()
            } else {
                let more = if s.total >= MAX_COUNTED_MATCHES { "+" } else { "" };
                match s.index {
                    Some(i) => format!("{}/{}{more}", i + 1, s.total),
                    None => format!("{}{more}", s.total),
                }
            };
            div()
                .id("search-bar")
                .absolute()
                .top(px(12.))
                .right(px(16.))
                .w(px(340.))
                .flex()
                .items_center()
                .gap(px(4.))
                .p(px(6.))
                .rounded(px(10.))
                .bg(crate::theme::surface_elevated(th))
                .border_1()
                .border_color(crate::theme::hairline_strong(th))
                .shadow_lg()
                .font_family(".SystemUIFont")
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(div().flex_1().min_w_0().child(s.input.clone()))
                .when(!status.is_empty(), |d| {
                    d.child(
                        div()
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(5.))
                            .bg(to_hsla(th.surface_hover))
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_hsla(if s.total == 0 { th.ansi[1] } else { th.muted }))
                            .child(status),
                    )
                })
                .child(
                    crate::ui::icon_btn("s-up", "arrow-up", 26., false).on_click(cx.listener(|v, _, _, cx| {
                        v.search_step(Direction::Left);
                        cx.notify();
                    })),
                )
                .child(
                    crate::ui::icon_btn("s-down", "arrow-down", 26., false).on_click(cx.listener(|v, _, _, cx| {
                        v.search_step(Direction::Right);
                        cx.notify();
                    })),
                )
                .child(
                    crate::ui::icon_btn("s-close", "close", 26., false)
                        .on_click(cx.listener(|v, _, window, cx| v.close_search(window, cx))),
                )
        });
        let scroll_bottom_pill = scrolled_up.then(|| {
            div()
                .id("scroll-bottom")
                .absolute()
                .bottom(px(14.))
                .right(px(16.))
                .px(px(10.))
                .h(px(28.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded_full()
                .bg(crate::theme::surface_elevated(th))
                .border_1()
                .border_color(crate::theme::hairline_strong(th))
                .shadow_md()
                .font_family(".SystemUIFont")
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(to_hsla(th.foreground))
                .cursor_pointer()
                .hover(|d| d.bg(to_hsla(th.surface_hover)))
                .child(crate::ui::icon("arrow-down", 13., to_hsla(th.accent)))
                .child(tr!("Jump to bottom"))
                .on_click(cx.listener(|v, _, _, cx| {
                    v.session.term.lock().scroll_display(Scroll::Bottom);
                    cx.notify();
                }))
        });
        let menu = self.menu.map(|pos| self.render_menu(pos, cx));

        div()
            .id("terminal")
            .relative()
            .track_focus(&self.focus)
            .key_context("Terminal")
            .on_action(cx.listener(|v, _: &Copy, window, cx| {
                if v.terminal_focused(window, cx) {
                    v.copy(cx);
                }
            }))
            .on_action(cx.listener(|v, _: &Paste, window, cx| {
                if v.terminal_focused(window, cx) {
                    v.paste(cx);
                }
            }))
            .on_action(cx.listener(|v, _: &SelectAll, window, cx| {
                if v.terminal_focused(window, cx) {
                    v.select_all(cx);
                }
            }))
            .on_action(cx.listener(|v, _: &Find, window, cx| v.open_search(window, cx)))
            .on_action(cx.listener(|v, _: &SendBreak, _, _| {
                // Only serial sessions have a line to break.
                if let Some(tx) = &v.session.serial_break {
                    let _ = tx.send(());
                }
            }))
            .on_action(cx.listener(|v, _: &ClearBuffer, window, cx| {
                if v.terminal_focused(window, cx) {
                    v.clear();
                }
            }))
            .on_key_down(cx.listener(Self::on_key))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .on_modifiers_changed(cx.listener(|v, ev: &ModifiersChangedEvent, _, cx| {
                if let Some(r) = v.active_remote() {
                    v.remote_modifiers(ev.modifiers, &r);
                    return;
                }
                if !ev.modifiers.platform && v.hover_link.take().is_some() {
                    cx.notify();
                }
            }))
            .on_key_up(cx.listener(Self::on_key_up))
            .cursor(if link_cursor {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            })
            .size_full()
            .when(own_theme, |d| d.bg(to_hsla(th.background)))
            .px(px(PADDING_X))
            .py(px(PADDING_Y))
            .child(
                canvas(
                    {
                        let entity = entity.clone();
                        move |bounds, window, cx| {
                            let m = metrics(window, &entity.read(cx).session.terminal);
                            let cols = (f32::from(bounds.size.width) / f32::from(m.cell_w)).floor().max(2.0) as u16;
                            let rows = (f32::from(bounds.size.height) / f32::from(m.line_h)).floor().max(1.0) as u16;
                            let scale = window.scale_factor();
                            entity.update(cx, |view, _| {
                                if let Some(r) = &view.session.remote {
                                    *r.viewport.lock().unwrap_or_else(|e| e.into_inner()) =
                                        (f32::from(bounds.size.width), f32::from(bounds.size.height), scale);
                                }
                                view.metrics = Some(m);
                                view.grid_origin = bounds.origin;
                                view.session.refresh_settings();
                                view.session.resize(
                                    GridSize { cols, rows },
                                    f32::from(m.cell_w) as u16,
                                    f32::from(m.line_h) as u16,
                                );
                                // Matches currently on screen.
                                let TerminalView {
                                    session,
                                    search,
                                    words,
                                    words_visible,
                                    ..
                                } = view;
                                words_visible.clear();
                                if let Some(regex) = words.as_mut() {
                                    let term = session.term.lock();
                                    let off = term.grid().display_offset() as i32;
                                    let top = GridPoint::new(Line(-off), Column(0));
                                    let bottom =
                                        GridPoint::new(Line(term.screen_lines() as i32 - 1 - off), term.last_column());
                                    *words_visible = RegexIter::new(top, bottom, Direction::Right, &term, regex)
                                        .take(MAX_VISIBLE_MATCHES)
                                        .collect();
                                }
                                if let Some(s) = search.as_mut() {
                                    s.visible.clear();
                                    if let Some(regex) = s.regex.as_mut() {
                                        let term = session.term.lock();
                                        let off = term.grid().display_offset() as i32;
                                        let top = GridPoint::new(Line(-off), Column(0));
                                        let bottom = GridPoint::new(
                                            Line(term.screen_lines() as i32 - 1 - off),
                                            term.last_column(),
                                        );
                                        s.visible = RegexIter::new(top, bottom, Direction::Right, &term, regex)
                                            .take(MAX_VISIBLE_MATCHES)
                                            .collect();
                                    }
                                }
                            });
                            let view = entity.read(cx);
                            let hl = Highlights {
                                words: &view.words_visible,
                                matches: view.search.as_ref().map(|s| s.visible.as_slice()).unwrap_or(&[]),
                                current: view.search.as_ref().and_then(|s| s.current.as_ref()),
                                link: view.hover_link.as_ref(),
                            };
                            let mut frame = snapshot(&view.session, th, hl);
                            frame.marked = view.marked.clone();
                            (m, frame, view.session.terminal.clone())
                        }
                    },
                    move |bounds, (m, frame, opts), window, cx| {
                        window.handle_input(&focus, ElementInputHandler::new(bounds, entity.clone()), cx);
                        paint_frame(frame, bounds.origin, m, focused, th, &opts, window, cx);
                    },
                )
                .size_full(),
            )
            .when(flash, |d| {
                d.child(div().absolute().inset_0().bg(to_hsla(th.foreground).opacity(0.18)))
            })
            .children(search_bar)
            .children(scroll_bottom_pill)
            .children(menu)
            .into_any_element()
    }
}

/// Where a picture of length `content` starts inside `view`: centred when it
/// fits, else panned so `pointer` (0..1 across the view) shows that part.
fn pan_offset(view: f32, content: f32, pointer: f32) -> f32 {
    if content <= view {
        (view - content) / 2.0
    } else {
        -(content - view) * pointer.clamp(0.0, 1.0)
    }
}

/// ⌘ keys Rusty keeps for itself even when ⌘ goes to the remote desktop as Ctrl.
fn rusty_shortcut(k: &Keystroke) -> bool {
    let m = k.modifiers;
    m.shift
        || m.alt
        || matches!(
            k.key.as_str(),
            "t" | "n"
                | "w"
                | "q"
                | "d"
                | "p"
                | "b"
                | "m"
                | "h"
                | ","
                | "["
                | "]"
                | "1"
                | "2"
                | "3"
                | "4"
                | "5"
                | "6"
                | "7"
                | "8"
                | "9"
                | "tab"
        )
}

impl TerminalView {
    /// The remote desktop, fitted to the pane.
    fn render_remote(&mut self, r: Arc<Remote>, cx: &mut Context<Self>) -> AnyElement {
        let entity = cx.entity();
        let focus = self.focus.clone();
        let rp = r.clone();
        let has_cursor = r.cursor.lock().unwrap_or_else(|e| e.into_inner()).is_some();
        div()
            .id("remote")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_key_up(cx.listener(Self::on_key_up))
            .on_modifiers_changed(cx.listener(|v, ev: &ModifiersChangedEvent, _, _| {
                if let Some(r) = v.active_remote() {
                    v.remote_modifiers(ev.modifiers, &r);
                }
            }))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .size_full()
            .bg(black())
            .when(has_cursor, |d| d.cursor(CursorStyle::None))
            .child(
                canvas(
                    {
                        let (entity, r) = (entity.clone(), r.clone());
                        move |bounds, window, cx| {
                            let scale = window.scale_factor();
                            *r.viewport.lock().unwrap_or_else(|e| e.into_inner()) =
                                (f32::from(bounds.size.width), f32::from(bounds.size.height), scale);
                            let generation = r.generation.load(std::sync::atomic::Ordering::Relaxed);
                            let cached = entity.read(cx).video.clone();
                            if let Some((g, img)) = &cached
                                && *g == generation
                            {
                                return Some(img.clone());
                            }
                            // New frame: upload it, free the previous one.
                            let img = {
                                let s = r.screen.lock().unwrap_or_else(|e| e.into_inner());
                                if s.width == 0 || s.height == 0 {
                                    return None;
                                }
                                let buf = image::RgbaImage::from_raw(s.width, s.height, s.bgra.clone())?;
                                Arc::new(RenderImage::new(vec![image::Frame::new(buf)]))
                            };
                            if let Some((_, old)) = cached {
                                let _ = window.drop_image(old);
                            }
                            entity.update(cx, |v, _| v.video = Some((generation, img.clone())));
                            Some(img)
                        }
                    },
                    move |bounds, img, window, cx| {
                        window.handle_input(&focus, ElementInputHandler::new(bounds, entity.clone()), cx);
                        let Some(img) = img else { return };
                        let isize = img.size(0);
                        let (iw, ih) = (isize.width.0 as f32, isize.height.0 as f32);
                        if iw <= 0.0 || ih <= 0.0 {
                            return;
                        }
                        let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                        let actual = rp.actual_size.load(std::sync::atomic::Ordering::Relaxed);
                        let k = if actual { 1.0 } else { (bw / iw).min(bh / ih) };
                        let (dw, dh) = (iw * k, ih * k);
                        let mouse = window.mouse_position();
                        let mx = f32::from(mouse.x - bounds.origin.x) / bw;
                        let my = f32::from(mouse.y - bounds.origin.y) / bh;
                        let dest = Bounds::new(
                            point(
                                bounds.origin.x + px(pan_offset(bw, dw, mx)),
                                bounds.origin.y + px(pan_offset(bh, dh, my)),
                            ),
                            size(px(dw), px(dh)),
                        );
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            let _ = window.paint_image(dest, Corners::default(), img, 0, false);
                        });
                        entity.update(cx, |v, _| v.video_rect = Some(dest));
                        // The remote pointer, where the mouse is.
                        let cursor = rp.cursor.lock().unwrap_or_else(|e| e.into_inner()).clone();
                        if let Some(c) = cursor
                            && bounds.contains(&mouse)
                        {
                            let cached = entity.read(cx).cursor_img.clone();
                            let cimg = match cached {
                                Some((g, i)) if g == c.generation => Some(i),
                                old => {
                                    if let Some((_, o)) = old {
                                        let _ = window.drop_image(o);
                                    }
                                    let made = image::RgbaImage::from_raw(c.width, c.height, c.bgra.clone())
                                        .map(|b| Arc::new(RenderImage::new(vec![image::Frame::new(b)])));
                                    entity.update(cx, |v, _| v.cursor_img = made.clone().map(|i| (c.generation, i)));
                                    made
                                }
                            };
                            if let Some(cimg) = cimg {
                                let at = point(mouse.x - px(c.hot_x as f32 * k), mouse.y - px(c.hot_y as f32 * k));
                                let csize = size(px(c.width as f32 * k), px(c.height as f32 * k));
                                let _ = window.paint_image(Bounds::new(at, csize), Corners::default(), cimg, 0, false);
                            }
                        }
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{find_url, pan_offset, regex_escape};

    #[test]
    fn panning() {
        // Fits: centred. Larger: follows the pointer from edge to edge.
        assert_eq!(pan_offset(100.0, 60.0, 0.9), 20.0);
        assert_eq!(pan_offset(100.0, 300.0, 0.0), 0.0);
        assert_eq!(pan_offset(100.0, 300.0, 1.0), -200.0);
        assert_eq!(pan_offset(100.0, 300.0, 0.5), -100.0);
    }
    use crate::session::{GridSize, Session};
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::{Boundary, Direction, Line, Point as GridPoint, Side};
    use alacritty_terminal::term::search::RegexSearch;

    #[test]
    fn urls() {
        let row: Vec<char> = "ver https://ejemplo.com/a?b=1. y (http://x.io/p) fin".chars().collect();
        let (s, e, u) = find_url(&row, 8).unwrap();
        assert_eq!(u, "https://ejemplo.com/a?b=1");
        assert_eq!((s, e), (4, 4 + u.chars().count()));
        assert_eq!(find_url(&row, 40).unwrap().2, "http://x.io/p");
        assert!(find_url(&row, 1).is_none());
    }

    #[test]
    fn escaping() {
        assert_eq!(regex_escape("a.b*(c)"), "a\\.b\\*\\(c\\)");
    }

    /// Stepping through matches walks upwards, then down again.
    #[test]
    fn search_navigation() {
        struct NoResize;
        impl crate::session::Resizer for NoResize {
            fn resize(&self, _: GridSize, _: u16, _: u16) {}
        }
        let s = Session::from_streams(
            GridSize { cols: 40, rows: 10 },
            Box::new(std::io::empty()),
            Box::new(std::io::sink()),
            Box::new(NoResize),
        );
        s.write_to_screen("uno error\r\ndos\r\ntres Error\r\ncuatro\r\n");
        let mut regex = RegexSearch::new(&regex_escape("error")).unwrap();
        let term = s.term.lock();
        let origin = GridPoint::new(Line(9), term.last_column());
        let m1 = term
            .search_next(&mut regex, origin, Direction::Left, Side::Right, None)
            .unwrap();
        assert_eq!(m1.start().line, Line(2), "la coincidencia más baja primero");
        let m2 = term
            .search_next(
                &mut regex,
                m1.start().sub(&*term, Boundary::None, 1),
                Direction::Left,
                Side::Right,
                None,
            )
            .unwrap();
        assert_eq!(m2.start().line, Line(0));
        let m3 = term
            .search_next(
                &mut regex,
                m2.end().add(&*term, Boundary::None, 1),
                Direction::Right,
                Side::Left,
                None,
            )
            .unwrap();
        assert_eq!(m3, m1);
    }
}
