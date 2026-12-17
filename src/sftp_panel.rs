//! SFTP side panel. Reuses the SSH tab's authenticated connection and
//! follows it across reconnects.
//!
//! From top to bottom: the title ("name · SFTP", close), the path row (parent,
//! editable path, home, the terminal's folder), the actions (Upload, New folder,
//! hidden files, refresh), the file list, a pinned error bar, the selection
//! footer (Download, Copy path, ⋯; dimmed while nothing is picked), the files
//! being edited locally and the transfers, which name the host they go to.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use gpui::prelude::FluentBuilder;
use gpui::*;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::FileAttributes;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::menu::{Entry as MenuEntry, context_menu_at, prompt_text};
use crate::profiles::Launch;
use crate::ssh::{HandleSlot, SshHandle, runtime};
use crate::terminal_view::TerminalView;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{accent_text, hairline, mono_font, theme, to_hsla};
use crate::ui::ButtonKind;
use crate::workspace::Workspace;

const CHUNK: usize = 256 * 1024;

/// How long a confirmation ("Path copied") stays on screen.
const NOTICE_TIME: Duration = Duration::from_millis(2400);

/// The SSH tab this panel belongs to.
pub struct Source {
    pub label: String,
    pub slot: HandleSlot,
    pub terminal: WeakEntity<TerminalView>,
    pub options: SftpOptions,
}

/// What to do when the destination already has a file with that name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum OnExists {
    /// Uploads ask first; downloads get a new name ("a (1).txt").
    #[default]
    Ask,
    Overwrite,
    Skip,
    /// Only when the source is newer.
    IfNewer,
}

impl OnExists {
    pub const ALL: [OnExists; 4] = [OnExists::Ask, OnExists::Overwrite, OnExists::Skip, OnExists::IfNewer];
    pub fn label(self) -> &'static str {
        match self {
            OnExists::Ask => tr!("Ask"),
            OnExists::Overwrite => tr!("Overwrite"),
            OnExists::Skip => tr!("Skip"),
            OnExists::IfNewer => tr!("Only if newer"),
        }
    }
}

/// SFTP panel settings of an SSH profile.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SftpOptions {
    /// Remote folder to open; empty = the terminal's folder, else home.
    pub remote_dir: String,
    /// Where downloads go; empty = ~/Downloads.
    pub local_dir: String,
    pub show_hidden: bool,
    pub on_exists: OnExists,
    /// Keep modification time and permissions.
    pub preserve: bool,
    /// Files copied at once inside a folder (1 to 8).
    pub parallel: u8,
}

impl Default for SftpOptions {
    fn default() -> Self {
        Self {
            remote_dir: String::new(),
            local_dir: String::new(),
            show_hidden: false,
            on_exists: OnExists::Ask,
            preserve: false,
            parallel: 1,
        }
    }
}

pub const PARALLEL: [u8; 4] = [1, 2, 4, 8];

/// How one transfer treats existing files and metadata.
#[derive(Debug, Clone, Copy, Default)]
pub struct XferOpts {
    pub on_exists: OnExists,
    pub preserve: bool,
    /// 0 or 1 = one file at a time.
    pub parallel: usize,
}

impl From<&SftpOptions> for XferOpts {
    fn from(o: &SftpOptions) -> Self {
        Self {
            on_exists: o.on_exists,
            preserve: o.preserve,
            parallel: o.parallel as usize,
        }
    }
}

/// Copy over an existing file? `dst` = None when there is none; times in
/// seconds since the epoch.
pub fn should_copy(on: OnExists, src: Option<u64>, dst: Option<Option<u64>>) -> bool {
    match dst {
        None => true,
        Some(d) => match on {
            OnExists::Ask | OnExists::Overwrite => true,
            OnExists::Skip => false,
            OnExists::IfNewer => match (src, d) {
                (Some(s), Some(d)) => s > d,
                _ => true,
            },
        },
    }
}

fn secs(t: SystemTime) -> Option<u64> {
    t.duration_since(SystemTime::UNIX_EPOCH).ok().map(|d| d.as_secs())
}

/// Run a future on the SSH runtime and await it from gpui.
async fn on_tokio<T: Send + 'static>(f: impl std::future::Future<Output = T> + Send + 'static) -> T {
    let (tx, rx) = tokio::sync::oneshot::channel();
    runtime().spawn(async move {
        let _ = tx.send(f.await);
    });
    rx.await.expect("tokio task dropped")
}

#[derive(Clone)]
struct Entry {
    name: String,
    is_dir: bool,
    is_link: bool,
    size: u64,
    mode: Option<u32>,
}

#[derive(Clone, Copy, PartialEq)]
enum Dir {
    Up,
    Down,
}

struct Transfer {
    /// Stable handle for progress messages (positions shift when old rows go).
    id: usize,
    cancel: Cancel,
    name: String,
    /// The file or folder on the server.
    remote: String,
    dir: Dir,
    done: u64,
    total: u64,
    status: Option<Result<(), String>>,
    /// Something worth telling about a transfer that otherwise went well.
    note: Option<String>,
    local: Option<PathBuf>,
    started: Instant,
}

/// Asks a running transfer to stop at its next chunk.
#[derive(Clone, Default)]
pub struct Cancel(Arc<std::sync::atomic::AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    fn check(&self) -> Result<(), String> {
        if self.0.load(std::sync::atomic::Ordering::Relaxed) {
            Err(CANCELLED.into())
        } else {
            Ok(())
        }
    }
}

const CANCELLED: &str = "cancelado";

/// Finished transfers kept in the list before the oldest are dropped.
const MAX_FINISHED_TRANSFERS: usize = 50;

enum Progress {
    Total(usize, u64),
    Bytes(usize, u64),
    Note(usize, String),
    Finished(usize, Result<(), String>),
}

/// A remote file opened in a local editor; saved changes are uploaded.
struct Editing {
    local: PathBuf,
    remote: String,
    modified: Option<SystemTime>,
}

pub struct SftpPanel {
    label: String,
    /// `user@host[:port]` of the SSH tab, so transfers name their host.
    address: String,
    source: Option<Source>,
    sftp: Option<Arc<SftpSession>>,
    /// The connection the current SFTP session runs on.
    handle: Option<SshHandle>,
    /// Shown in place of the list while no folder is listed: progress
    /// ("Opening SFTP…") or why it failed.
    status: Option<String>,
    /// SFTP couldn't open: `status` is the error and Retry is offered.
    failed: bool,
    /// The last operation that failed once a folder is listed, pinned under the list.
    error: Option<String>,
    /// Brief confirmation and when it goes away.
    notice: Option<(Instant, SharedString)>,
    home: String,
    cwd: String,
    path_input: Entity<TextInput>,
    entries: Vec<Entry>,
    show_hidden: bool,
    loading: bool,
    /// The folder loading is another one, not a refresh of the listed one.
    navigating: bool,
    transfers: Vec<Transfer>,
    next_transfer: usize,
    editing: Vec<Editing>,
    /// Actions menu of an entry: where it opens and which of its corners sits there.
    menu: Option<(Entry, Point<Pixels>, Corner)>,
    /// Row picked with a single click (by name).
    selected: Option<String>,
    progress_tx: flume::Sender<Progress>,
    _tasks: Vec<Task<()>>,
    _sub: Subscription,
}

pub fn human_size(n: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

/// "50% · 512.0 KB · 256.0 KB/s · 2 s left" for a transfer `secs` seconds in;
/// the percentage and the time left only once the total is known.
fn progress_text(done: u64, total: u64, secs: f32) -> String {
    let secs = secs.max(0.001);
    let rate = done as f32 / secs;
    let pct = if total > 0 {
        let frac = (done as f32 / total as f32).min(1.0);
        format!("{} · ", tr!("{pct}%", pct = (frac * 100.0).floor() as u32))
    } else {
        String::new()
    };
    let eta = if total > done && rate > 1.0 && secs > 1.0 {
        tr!(" · {} left", human_duration((total - done) as f32 / rate))
    } else {
        String::new()
    };
    format!("{pct}{} · {}/s{eta}", human_size(done), human_size(rate as u64))
}

/// "3 s", "2 min 5 s", "1 h 4 min".
pub fn human_duration(secs: f32) -> String {
    let s = secs.max(0.0).round() as u64;
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min {} s", s / 60, s % 60),
        _ => format!("{} h {} min", s / 3600, (s % 3600) / 60),
    }
}

pub fn join_remote(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

pub fn parent_remote(dir: &str) -> String {
    match dir.trim_end_matches('/').rsplit_once('/') {
        Some(("", _)) | None => "/".into(),
        Some((p, _)) => p.into(),
    }
}

/// "rwxr-xr-x" from a mode.
pub fn mode_string(mode: u32) -> String {
    let mut s = String::with_capacity(9);
    for shift in [6, 3, 0] {
        let b = (mode >> shift) & 7;
        s.push(if b & 4 != 0 { 'r' } else { '-' });
        s.push(if b & 2 != 0 { 'w' } else { '-' });
        s.push(if b & 1 != 0 { 'x' } else { '-' });
    }
    s
}

/// The remote directory a shell is in, from its window title
/// ("user@host: ~/dir", "user@host:/var/log"). `~` uses `home`.
pub fn dir_from_title(title: &str, home: &str) -> Option<String> {
    let (_, rest) = title.split_once('@')?;
    let (_, path) = rest.split_once(':')?;
    let path = path.trim();
    let path = if path == "~" {
        home.to_string()
    } else if let Some(r) = path.strip_prefix("~/") {
        join_remote(home, r)
    } else {
        path.to_string()
    };
    path.starts_with('/').then_some(path)
}

// ---- transfers (plain async, also used by tests) ----------------------------------

/// Download `remote` to `local`, reporting bytes as they arrive. Removes the
/// partial file on error.
pub async fn download_file(
    sftp: &SftpSession,
    remote: String,
    local: &Path,
    cancel: &Cancel,
    x: &XferOpts,
    mut on_bytes: impl FnMut(u64),
) -> Result<bool, String> {
    let attrs = sftp.metadata(remote.clone()).await.ok();
    if let Ok(m) = std::fs::metadata(local) {
        let src = attrs.as_ref().and_then(|a| a.mtime).map(u64::from);
        if !should_copy(x.on_exists, src, Some(m.modified().ok().and_then(secs))) {
            on_bytes(attrs.as_ref().and_then(|a| a.size).unwrap_or(0));
            return Ok(false);
        }
    }
    let r = async {
        let mut src = sftp.open(remote).await.map_err(|e| e.to_string())?;
        let mut dst = tokio::fs::File::create(local).await.map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            cancel.check()?;
            let n = src.read(&mut buf).await.map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n]).await.map_err(|e| e.to_string())?;
            on_bytes(n as u64);
        }
        dst.flush().await.map_err(|e| e.to_string())?;
        Ok::<(), String>(())
    }
    .await;
    if r.is_err() {
        let _ = tokio::fs::remove_file(local).await;
    }
    r?;
    if x.preserve
        && let Some(a) = &attrs
    {
        if let Some(t) = a.mtime
            && let Ok(f) = std::fs::File::options().write(true).open(local)
        {
            let _ = f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(u64::from(t)));
        }
        #[cfg(unix)]
        if let Some(mode) = a.permissions {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(local, std::fs::Permissions::from_mode(mode & 0o7777));
        }
    }
    Ok(true)
}

/// Upload `local` to `remote`, reporting bytes as they are sent.
pub async fn upload_file(
    sftp: &SftpSession,
    local: &Path,
    remote: String,
    cancel: &Cancel,
    x: &XferOpts,
    mut on_bytes: impl FnMut(u64),
) -> Result<bool, String> {
    let local_meta = std::fs::metadata(local).ok();
    if matches!(x.on_exists, OnExists::Skip | OnExists::IfNewer)
        && let Ok(m) = sftp.metadata(remote.clone()).await
    {
        let src = local_meta.as_ref().and_then(|m| m.modified().ok()).and_then(secs);
        if !should_copy(x.on_exists, src, Some(m.mtime.map(u64::from))) {
            on_bytes(local_meta.as_ref().map(|m| m.len()).unwrap_or(0));
            return Ok(false);
        }
    }
    // Times and mode to give the copy, when keeping them.
    let keep = x.preserve.then(|| {
        let m = local_meta.as_ref();
        let t = m.and_then(|m| m.modified().ok()).and_then(secs).map(|s| s as u32);
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            m.map(|m| m.permissions().mode() & 0o7777)
        };
        #[cfg(not(unix))]
        let mode = None;
        FileAttributes {
            mtime: t,
            atime: t,
            permissions: mode,
            ..FileAttributes::empty()
        }
    });
    let mut src = tokio::fs::File::open(local).await.map_err(|e| e.to_string())?;
    // Write to a sibling temp file and rename it over the target, so a failed
    // upload never leaves the remote file truncated. Falls back to writing in
    // place when that isn't possible (target is a symlink or special file, or
    // the folder doesn't allow creating files).
    let existing = sftp.symlink_metadata(remote.clone()).await.ok();
    let replaceable = existing
        .as_ref()
        .is_none_or(|m| m.permissions.is_none() || m.is_regular());
    let tmp = format!("{remote}.cefiro-terminal-part-{:08x}", upload_nonce());
    let staged = if replaceable {
        sftp.create(tmp.clone()).await.ok()
    } else {
        None
    };
    let in_place = staged.is_none();
    let mut dst = match staged {
        Some(f) => f,
        None => sftp.create(remote.clone()).await.map_err(|e| e.to_string())?,
    };
    let copied: Result<(), String> = async {
        let mut buf = vec![0u8; CHUNK];
        loop {
            cancel.check()?;
            let n = src.read(&mut buf).await.map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n]).await.map_err(|e| e.to_string())?;
            on_bytes(n as u64);
        }
        dst.shutdown().await.map_err(|e| e.to_string())
    }
    .await;
    drop(dst);
    if in_place {
        copied?;
        if let Some(a) = keep {
            let _ = sftp.set_metadata(remote, a).await;
        }
        return Ok(true);
    }
    if let Err(e) = copied {
        let _ = sftp.remove_file(tmp).await;
        return Err(e);
    }
    if let Some(a) = keep {
        let _ = sftp.set_metadata(tmp.clone(), a).await;
    } else if let Some(mode) = existing.as_ref().and_then(|m| m.permissions) {
        // Keep the mode of the file being replaced (best effort).
        let attrs = FileAttributes {
            permissions: Some(mode & 0o7777),
            ..FileAttributes::empty()
        };
        let _ = sftp.set_metadata(tmp.clone(), attrs).await;
    }
    // Atomic replace where the server supports it; plain SFTP rename refuses
    // to overwrite, so the old file is removed first in that case.
    if matches!(sftp.posix_rename(tmp.clone(), remote.clone()).await, Ok(true)) {
        return Ok(true);
    }
    if sftp.rename(tmp.clone(), remote.clone()).await.is_ok() {
        return Ok(true);
    }
    if existing.is_some() {
        let _ = sftp.remove_file(remote.clone()).await;
    }
    match sftp.rename(tmp.clone(), remote).await {
        Ok(()) => Ok(true),
        Err(e) => {
            let _ = sftp.remove_file(tmp).await;
            Err(e.to_string())
        }
    }
}

fn upload_nonce() -> u32 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let t = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    t ^ std::process::id().rotate_left(16) ^ COUNTER.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9e37_79b9)
}

/// Every file under a local folder: dirs, and (path, relative path, size).
fn walk_local(root: &Path) -> (Vec<PathBuf>, Vec<(PathBuf, String, u64)>) {
    let (mut dirs, mut files) = (Vec::new(), Vec::new());
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        dirs.push(d.clone());
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
            if m.is_dir() {
                stack.push(p);
            } else if m.is_file() {
                let rel = p.strip_prefix(root).unwrap_or(&p).to_string_lossy().to_string();
                files.push((p, rel, m.len()));
            }
        }
    }
    (dirs, files)
}

/// Copy `$jobs` with up to `$x.parallel` at once, in this task (so nothing
/// has to be `'static`). `$copy` gets a job and a byte reporter and returns
/// `Result<bool>` (false = skipped). Evaluates to how many were skipped.
macro_rules! run_jobs {
    ($jobs:expr, $x:expr, $cancel:expr, $on_bytes:expr, |$job:pat_param, $report:ident| $copy:expr) => {{
        use std::sync::Mutex;
        let queue = Mutex::new(std::collections::VecDeque::from($jobs));
        let on_bytes = Mutex::new($on_bytes);
        let skipped = std::sync::atomic::AtomicUsize::new(0);
        // Set by the first failure so the other workers stop taking files.
        let stop = Cancel::default();
        let n = $x.parallel.clamp(1, 8);
        let worker = |slot: usize| {
            let (queue, on_bytes, skipped, stop) = (&queue, &on_bytes, &skipped, &stop);
            async move {
                if slot >= n {
                    return Ok::<(), String>(());
                }
                loop {
                    $cancel.check()?;
                    stop.check()?;
                    let Some($job) = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front() else {
                        return Ok(());
                    };
                    let $report = |b: u64| (on_bytes.lock().unwrap_or_else(|e| e.into_inner()))(b);
                    match $copy.await {
                        Ok(true) => {}
                        Ok(false) => {
                            skipped.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        Err(e) => {
                            stop.cancel();
                            return Err(e);
                        }
                    }
                }
            }
        };
        let r = tokio::join!(
            worker(0),
            worker(1),
            worker(2),
            worker(3),
            worker(4),
            worker(5),
            worker(6),
            worker(7)
        );
        let all = [r.0, r.1, r.2, r.3, r.4, r.5, r.6, r.7];
        // The first real error wins over the stop the others saw.
        let first = all
            .iter()
            .find_map(|r| r.as_ref().err().filter(|e| e.as_str() != CANCELLED))
            .or_else(|| all.iter().find_map(|r| r.as_ref().err()))
            .cloned();
        match first {
            Some(e) => Err(e),
            None => Ok(skipped.into_inner()),
        }
    }};
}

/// Upload a folder into `remote_parent`. Returns how many files were skipped.
pub async fn upload_dir(
    sftp: &SftpSession,
    local: &Path,
    remote_parent: &str,
    cancel: &Cancel,
    x: &XferOpts,
    mut on_total: impl FnMut(u64),
    on_bytes: impl FnMut(u64) + Send,
) -> Result<usize, String> {
    let name = local
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .ok_or(tr!("folder without a name"))?;
    let (dirs, files) = walk_local(local);
    on_total(files.iter().map(|f| f.2).sum());
    let base = join_remote(remote_parent, &name);
    for d in dirs {
        let rel = d.strip_prefix(local).unwrap_or(&d).to_string_lossy().to_string();
        let target = if rel.is_empty() {
            base.clone()
        } else {
            join_remote(&base, &rel)
        };
        // Already existing folders are fine.
        if sftp.create_dir(target.clone()).await.is_err() && !sftp.try_exists(target.clone()).await.unwrap_or(false) {
            return Err(tr!("couldn't create {target}", target = target));
        }
    }
    let jobs: Vec<(PathBuf, String)> = files
        .into_iter()
        .map(|(p, rel, _)| (p, join_remote(&base, &rel)))
        .collect();
    run_jobs!(jobs, x, cancel, on_bytes, |(path, remote), report| upload_file(
        sftp, &path, remote, cancel, x, report
    ))
}

/// Validate a single remote filename before joining it onto any local path.
/// Rejects path traversal (`..`, `.`), the separator `/`, NUL bytes, and absolute paths.
/// A backslash is an ordinary character in a name, both on the server and on macOS.
fn validate_remote_name(name: &str) -> Result<&str, String> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return Err(tr!("invalid remote file name: “{name}”", name = name));
    }
    let mut comps = Path::new(name).components();
    match (comps.next(), comps.next()) {
        (Some(std::path::Component::Normal(_)), None) => Ok(name),
        _ => Err(tr!("unsafe remote file name: “{name}”", name = name)),
    }
}

type RemoteTree = (Vec<String>, Vec<(String, String, u64)>, Vec<String>);

/// Everything under a remote folder: relative dirs, regular files (path, rel, size), and symlinks.
/// Enforces max depth and skips symlinks instead of recursing into them.
async fn walk_remote(sftp: &SftpSession, root: &str) -> Result<RemoteTree, String> {
    const MAX_DEPTH: usize = 64;
    const MAX_ENTRIES: usize = 50_000;
    let (mut dirs, mut files, mut symlinks) = (Vec::new(), Vec::new(), Vec::new());
    let mut stack = vec![(root.to_string(), String::new(), 0usize)];
    let mut seen = 0usize;
    while let Some((dir, rel, depth)) = stack.pop() {
        if depth > MAX_DEPTH {
            return Err(tr!("folder tree too deep (>64 levels)").into());
        }
        dirs.push(rel.clone());
        for e in sftp.read_dir(dir.clone()).await.map_err(|e| e.to_string())? {
            let name = e.file_name();
            if name == "." || name == ".." {
                continue;
            }
            validate_remote_name(&name)?;
            seen += 1;
            if seen > MAX_ENTRIES {
                return Err(tr!("too many items in the folder (>50,000)").into());
            }
            let m = e.metadata();
            let r = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let full = join_remote(&dir, &name);
            if m.is_symlink() {
                symlinks.push(full);
            } else if m.is_dir() {
                stack.push((full, r, depth + 1));
            } else {
                files.push((full, r, m.len()));
            }
        }
    }
    Ok((dirs, files, symlinks))
}

/// Download a remote folder into `local`. Symlinks are skipped for safety;
/// returns how many were left out.
/// What a folder download left out.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct DirDownload {
    pub symlinks: usize,
    pub skipped: usize,
}

pub async fn download_dir(
    sftp: &SftpSession,
    remote: &str,
    local: &Path,
    cancel: &Cancel,
    x: &XferOpts,
    mut on_total: impl FnMut(u64),
    on_bytes: impl FnMut(u64) + Send,
) -> Result<DirDownload, String> {
    let (dirs, files, symlinks) = walk_remote(sftp, remote).await?;
    on_total(files.iter().map(|f| f.2).sum());
    for d in dirs {
        tokio::fs::create_dir_all(local.join(&d))
            .await
            .map_err(|e| e.to_string())?;
    }
    let jobs: Vec<(String, PathBuf)> = files.into_iter().map(|(p, rel, _)| (p, local.join(rel))).collect();
    let skipped: usize = run_jobs!(jobs, x, cancel, on_bytes, |(path, dst), report| download_file(
        sftp, path, &dst, cancel, x, report
    ))?;
    Ok(DirDownload {
        symlinks: symlinks.len(),
        skipped,
    })
}

/// Delete a remote folder and everything in it (symlinks are unlinked, never followed).
pub async fn remove_dir_all(sftp: &SftpSession, remote: &str) -> Result<(), String> {
    let (mut dirs, files, symlinks) = walk_remote(sftp, remote).await?;
    for path in symlinks {
        sftp.remove_file(path).await.map_err(|e| e.to_string())?;
    }
    for (path, _, _) in files {
        sftp.remove_file(path).await.map_err(|e| e.to_string())?;
    }
    // Deepest first; "" (the root itself) last.
    dirs.sort_by_key(|d| std::cmp::Reverse(if d.is_empty() { 0 } else { d.matches('/').count() + 1 }));
    for d in dirs {
        let p = if d.is_empty() {
            remote.to_string()
        } else {
            join_remote(remote, &d)
        };
        sftp.remove_dir(p).await.map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn unique_path(p: PathBuf) -> PathBuf {
    if !p.exists() {
        return p;
    }
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let ext = p
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let dir = p.parent().map(|d| d.to_path_buf()).unwrap_or_default();
    (1..)
        .map(|i| dir.join(format!("{stem} ({i}){ext}")))
        .find(|c| !c.exists())
        .unwrap()
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

fn open_in_editor(path: &Path) {
    let path = path.to_path_buf();
    // Run off the UI thread so LaunchServices never blocks rendering.
    std::thread::spawn(move || {
        let ok = std::process::Command::new("open")
            .arg(&path)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            let _ = std::process::Command::new("open").arg("-t").arg(&path).spawn();
        }
    });
}

// ---- panel ---------------------------------------------------------------------------

impl Drop for SftpPanel {
    fn drop(&mut self) {
        for e in self.editing.drain(..) {
            if let Some(dir) = e.local.parent() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }
}

impl SftpPanel {
    pub fn new(source: Option<Source>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (progress_tx, progress_rx) = flume::unbounded::<Progress>();
        let progress_task = cx.spawn(async move |this, cx| {
            while let Ok(first) = progress_rx.recv_async().await {
                let mut batch = vec![first];
                batch.extend(progress_rx.try_iter());
                let refresh = this.update(cx, |p, cx| {
                    let mut refresh = false;
                    for msg in batch {
                        match msg {
                            Progress::Total(i, n) => {
                                if let Some(t) = p.transfers.iter_mut().find(|t| t.id == i) {
                                    t.total = n;
                                }
                            }
                            Progress::Bytes(i, n) => {
                                if let Some(t) = p.transfers.iter_mut().find(|t| t.id == i) {
                                    t.done += n;
                                }
                            }
                            Progress::Note(i, note) => {
                                if let Some(t) = p.transfers.iter_mut().find(|t| t.id == i) {
                                    t.note = Some(note);
                                }
                            }
                            Progress::Finished(i, r) => {
                                if let Some(t) = p.transfers.iter_mut().find(|t| t.id == i) {
                                    refresh |= t.dir == Dir::Up && r.is_ok();
                                    t.status = Some(r);
                                }
                            }
                        }
                    }
                    cx.notify();
                    refresh
                });
                match refresh {
                    Ok(true) => {
                        let _ = this.update(cx, |p, cx| p.refresh(cx));
                    }
                    Ok(false) => {}
                    Err(_) => break,
                }
            }
        });
        // Uploads edited files when they are saved.
        let watch_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let Ok(()) = this.update(cx, |p, cx| p.check_edits(cx)) else {
                    break;
                };
            }
        });

        let path_input = cx.new(|cx| TextInput::new(tr!("/remote/path"), cx));
        let sub = cx.subscribe_in(&path_input, window, |p, input, ev: &InputEvent, _, cx| match ev {
            InputEvent::Submit => {
                let path = input.read(cx).text().trim().to_string();
                let path = if path == "~" {
                    p.home.clone()
                } else if let Some(r) = path.strip_prefix("~/") {
                    join_remote(&p.home, r)
                } else {
                    path
                };
                if !path.is_empty() {
                    p.cd(path, cx);
                }
            }
            InputEvent::Cancel => {
                let cwd = p.cwd.clone();
                input.update(cx, |i, cx| {
                    i.set_text(cwd);
                    cx.notify();
                });
            }
            _ => {}
        });

        let mut panel = Self {
            label: String::new(),
            address: String::new(),
            source: None,
            sftp: None,
            handle: None,
            status: None,
            failed: false,
            error: None,
            notice: None,
            home: String::new(),
            cwd: String::new(),
            path_input,
            entries: Vec::new(),
            show_hidden: false,
            loading: false,
            navigating: false,
            transfers: Vec::new(),
            next_transfer: 0,
            editing: Vec::new(),
            menu: None,
            selected: None,
            progress_tx,
            _tasks: vec![progress_task, watch_task],
            _sub: sub,
        };
        match source {
            None => panel.status = Some(tr!("This tab isn't SSH. Focus an SSH tab to see its files.").into()),
            Some(src) => {
                panel.label = src.label.clone();
                panel.address = src
                    .terminal
                    .upgrade()
                    .and_then(|t| t.read(cx).session().launch.as_ref().map(Launch::address))
                    .unwrap_or_default();
                panel.show_hidden = src.options.show_hidden;
                panel.source = Some(src);
                panel.connect(cx);
            }
        }
        panel
    }

    /// The profile's SFTP settings (defaults when there is no SSH tab).
    fn options(&self) -> SftpOptions {
        self.source.as_ref().map(|s| s.options.clone()).unwrap_or_default()
    }

    fn current_handle(&self) -> Option<SshHandle> {
        self.source
            .as_ref()?
            .slot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Open SFTP on the tab's connection, waiting for it to authenticate.
    fn connect(&mut self, cx: &mut Context<Self>) {
        if self.source.is_none() {
            return;
        }
        if let Some(handle) = self.current_handle() {
            self.open(handle, cx);
            return;
        }
        self.status = Some(tr!("Waiting for the SSH tab to finish connecting…").into());
        self.failed = false;
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let Ok(handle) = this.update(cx, |p, _| p.current_handle()) else {
                    return;
                };
                if let Some(handle) = handle {
                    let _ = this.update(cx, |p, cx| p.open(handle, cx));
                    return;
                }
            }
        });
        // One-shot: runs to completion on its own (it only holds a weak panel).
        task.detach();
    }

    fn open(&mut self, handle: SshHandle, cx: &mut Context<Self>) {
        self.failed = false;
        self.loading = true;
        self.status = Some(tr!("Opening SFTP…").into());
        self.handle = Some(handle.clone());
        let task = cx.spawn(async move |this, cx| {
            let res = on_tokio(async move {
                let ch = handle.channel_open_session().await.map_err(|e| e.to_string())?;
                ch.request_subsystem(true, "sftp").await.map_err(|e| e.to_string())?;
                let sftp = SftpSession::new(ch.into_stream()).await.map_err(|e| e.to_string())?;
                let home = sftp.canonicalize(".".to_string()).await.map_err(|e| e.to_string())?;
                Ok::<_, String>((Arc::new(sftp), home.to_string()))
            })
            .await;
            let _ = this.update(cx, |p, cx| match res {
                Ok((sftp, home)) => {
                    p.sftp = Some(sftp);
                    p.status = None;
                    p.home = home.clone();
                    // Start in the profile's folder, else where the shell is.
                    let chosen = p.options().remote_dir.trim().to_string();
                    let start = if !p.cwd.is_empty() {
                        p.cwd.clone()
                    } else if chosen == "~" {
                        home
                    } else if let Some(r) = chosen.strip_prefix("~/") {
                        join_remote(&home, r)
                    } else if !chosen.is_empty() {
                        chosen
                    } else {
                        p.terminal_dir(cx).unwrap_or(home)
                    };
                    p.cd(start, cx);
                }
                Err(e) => {
                    p.loading = false;
                    p.status = Some(tr!("Couldn't open SFTP: {e}", e = e));
                    p.failed = true;
                    cx.notify();
                }
            });
        });
        // One-shot: runs to completion on its own (it only holds a weak panel).
        task.detach();
    }

    /// The shell's current directory (OSC 7, else the window title).
    fn terminal_dir(&self, cx: &App) -> Option<String> {
        let term = self.source.as_ref()?.terminal.upgrade()?;
        let v = term.read(cx);
        if let Some(d) = v
            .session()
            .reported_cwd
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            return Some(d);
        }
        dir_from_title(&v.title, &self.home)
    }

    /// After a reconnect, errors come from the old session: reopen on the new one.
    fn handle_error(&mut self, e: String, cx: &mut Context<Self>) {
        let reconnected = match (&self.handle, self.current_handle()) {
            (Some(a), Some(b)) => !Arc::ptr_eq(a, &b),
            (Some(_), None) => true,
            _ => false,
        };
        if reconnected {
            self.sftp = None;
            self.connect(cx);
        } else if self.cwd.is_empty() {
            // Nothing listed yet (e.g. the start folder is missing): say why in its place.
            self.status = Some(e);
            cx.notify();
        } else {
            self.error = Some(e);
            cx.notify();
        }
    }

    fn cd(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(sftp) = self.sftp.clone() else { return };
        self.navigating = path != self.cwd;
        self.loading = true;
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            let p = path.clone();
            let res = on_tokio(async move {
                // Resolve symlinks and "..".
                let p = sftp.canonicalize(p).await.map_err(|e| e.to_string())?.to_string();
                let rd = sftp.read_dir(p.clone()).await.map_err(|e| e.to_string())?;
                let mut v: Vec<Entry> = rd
                    .map(|e| {
                        let m = e.metadata();
                        Entry {
                            name: e.file_name().to_string(),
                            is_dir: m.is_dir(),
                            is_link: m.is_symlink(),
                            size: m.len(),
                            mode: m.permissions,
                        }
                    })
                    .filter(|e| e.name != "." && e.name != "..")
                    .collect();
                v.sort_by(|a, b| {
                    b.is_dir
                        .cmp(&a.is_dir)
                        .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                });
                Ok::<_, String>((p, v))
            })
            .await;
            let _ = this.update(cx, |p, cx| {
                p.loading = false;
                p.navigating = false;
                match res {
                    Ok((dir, entries)) => {
                        // A refresh keeps the picked row while it is still there.
                        let same = dir == p.cwd;
                        p.selected = p
                            .selected
                            .take()
                            .filter(|n| same && entries.iter().any(|e| &e.name == n));
                        p.cwd = dir.clone();
                        p.entries = entries;
                        p.status = None;
                        p.error = None;
                        p.path_input.update(cx, |i, cx| {
                            i.set_text(dir);
                            cx.notify();
                        });
                    }
                    Err(e) => p.handle_error(format!("{path}: {e}"), cx),
                }
                cx.notify();
            });
        });
        // One-shot: runs to completion on its own (it only holds a weak panel).
        task.detach();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let cwd = self.cwd.clone();
        if !cwd.is_empty() {
            self.cd(cwd, cx);
        }
    }

    fn new_transfer(
        &mut self,
        name: String,
        remote: String,
        dir: Dir,
        total: u64,
        local: Option<PathBuf>,
    ) -> (usize, Cancel) {
        // Drop the oldest finished rows so a long session doesn't pile them up.
        let finished = self.transfers.iter().filter(|t| t.status.is_some()).count();
        let mut excess = finished.saturating_sub(MAX_FINISHED_TRANSFERS);
        self.transfers.retain(|t| {
            if excess > 0 && t.status.is_some() {
                excess -= 1;
                false
            } else {
                true
            }
        });
        let id = self.next_transfer;
        self.next_transfer += 1;
        let cancel = Cancel::default();
        self.transfers.push(Transfer {
            id,
            cancel: cancel.clone(),
            name,
            remote,
            dir,
            done: 0,
            total,
            status: None,
            note: None,
            local,
            started: Instant::now(),
        });
        (id, cancel)
    }

    fn cancel_transfer(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some(t) = self.transfers.iter().find(|t| t.id == id && t.status.is_none()) {
            t.cancel.cancel();
            cx.notify();
        }
    }

    fn download(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        let Some(sftp) = self.sftp.clone() else { return };
        let Ok(safe_name) = validate_remote_name(&entry.name) else {
            self.error = Some(tr!("Invalid remote name: {}", entry.name));
            cx.notify();
            return;
        };
        self.error = None;
        let o = self.options();
        let chosen = o.local_dir.trim();
        let downloads = if chosen.is_empty() {
            dirs::download_dir()
        } else {
            Some(crate::ssh_config::expand_tilde(chosen))
        }
        .filter(|d| std::fs::create_dir_all(d).is_ok())
        .unwrap_or_else(|| {
            let d = std::env::temp_dir().join("cefiro-terminal-downloads");
            let _ = std::fs::create_dir_all(&d);
            d
        });
        let x = XferOpts::from(&o);
        // "Ask" keeps both copies; the other choices act on the same name.
        let local = if x.on_exists == OnExists::Ask {
            unique_path(downloads.join(safe_name))
        } else {
            downloads.join(safe_name)
        };
        let remote = join_remote(&self.cwd, &entry.name);
        let is_dir = entry.is_dir;
        let label = if is_dir {
            format!("{}/", entry.name)
        } else {
            entry.name.clone()
        };
        let (idx, cancel) = self.new_transfer(label, remote.clone(), Dir::Down, entry.size, Some(local.clone()));
        let tx = self.progress_tx.clone();
        runtime().spawn(async move {
            let (t1, t2) = (tx.clone(), tx.clone());
            let total = |n| {
                let _ = t1.send(Progress::Total(idx, n));
            };
            let bytes = |n| {
                let _ = t2.send(Progress::Bytes(idx, n));
            };
            let r = if is_dir {
                download_dir(&sftp, &remote, &local, &cancel, &x, total, bytes)
                    .await
                    .map(|d| {
                        let mut notes = Vec::new();
                        if d.symlinks > 0 {
                            notes.push(tr!("{} symbolic link(s) not downloaded", d.symlinks));
                        }
                        if d.skipped > 0 {
                            notes.push(tr!("{} file(s) already existed and were skipped", d.skipped));
                        }
                        if !notes.is_empty() {
                            let _ = tx.send(Progress::Note(idx, notes.join(" · ")));
                        }
                    })
            } else {
                download_file(&sftp, remote, &local, &cancel, &x, bytes)
                    .await
                    .map(|copied| {
                        if !copied {
                            let _ = tx.send(Progress::Note(idx, tr!("Already existed; not downloaded").into()));
                        }
                    })
            };
            let _ = tx.send(Progress::Finished(idx, r));
        });
        cx.notify();
    }

    fn upload(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(sftp) = self.sftp.clone() else { return };
        // No folder listed yet: there is nowhere to put them.
        if self.cwd.is_empty() {
            return;
        }
        self.error = None;
        let x = XferOpts::from(&self.options());
        for local in paths {
            let name = local
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let is_dir = local.is_dir();
            if !is_dir && !local.is_file() {
                continue;
            }
            let total = if is_dir {
                0
            } else {
                std::fs::metadata(&local).map(|m| m.len()).unwrap_or(0)
            };
            let cwd = self.cwd.clone();
            let (idx, cancel) = self.new_transfer(
                if is_dir { format!("{name}/") } else { name.clone() },
                join_remote(&cwd, &name),
                Dir::Up,
                total,
                None,
            );
            let tx = self.progress_tx.clone();
            let sftp = sftp.clone();
            runtime().spawn(async move {
                let (t1, t2) = (tx.clone(), tx.clone());
                let total = |n| {
                    let _ = t1.send(Progress::Total(idx, n));
                };
                let bytes = |n| {
                    let _ = t2.send(Progress::Bytes(idx, n));
                };
                let r = if is_dir {
                    upload_dir(&sftp, &local, &cwd, &cancel, &x, total, bytes)
                        .await
                        .map(|skipped| {
                            if skipped > 0 {
                                let _ = tx.send(Progress::Note(
                                    idx,
                                    tr!("{skipped} file(s) already existed and were skipped", skipped = skipped),
                                ));
                            }
                        })
                } else {
                    upload_file(&sftp, &local, join_remote(&cwd, &name), &cancel, &x, bytes)
                        .await
                        .map(|copied| {
                            if !copied {
                                let _ = tx.send(Progress::Note(idx, tr!("Already existed; not uploaded").into()));
                            }
                        })
                };
                let _ = tx.send(Progress::Finished(idx, r));
            });
        }
        cx.notify();
    }

    /// Upload after asking, when something with the same name is already there.
    fn confirm_upload(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if self.options().on_exists != OnExists::Ask {
            self.upload(paths, cx);
            return;
        }
        let clashes: Vec<String> = paths
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            .filter(|n| self.entries.iter().any(|e| &e.name == n))
            .collect();
        if clashes.is_empty() {
            self.upload(paths, cx);
            return;
        }
        let title = if clashes.len() == 1 {
            tr!("“{}” already exists on the server", clashes[0])
        } else {
            tr!("{} items already exist on the server", clashes.len())
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            &title,
            Some(tr!("If you continue, files with the same name will be overwritten.")),
            &[tr!("Overwrite"), tr!("Cancel")],
            cx,
        );
        let task = cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |p, cx| p.upload(paths, cx));
            }
        });
        // One-shot: runs to completion on its own (it only holds a weak panel).
        task.detach();
    }

    /// One picker for files and folders: `upload` handles each path by its kind.
    fn pick_upload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: Some(tr!("Upload").into()),
        });
        let task = cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update_in(cx, |p, window, cx| p.confirm_upload(paths, window, cx));
            }
        });
        // One-shot: runs to completion on its own (it only holds a weak panel).
        task.detach();
    }

    /// Run a remote operation, then refresh (or show the error).
    fn remote_op<F, Fut>(&mut self, what: &'static str, f: F, cx: &mut Context<Self>)
    where
        F: FnOnce(Arc<SftpSession>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<(), String>> + Send + 'static,
    {
        let Some(sftp) = self.sftp.clone() else { return };
        self.error = None;
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            let res = on_tokio(f(sftp)).await;
            let _ = this.update(cx, |p, cx| match res {
                Ok(()) => p.refresh(cx),
                Err(e) => {
                    p.handle_error(format!("{what}: {e}"), cx);
                    cx.notify();
                }
            });
        });
        // One-shot: runs to completion on its own (it only holds a weak panel).
        task.detach();
    }

    fn mkdir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let cwd = self.cwd.clone();
        window.defer(cx, move |window, cx| {
            prompt_text(window, cx, tr!("New folder"), "", tr!("Create"), move |name, _, cx| {
                let name = name.trim().to_string();
                if validate_remote_name(&name).is_err() {
                    return Err(tr!("Invalid name.").into());
                }
                let path = join_remote(&cwd, &name);
                let _ = this.update(cx, |p, cx| {
                    p.remote_op(
                        tr!("Couldn't create"),
                        move |s| async move { s.create_dir(path).await.map_err(|e| e.to_string()) },
                        cx,
                    )
                });
                Ok(())
            });
        });
    }

    fn rename(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let cwd = self.cwd.clone();
        window.defer(cx, move |window, cx| {
            let old = entry.name.clone();
            let title = tr!("Rename “{old}”", old = old);
            prompt_text(window, cx, title, old.clone(), tr!("Rename"), move |name, _, cx| {
                let name = name.trim().to_string();
                if name.is_empty() {
                    return Err(tr!("Invalid name.").into());
                }
                // A path moves the file; a plain name renames it here.
                let to = if name.starts_with('/') {
                    name
                } else {
                    join_remote(&cwd, &name)
                };
                let from = join_remote(&cwd, &old);
                let _ = this.update(cx, |p, cx| {
                    p.remote_op(
                        tr!("Couldn't rename"),
                        move |s| async move { s.rename(from, to).await.map_err(|e| e.to_string()) },
                        cx,
                    )
                });
                Ok(())
            });
        });
    }

    fn chmod(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let path = join_remote(&self.cwd, &entry.name);
        let mode = entry.mode.map(|m| m & 0o7777);
        let current = mode.map(|m| format!("{m:o}")).unwrap_or_else(|| "644".into());
        let shown = mode.map(|m| format!(" ({})", mode_string(m))).unwrap_or_default();
        window.defer(cx, move |window, cx| {
            let title = tr!("Permissions of “{}”{shown}", entry.name, shown = shown);
            prompt_text(window, cx, title, current, tr!("Apply"), move |text, _, cx| {
                let mode = u32::from_str_radix(text.trim(), 8)
                    .ok()
                    .filter(|m| *m <= 0o7777)
                    .ok_or_else(|| tr!("Enter the permissions in octal, e.g. 644 or 755.").to_string())?;
                let path = path.clone();
                let _ = this.update(cx, |p, cx| {
                    p.remote_op(
                        tr!("Couldn't change the permissions"),
                        move |s| async move {
                            let attrs = FileAttributes {
                                permissions: Some(mode),
                                ..FileAttributes::empty()
                            };
                            s.set_metadata(path, attrs).await.map_err(|e| e.to_string())
                        },
                        cx,
                    )
                });
                Ok(())
            });
        });
    }

    fn delete(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        let remote = join_remote(&self.cwd, &entry.name);
        let detail = if entry.is_dir {
            tr!("The folder and everything in it will be deleted on the server. This can't be undone.")
        } else {
            tr!("It will be deleted on the server and can't be undone.")
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            &tr!("Delete “{}”?", entry.name),
            Some(detail),
            &[tr!("Delete"), tr!("Cancel")],
            cx,
        );
        let task = cx.spawn(async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let is_dir = entry.is_dir;
            let _ = this.update(cx, |p, cx| {
                p.remote_op(
                    tr!("Couldn't delete"),
                    move |s| async move {
                        if is_dir {
                            remove_dir_all(&s, &remote).await
                        } else {
                            s.remove_file(remote).await.map_err(|e| e.to_string())
                        }
                    },
                    cx,
                )
            });
        });
        // One-shot: runs to completion on its own (it only holds a weak panel).
        task.detach();
    }

    /// Download to a private (0700/0600) cache folder and open with the default editor;
    /// saves are uploaded back by `check_edits` and cleaned up on stop/drop.
    fn edit(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        let Some(sftp) = self.sftp.clone() else { return };
        let Ok(safe_name) = validate_remote_name(&entry.name) else {
            self.error = Some(tr!("Invalid remote name: {}", entry.name));
            cx.notify();
            return;
        };
        self.error = None;
        let remote = join_remote(&self.cwd, safe_name);
        if let Some(e) = self.editing.iter().find(|e| e.remote == remote) {
            open_in_editor(&e.local);
            return;
        }
        let dir = dirs::cache_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("Cefiro Terminal/edit")
            .join(crate::profiles::new_id("e"));
        let _ = std::fs::create_dir_all(&dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        let local = dir.join(safe_name);
        let (idx, cancel) = self.new_transfer(
            tr!("{safe_name} (edit)", safe_name = safe_name),
            remote.clone(),
            Dir::Down,
            entry.size,
            None,
        );
        let tx = self.progress_tx.clone();
        let (l, r) = (local.clone(), remote.clone());
        let task = cx.spawn(async move |this, cx| {
            let tx2 = tx.clone();
            let res = on_tokio(async move {
                let overwrite = XferOpts {
                    on_exists: OnExists::Overwrite,
                    ..Default::default()
                };
                let r = download_file(&sftp, r, &l, &cancel, &overwrite, |n| {
                    let _ = tx2.send(Progress::Bytes(idx, n));
                })
                .await
                .map(|_| ());
                #[cfg(unix)]
                if r.is_ok() {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&l, std::fs::Permissions::from_mode(0o600));
                }
                r
            })
            .await;
            let ok = res.is_ok();
            let _ = tx.send(Progress::Finished(idx, res));
            if ok {
                let _ = this.update(cx, |p, cx| {
                    if !p.editing.iter().any(|e| e.remote == remote) {
                        p.editing.push(Editing {
                            modified: mtime(&local),
                            local: local.clone(),
                            remote,
                        });
                    }
                    open_in_editor(&local);
                    cx.notify();
                });
            }
        });
        // One-shot: runs to completion on its own (it only holds a weak panel).
        task.detach();
    }

    fn check_edits(&mut self, cx: &mut Context<Self>) {
        let Some(sftp) = self.sftp.clone() else { return };
        let mut changed = Vec::new();
        for e in &mut self.editing {
            let m = mtime(&e.local);
            if m.is_some() && m != e.modified {
                e.modified = m;
                changed.push((e.local.clone(), e.remote.clone()));
            }
        }
        for (local, remote) in changed {
            let name = local
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let total = std::fs::metadata(&local).map(|m| m.len()).unwrap_or(0);
            let (idx, cancel) =
                self.new_transfer(tr!("{name} (saved)", name = name), remote.clone(), Dir::Up, total, None);
            let tx = self.progress_tx.clone();
            let sftp = sftp.clone();
            runtime().spawn(async move {
                let t = tx.clone();
                let overwrite = XferOpts {
                    on_exists: OnExists::Overwrite,
                    ..Default::default()
                };
                let r = upload_file(&sftp, &local, remote, &cancel, &overwrite, |n| {
                    let _ = t.send(Progress::Bytes(idx, n));
                })
                .await
                .map(|_| ());
                let _ = tx.send(Progress::Finished(idx, r));
            });
            cx.notify();
        }
    }

    fn open_entry(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        // Symlinks are tried as folders; cd reports an error if they aren't.
        if entry.is_dir || entry.is_link {
            let path = join_remote(&self.cwd, &entry.name);
            self.cd(path, cx);
        }
    }

    fn copy_path(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(join_remote(&self.cwd, &entry.name)));
        self.show_notice(tr!("Path copied"), cx);
    }

    /// A brief confirmation floating at the bottom of the panel.
    fn show_notice(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let until = Instant::now() + NOTICE_TIME;
        self.notice = Some((until, text.into()));
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_TIME).await;
            let _ = this.update(cx, |p, cx| {
                if p.notice.as_ref().is_some_and(|(u, _)| *u == until) {
                    p.notice = None;
                    cx.notify();
                }
            });
        });
        // One-shot: runs to completion on its own (it only holds a weak panel).
        task.detach();
    }

    /// Listed, unless it is a dotfile and hidden files are off.
    fn is_shown(&self, entry: &Entry) -> bool {
        self.show_hidden || !entry.name.starts_with('.')
    }

    /// The row picked with a click, while it is still listed and shown.
    fn selected_entry(&self) -> Option<&Entry> {
        let name = self.selected.as_deref()?;
        self.entries.iter().find(|e| e.name == name && self.is_shown(e))
    }

    fn render_menu(&self, entry: Entry, pos: Point<Pixels>, corner: Corner, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.entity().downgrade();
        let w = weak.clone();
        let on_close = Rc::new(move |_: &mut Window, cx: &mut App| {
            let _ = w.update(cx, |p, cx| {
                p.menu = None;
                cx.notify();
            });
        });
        let act = |f: fn(&mut SftpPanel, Entry, &mut Window, &mut Context<SftpPanel>)| {
            let (w, e) = (weak.clone(), entry.clone());
            move |window: &mut Window, cx: &mut App| {
                let e = e.clone();
                let _ = w.update(cx, |p, cx| f(p, e, window, cx));
            }
        };
        // Named at the top: from the selection footer it opens away from its row.
        let mut items = vec![MenuEntry::label(entry.name.clone())];
        if entry.is_dir {
            items.push(MenuEntry::item(tr!("Open"), act(|p, e, _, cx| p.open_entry(&e, cx))));
            items.push(MenuEntry::item(
                tr!("Download folder"),
                act(|p, e, _, cx| p.download(&e, cx)),
            ));
        } else {
            items.push(MenuEntry::item(tr!("Edit locally"), act(|p, e, _, cx| p.edit(&e, cx))));
            items.push(MenuEntry::item(tr!("Download"), act(|p, e, _, cx| p.download(&e, cx))));
        }
        items.extend([
            MenuEntry::Separator,
            MenuEntry::item(tr!("Rename…"), act(|p, e, w, cx| p.rename(e, w, cx))),
            MenuEntry::item(tr!("Permissions…"), act(|p, e, w, cx| p.chmod(e, w, cx))),
            MenuEntry::item(tr!("Copy path"), act(|p, e, _, cx| p.copy_path(&e, cx))),
            MenuEntry::Separator,
            MenuEntry::item(
                if entry.is_dir {
                    tr!("Delete folder…")
                } else {
                    tr!("Delete…")
                },
                act(|p, e, w, cx| p.delete(e, w, cx)),
            )
            .danger(),
        ]);
        context_menu_at(pos, corner, items, on_close).into_any_element()
    }

    /// "name · SFTP" and the close button, in every state so the panel can always be closed.
    fn render_title(&self, cx: &mut Context<Self>) -> Div {
        let t = theme();
        let title = if self.label.is_empty() {
            tr!("SFTP files").to_string()
        } else {
            format!("{} · SFTP", self.label)
        };
        div()
            .flex_none()
            .min_h(px(44.))
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(14.))
            .pr(px(9.))
            .border_b_1()
            .border_color(hairline(t))
            .child(crate::ui::icon("folder", 15., accent_text(t)))
            .child(
                div()
                    .id("sftp-title")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title)
                    .when(!self.address.is_empty(), |d| {
                        d.tooltip(crate::ui::tooltip(self.address.clone()))
                    }),
            )
            .child(
                crate::ui::icon_btn("sftp-close", "close", 26., false)
                    .tooltip(crate::ui::tooltip(tr!("Close files (⇧⌘F)")))
                    .on_click(cx.listener(|_, _, window, cx| {
                        // The panel only shows while open, so toggling closes it.
                        if let Some(Some(ws)) = window.root::<Workspace>() {
                            ws.update(cx, |ws, cx| ws.toggle_sftp(window, cx));
                        }
                    })),
            )
    }

    /// Parent folder, the editable path, home and the terminal's folder.
    fn render_path_row(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(10.))
            .pt(px(10.))
            .pb(px(6.))
            .child(
                crate::ui::icon_btn("parent", "arrow-left", 28., false)
                    .tooltip(crate::ui::tooltip(tr!("Parent folder")))
                    .on_click(cx.listener(|p, _, _, cx| {
                        let parent = parent_remote(&p.cwd);
                        p.cd(parent, cx)
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family(mono_font())
                    .child(self.path_input.clone()),
            )
            .child(
                crate::ui::icon_btn("home", "home", 28., false)
                    .tooltip(crate::ui::tooltip(tr!("Home folder")))
                    .on_click(cx.listener(|p, _, _, cx| {
                        let h = p.home.clone();
                        p.cd(h, cx)
                    })),
            )
            .child(
                crate::ui::icon_btn("term-dir", "target", 28., false)
                    .tooltip(crate::ui::tooltip(tr!("Go to the terminal's folder")))
                    .on_click(cx.listener(|p, _, _, cx| match p.terminal_dir(cx) {
                        Some(d) => p.cd(d, cx),
                        None => {
                            p.error = Some(
                                tr!("The terminal's current folder is unknown (needs the title or OSC 7).").into(),
                            );
                            cx.notify();
                        }
                    })),
            )
    }

    /// Upload and New folder, then the view controls: hidden files and refresh.
    fn render_actions(&self, cx: &mut Context<Self>) -> Div {
        let hidden = self.show_hidden;
        div()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .pt(px(2.))
            .pb(px(10.))
            .border_b_1()
            .border_color(hairline(theme()))
            .child(
                crate::ui::btn_icon("upload", "upload", tr!("Upload"), ButtonKind::Secondary)
                    .tooltip(crate::ui::tooltip(tr!("Upload files or folders…")))
                    .on_click(cx.listener(|p, _, window, cx| p.pick_upload(window, cx))),
            )
            .child(
                crate::ui::btn_icon("new-folder", "folder-plus", tr!("New folder"), ButtonKind::Ghost)
                    .on_click(cx.listener(|p, _, window, cx| p.mkdir(window, cx))),
            )
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(
                        crate::ui::toggle_btn("hidden", if hidden { "eye" } else { "eye-off" }, None, hidden)
                            .tooltip(crate::ui::tooltip(if hidden {
                                tr!("Hide hidden files")
                            } else {
                                tr!("Show hidden files")
                            }))
                            .on_click(cx.listener(|p, _, _, cx| {
                                p.show_hidden = !p.show_hidden;
                                cx.notify();
                            })),
                    )
                    .child(
                        crate::ui::icon_btn("refresh", "refresh", 26., false)
                            .tooltip(crate::ui::tooltip(tr!("Refresh")))
                            .on_click(cx.listener(|p, _, _, cx| p.refresh(cx))),
                    ),
            )
    }

    /// The folder's entries, or what stands in for them: progress, an error
    /// or an empty folder.
    fn render_list(&self, connected: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = theme();
        let mut list = div()
            .id("sftp-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .py(px(6.))
            .gap(px(1.))
            // The current folder stays dimmed while another one loads (not on
            // a refresh, which runs after every upload and change).
            .when(self.loading && self.navigating && !self.entries.is_empty(), |d| {
                d.opacity(0.6)
            })
            // A click on the empty part of the list drops the selection (rows
            // stop their clicks from getting here).
            .on_click(cx.listener(|p, _, _, cx| {
                if p.selected.take().is_some() {
                    cx.notify();
                }
            }));
        let shown = self.entries.iter().filter(|e| self.is_shown(e)).count();
        if let Some(s) = &self.status {
            // With SFTP open, a status means the first folder couldn't be listed.
            if self.failed || connected {
                list = list.child(list_error(s.clone()).when(self.failed, |d| {
                    d.child(
                        crate::ui::btn_icon("retry", "refresh", tr!("Retry"), ButtonKind::Secondary)
                            .on_click(cx.listener(|p, _, _, cx| p.connect(cx))),
                    )
                }));
            } else {
                list = list.child(list_progress(s.clone()));
            }
        } else if self.loading && self.entries.is_empty() {
            list = list.child(list_progress(tr!("Loading…")));
        } else if connected && shown == 0 {
            list = list.child(
                div()
                    .m(px(14.))
                    .p(px(20.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(hairline(t))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .child(crate::ui::icon("upload", 20., to_hsla(t.muted)))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(to_hsla(t.muted))
                            .child(if self.entries.is_empty() {
                                tr!("Empty folder")
                            } else {
                                tr!("Only hidden files")
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(to_hsla(t.muted))
                            .child(tr!("Drag files or folders here to upload them")),
                    ),
            );
        }
        for (i, e) in self.entries.iter().enumerate() {
            if self.is_shown(e) {
                list = list.child(self.render_row(i, e, cx));
            }
        }
        list
    }

    fn render_row(&self, i: usize, e: &Entry, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = theme();
        let accent = accent_text(t);
        let (entry, entry_menu, entry_ctx) = (e.clone(), e.clone(), e.clone());
        let is_selected = self.selected.as_deref() == Some(e.name.as_str());
        let (icon_name, icon_color) = if e.is_dir {
            ("folder", accent)
        } else if e.is_link {
            ("link", to_hsla(t.ansi[6]))
        } else {
            ("file", to_hsla(t.muted))
        };
        let trailing = if e.is_dir {
            crate::ui::icon("chevron-right", 12., to_hsla(t.muted)).into_any_element()
        } else {
            div()
                .flex_none()
                .text_size(px(11.))
                .text_color(to_hsla(t.muted))
                .child(human_size(e.size))
                .into_any_element()
        };
        div()
            .id(("entry", i))
            .group("row")
            .relative()
            .flex_none()
            .h(px(30.))
            .mx(px(6.))
            .px(px(9.))
            .rounded(px(6.))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(9.))
            .text_size(px(12.5))
            // Selected: an accent tint and a stripe, so it isn't told by color alone.
            .when(is_selected, |d| {
                d.bg(to_hsla(t.accent).opacity(0.14)).text_color(accent).child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(7.))
                        .bottom(px(7.))
                        .w(px(2.))
                        .rounded(px(1.))
                        .bg(to_hsla(t.accent)),
                )
            })
            .when(!is_selected, |d| d.hover(|d| d.bg(to_hsla(t.surface_hover))))
            .child(crate::ui::icon(
                icon_name,
                15.,
                if is_selected { accent } else { icon_color },
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(if e.is_dir || is_selected {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .child(e.name.clone()),
            )
            .child(trailing)
            .child(
                crate::ui::icon_btn(("more", i), "more", 22., false)
                    .invisible()
                    .group_hover("row", |s| s.visible())
                    .on_click(cx.listener(move |p, ev: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        p.menu = Some((entry_menu.clone(), ev.position(), Corner::TopLeft));
                        cx.notify();
                    })),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |p, ev: &MouseDownEvent, _, cx| {
                    p.selected = Some(entry_ctx.name.clone());
                    p.menu = Some((entry_ctx.clone(), ev.position, Corner::TopLeft));
                    cx.notify();
                }),
            )
            // Click selects, double click opens (Finder style).
            .on_click(cx.listener(move |p, ev: &ClickEvent, _, cx| {
                // Not for the list, whose click clears the selection.
                cx.stop_propagation();
                p.selected = Some(entry.name.clone());
                if ev.click_count() >= 2 {
                    if entry.is_dir || entry.is_link {
                        p.open_entry(&entry, cx);
                    } else {
                        p.download(&entry, cx);
                    }
                }
                cx.notify();
            }))
    }

    /// The last operation that failed, pinned under the list until it is
    /// dismissed or a folder loads.
    fn render_error(&self, message: String, cx: &mut Context<Self>) -> Div {
        // The bar keeps its block layout, so a long message wraps; the close
        // button sits in the right padding, where the text can't push it out.
        crate::ui::error_bar(message).relative().pl(px(12.)).pr(px(36.)).child(
            crate::ui::icon_btn("dismiss-error", "close", 18., false)
                .absolute()
                .top(px(8.))
                .right(px(10.))
                .tooltip(crate::ui::tooltip(tr!("Close")))
                .on_click(cx.listener(|p, _, _, cx| {
                    p.error = None;
                    cx.notify();
                })),
        )
    }

    /// Download, Copy path and ⋯ (every other action) for the picked row.
    /// With nothing picked the row stays, dimmed and inert: were it to appear
    /// on the first click, the list would shrink under the pointer and a double
    /// click's second press would land on these buttons.
    fn render_selection(&self, entry: Option<Entry>, cx: &mut Context<Self>) -> Div {
        let label = match &entry {
            Some(e) if e.is_dir => tr!("Download folder"),
            _ => tr!("Download"),
        };
        let download = crate::ui::btn_icon("sel-download", "download", label, ButtonKind::Secondary)
            .flex_1()
            .min_w_0();
        let copy = crate::ui::icon_btn("sel-copy", "clipboard", 29., false);
        let more = crate::ui::icon_btn("sel-more", "more", 29., false);
        let row = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .py(px(9.))
            .border_t_1()
            .border_color(hairline(theme()));
        let Some(entry) = entry else {
            // A cover on top takes the pointer, so the dimmed buttons don't
            // light up on hover either.
            return row
                .relative()
                .children([download, copy, more].map(|b| b.opacity(0.55).cursor_default()))
                .child(div().absolute().inset_0().occlude());
        };
        let (download_entry, copy_entry, more_entry) = (entry.clone(), entry.clone(), entry);
        // A second press (the end of a double click on a row) isn't meant for them.
        row.child(download.on_click(cx.listener(move |p, ev: &ClickEvent, _, cx| {
            if ev.click_count() > 1 {
                return;
            }
            p.download(&download_entry, cx);
            p.selected = None;
            cx.notify();
        })))
        .child(copy.tooltip(crate::ui::tooltip(tr!("Copy path"))).on_click(cx.listener(
            move |p, ev: &ClickEvent, _, cx| {
                if ev.click_count() > 1 {
                    return;
                }
                p.copy_path(&copy_entry, cx);
            },
        )))
        .child(
            more.tooltip(crate::ui::tooltip(tr!("More actions")))
                .on_click(cx.listener(move |p, ev: &ClickEvent, _, cx| {
                    if ev.click_count() > 1 {
                        return;
                    }
                    // Opens upward, over the list.
                    p.menu = Some((more_entry.clone(), ev.position(), Corner::BottomRight));
                    cx.notify();
                })),
        )
    }

    /// Files open in a local editor; their saves are uploaded.
    fn render_editing(&self, cx: &mut Context<Self>) -> Div {
        let t = theme();
        let mut col = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(4.))
            .px(px(12.))
            .py(px(8.))
            .border_t_1()
            .border_color(hairline(t))
            .child(caption(tr!("EDITING LOCALLY")));
        for (i, e) in self.editing.iter().enumerate() {
            let name = e
                .local
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let local = e.local.clone();
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .child(crate::ui::icon("edit", 12., to_hsla(t.muted)))
                    .child(
                        div()
                            .id(("edit-open", i))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .cursor_pointer()
                            .hover(|d| d.text_color(accent_text(theme())))
                            .child(name)
                            .on_click(move |_, _, _| open_in_editor(&local)),
                    )
                    .child(
                        div()
                            .id(("edit-stop", i))
                            .px(px(7.))
                            .py(px(2.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .text_size(px(11.))
                            .text_color(to_hsla(t.muted))
                            .hover(|d| d.bg(to_hsla(t.surface_hover)).text_color(to_hsla(t.foreground)))
                            .child(tr!("Stop"))
                            .on_click(cx.listener(move |p, _, _, cx| {
                                if i < p.editing.len() {
                                    let removed = p.editing.remove(i);
                                    if let Some(dir) = removed.local.parent() {
                                        let _ = std::fs::remove_dir_all(dir);
                                    }
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        col
    }

    /// Newest first: each with its progress, speed and time left, or how it
    /// ended; the header names the host they go to or come from.
    fn render_transfers(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = theme();
        let finished = self.transfers.iter().filter(|t| t.status.is_some()).count();
        let host = if self.address.is_empty() {
            self.label.clone()
        } else {
            self.address.clone()
        };
        let mut col = div()
            .id("transfers")
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(12.))
            .max_h(px(200.))
            .overflow_y_scroll()
            .border_t_1()
            .border_color(hairline(t))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(caption(tr!("TRANSFERS")))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(mono_font())
                            .text_size(px(11.))
                            .text_color(to_hsla(t.muted))
                            .when(!host.is_empty(), |d| d.child(format!("· {host}"))),
                    )
                    .when(finished > 0, |d| {
                        d.child(
                            div()
                                .id("clear-transfers")
                                .flex_none()
                                .px(px(6.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .text_size(px(11.))
                                .text_color(accent_text(t))
                                .hover(|d| d.bg(to_hsla(t.surface_hover)))
                                .child(tr!("Clear"))
                                .on_click(cx.listener(|p, _, _, cx| {
                                    p.transfers.retain(|t| t.status.is_none());
                                    cx.notify();
                                })),
                        )
                    }),
            );
        for tr in self.transfers.iter().rev().take(20) {
            let i = tr.id;
            let running = tr.status.is_none();
            let frac = if tr.total > 0 {
                (tr.done as f32 / tr.total as f32).min(1.0)
            } else if tr.status.is_some() {
                1.0
            } else {
                0.0
            };
            let (label, color) = match &tr.status {
                None => (
                    progress_text(tr.done, tr.total, tr.started.elapsed().as_secs_f32()),
                    t.accent,
                ),
                Some(Ok(())) => {
                    let done = if tr.dir == Dir::Down && tr.local.is_some() {
                        tr!("Show in Finder")
                    } else {
                        tr!("Done")
                    };
                    match &tr.note {
                        Some(note) => (format!("{done} · {note}"), t.ansi[3]),
                        None => (done.to_string(), t.ansi[2]),
                    }
                }
                Some(Err(e)) if e == CANCELLED => (tr!("Cancelled").to_string(), t.muted),
                Some(Err(e)) => (tr!("Error: {e}", e = e), t.ansi[1]),
            };
            let reveal = tr
                .local
                .clone()
                .filter(|_| tr.dir == Dir::Down && matches!(tr.status, Some(Ok(()))));
            let is_link = reveal.is_some();
            let ink = if running { accent_text(t) } else { to_hsla(color) };
            // Where it goes or comes from: the host, then the path there.
            let location = if self.address.is_empty() {
                tr.remote.clone()
            } else {
                format!("{}\n{}", self.address, tr.remote)
            };
            col = col.child(
                div()
                    .id(("transfer", i))
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(crate::ui::icon(
                                if tr.dir == Dir::Up { "upload" } else { "download" },
                                14.,
                                ink,
                            ))
                            .child(
                                div()
                                    .id(("transfer-name", i))
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .tooltip(crate::ui::tooltip(location))
                                    .child(tr.name.clone()),
                            )
                            .when(running, |d| {
                                d.child(
                                    crate::ui::icon_btn(("cancel-transfer", i), "close", 20., false)
                                        .tooltip(crate::ui::tooltip(tr!("Cancel")))
                                        .on_click(cx.listener(move |p, _, _, cx| p.cancel_transfer(i, cx))),
                                )
                            }),
                    )
                    .child(crate::ui::progress_bar(frac, to_hsla(color)))
                    .child(
                        div()
                            .text_size(px(11.))
                            .when(running, |d| d.truncate().text_color(to_hsla(t.muted)))
                            .when(!running, |d| {
                                d.font_weight(FontWeight::MEDIUM)
                                    .text_color(if is_link { accent_text(t) } else { ink })
                            })
                            .when(is_link, |d| d.underline())
                            .child(label),
                    )
                    .when_some(reveal, |d, path| {
                        d.cursor_pointer().on_click(move |_, _, cx| cx.reveal_path(&path))
                    }),
            );
        }
        col
    }
}

/// Small muted caption over a section of the panel.
fn caption(text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(to_hsla(theme().muted))
        .child(text.into())
}

/// Progress shown in place of the file list ("Opening SFTP…").
fn list_progress(text: impl Into<SharedString>) -> Div {
    div()
        .px(px(16.))
        .py(px(14.))
        .text_size(px(12.5))
        .text_color(to_hsla(theme().muted))
        .child(text.into())
}

/// Why nothing is listed, in place of the file list; the caller may add a
/// button under the message.
fn list_error(text: impl Into<SharedString>) -> Div {
    let t = theme();
    let red = to_hsla(t.ansi[1]);
    div()
        .mx(px(12.))
        .my(px(8.))
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(red.opacity(0.3))
        .bg(red.opacity(0.08))
        .flex()
        .flex_col()
        .items_start()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(8.))
                .child(crate::ui::icon("alert", 15., red))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.5))
                        .text_color(to_hsla(t.foreground))
                        .child(text.into()),
                ),
        )
}

impl Render for SftpPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        let connected = self.sftp.is_some();
        // A folder is listed, so there is somewhere to upload to.
        let listed = connected && !self.cwd.is_empty();

        let title = self.render_title(cx);
        let path_row = connected.then(|| self.render_path_row(cx));
        let actions = listed.then(|| self.render_actions(cx));
        let list = self.render_list(connected, cx);
        let error = self.error.clone().map(|e| self.render_error(e, cx));
        // Always there once a folder is listed, so picking a row doesn't resize the list.
        let footer = listed.then(|| self.render_selection(self.selected_entry().cloned(), cx));
        let editing = (!self.editing.is_empty()).then(|| self.render_editing(cx));
        let transfers = (!self.transfers.is_empty()).then(|| self.render_transfers(cx));
        let menu = self
            .menu
            .clone()
            .map(|(e, pos, corner)| self.render_menu(e, pos, corner, cx));
        let notice = self
            .notice
            .as_ref()
            .map(|(_, text)| crate::ui::notice_pill(text.clone()));

        div()
            .id("sftp-panel")
            .relative()
            .w(px(crate::settings::get().sftp_width))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(crate::theme::chrome_bg(t))
            .border_l_1()
            .border_color(hairline(t))
            .on_drop(
                cx.listener(|p, paths: &ExternalPaths, window, cx| {
                    p.confirm_upload(paths.paths().to_vec(), window, cx)
                }),
            )
            .drag_over::<ExternalPaths>(|s, _, _, _| {
                let t = theme();
                s.bg(to_hsla(t.surface_hover)).border_color(to_hsla(t.accent))
            })
            .child(title)
            .children(path_row)
            .children(actions)
            .child(list)
            .children(error)
            .children(footer)
            .children(editing)
            .children(transfers)
            .children(menu)
            .children(notice)
    }
}

#[cfg(test)]
mod tests {
    use super::{dir_from_title, human_size, join_remote, mode_string, parent_remote};

    #[test]
    fn remote_paths() {
        assert_eq!(join_remote("/home/u", "a.txt"), "/home/u/a.txt");
        assert_eq!(join_remote("/", "etc"), "/etc");
        assert_eq!(parent_remote("/home/u"), "/home");
        assert_eq!(parent_remote("/home"), "/");
        assert_eq!(parent_remote("/"), "/");
    }

    #[test]
    fn durations() {
        assert_eq!(super::human_duration(4.4), "4 s");
        assert_eq!(super::human_duration(125.0), "2 min 5 s");
        assert_eq!(super::human_duration(3840.0), "1 h 4 min");
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1536), "1.5 KB");
    }

    #[test]
    fn transfer_progress() {
        use super::progress_text;
        assert_eq!(
            progress_text(512 * 1024, 1024 * 1024, 2.0),
            "50% · 512.0 KB · 256.0 KB/s · 2 s left"
        );
        // A folder before its size is known: no percentage nor time left.
        assert_eq!(progress_text(1536, 0, 0.5), "1.5 KB · 3.0 KB/s");
        // Done but not reported yet: no time left.
        assert_eq!(progress_text(2048, 2048, 2.0), "100% · 2.0 KB · 1.0 KB/s");
    }

    #[test]
    fn modes() {
        assert_eq!(mode_string(0o755), "rwxr-xr-x");
        assert_eq!(mode_string(0o640), "rw-r-----");
    }

    #[test]
    fn title_dirs() {
        assert_eq!(
            dir_from_title("ana@web1: ~/src", "/home/ana").as_deref(),
            Some("/home/ana/src")
        );
        assert_eq!(dir_from_title("root@db:/var/log", "/root").as_deref(), Some("/var/log"));
        assert_eq!(dir_from_title("ana@web1: ~", "/home/ana").as_deref(), Some("/home/ana"));
        assert_eq!(dir_from_title("vim notas.txt", "/home/ana"), None);
    }

    #[test]
    fn existing_files() {
        use super::{OnExists, should_copy};
        // Nothing there: always copy.
        assert!(should_copy(OnExists::Skip, Some(5), None));
        assert!(should_copy(OnExists::Overwrite, Some(5), Some(Some(9))));
        assert!(!should_copy(OnExists::Skip, Some(5), Some(Some(1))));
        assert!(should_copy(OnExists::IfNewer, Some(9), Some(Some(5))));
        assert!(!should_copy(OnExists::IfNewer, Some(5), Some(Some(5))));
        // Unknown times: copy rather than lose a change.
        assert!(should_copy(OnExists::IfNewer, None, Some(Some(5))));
    }
}
