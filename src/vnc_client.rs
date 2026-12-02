//! VNC sessions (RFB via `vnc-rs`): VNC password or Apple Remote Desktop
//! (macOS user + password), Tight/ZRLE/TRLE/CopyRect/Raw.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use vnc::{PixelFormat, VncConnector, VncEncoding, VncEvent, X11Event};

use crate::profiles::Launch;
use crate::remote::{Input, Remote, char_keysym, keysym, mod_keysym};
use crate::session::{GridSize, Resizer, Session};
use crate::ssh::{ChanReader, ChanWriter, Tty, runtime};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VncTarget {
    pub host: String,
    pub port: u16,
    /// macOS account for Apple Remote Desktop auth; empty = VNC password.
    #[serde(default)]
    pub user: String,
    /// Profile id whose password is in the Keychain.
    #[serde(default)]
    pub keychain_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

impl VncTarget {
    pub fn label(&self) -> String {
        self.name.clone().unwrap_or_else(|| format!("vnc {}", self.host))
    }
}

struct NoResize;
impl Resizer for NoResize {
    fn resize(&self, _: GridSize, _: u16, _: u16) {}
}

pub fn connect_session(target: VncTarget) -> Session {
    let (screen_tx, screen_rx) = flume::unbounded::<Vec<u8>>();
    let (keys_tx, keys_rx) = flume::unbounded::<Vec<u8>>();
    let mut session = Session::from_streams(
        GridSize { cols: 80, rows: 24 },
        Box::new(ChanReader {
            rx: screen_rx,
            pending: Vec::new(),
        }),
        Box::new(ChanWriter(keys_tx)),
        Box::new(NoResize),
    );
    session.launch = Some(Launch::Vnc(target.clone()));
    let (remote, input) = Remote::new(session.waker());
    session.remote = Some(remote.clone());
    session.link = remote.link.clone();
    let tty = Tty::new(screen_tx, keys_rx);

    runtime().spawn(async move {
        loop {
            crate::session::set_link(&remote.link, crate::session::LINK_CONNECTING);
            // A panic in the connection must not leave the tab stuck.
            let (t, y, rm, i) = (target.clone(), tty.clone(), remote.clone(), input.clone());
            let r = match runtime().spawn(async move { run(&t, &y, &rm, &i).await }).await {
                Ok(r) => r,
                Err(e) => Err(anyhow!("error interno de la conexión VNC: {e}")),
            };
            remote.set_active(false);
            let why = match r {
                Ok(()) => {
                    crate::session::set_link(&remote.link, crate::session::LINK_DOWN);
                    break;
                }
                Err(e) => format!("{e:#}"),
            };
            crate::session::set_link(&remote.link, crate::session::LINK_DOWN);
            tty.error(&format!("\n{why}"));
            tty.info(crate::session::RECONNECT_HINT);
            if !crate::session::wait_reconnect_choice_async(&tty.keys).await {
                break;
            }
        }
    });
    session
}

/// Copy text to the macOS clipboard off the async executor (capped at 1 MiB).
pub fn set_clipboard(text: &str) {
    if text.len() > 1024 * 1024 {
        return;
    }
    let data = text.as_bytes().to_vec();
    std::thread::spawn(move || {
        use std::io::Write;
        if let Ok(mut p) = std::process::Command::new("pbcopy")
            .stdin(std::process::Stdio::piped())
            .spawn()
        {
            if let Some(mut i) = p.stdin.take() {
                let _ = i.write_all(&data);
            }
            let _ = p.wait();
        }
    });
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host.trim().to_ascii_lowercase().as_str(), "localhost" | "127.0.0.1" | "::1")
}

async fn run(target: &VncTarget, tty: &Tty, remote: &Arc<Remote>, input: &flume::Receiver<Input>) -> Result<()> {
    tty.info(&format!("Conectando a {}:{} (VNC)…", target.host, target.port));
    if !is_loopback_host(&target.host) {
        tty.info("Aviso: VNC no cifra el tráfico de pantalla ni teclado. Usa un túnel SSH en redes no confiables.");
    }
    let tcp = tokio::time::timeout(
        Duration::from_secs(15),
        tokio::net::TcpStream::connect((target.host.as_str(), target.port)),
    )
    .await
    .map_err(|_| anyhow!("tiempo de espera agotado"))??;

    let saved = crate::keychain::get_async(target.keychain_id.clone()).await;
    let typed: Arc<Mutex<Option<String>>> = Arc::default();
    // Set once the server has actually been handed the password.
    let password_sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let user_wait = Arc::new(crate::ssh::UserWait::default());
    let mut connector = VncConnector::new(tcp);
    if target.user.is_empty() {
        // Asked only if the server wants a VNC password.
        let (t, saved, typed) = (tty.clone(), saved.clone(), typed.clone());
        let (sent, waiting) = (password_sent.clone(), user_wait.clone());
        connector = connector.set_auth_method(async move {
            sent.store(true, std::sync::atomic::Ordering::SeqCst);
            if let Some(p) = saved {
                return Ok(p);
            }
            let _waiting = crate::ssh::UserWaitGuard::new(&waiting);
            let p = t
                .read_line("Contraseña VNC: ", false)
                .await
                .map_err(|_| vnc::VncError::NoPassword)?;
            *typed.lock().unwrap_or_else(|e| e.into_inner()) = Some(p.clone());
            Ok(p)
        });
    } else {
        let pass = match saved.clone() {
            Some(p) => p,
            None => {
                let p = tty
                    .read_line(&format!("Contraseña de {} en {}: ", target.user, target.host), false)
                    .await?;
                *typed.lock().unwrap_or_else(|e| e.into_inner()) = Some(p.clone());
                p
            }
        };
        connector = connector.set_ard_credentials(target.user.clone(), pass);
    }
    let starting = connector
        .add_encoding(VncEncoding::Tight)
        .add_encoding(VncEncoding::Zrle)
        .add_encoding(VncEncoding::Trle)
        .add_encoding(VncEncoding::CopyRect)
        .add_encoding(VncEncoding::Raw)
        .add_encoding(VncEncoding::DesktopSizePseudo)
        .allow_shared(true)
        .set_pixel_format(PixelFormat::bgra())
        .build()?
        .try_start();
    // The handshake has no timeout of its own, and must stop if the tab closes.
    let started = tokio::select! {
        r = crate::ssh::timeout_excluding_prompts(Duration::from_secs(20), &user_wait, starting) => {
            r.ok_or_else(|| anyhow!("tiempo de espera agotado en el saludo VNC"))?
        }
        _ = crate::remote::until_closed(input) => return Ok(()),
    };
    let vnc = started
        .map_err(|e| {
            // By error type, not message text: a rejection right after the
            // password went out, or an explicit auth failure.
            let is_auth_err = match &e {
                vnc::VncError::WrongPassword | vnc::VncError::ArdAuthFailed(_) => true,
                vnc::VncError::General(_) => password_sent.load(std::sync::atomic::Ordering::SeqCst),
                _ => false,
            };
            if is_auth_err
                && saved.is_some()
                && let Some(id) = &target.keychain_id
            {
                crate::keychain::forget(id);
            }
            anyhow!("VNC: {e}")
        })?
        .finish()?;
    if let (Some(id), Some(p)) = (&target.keychain_id, typed.lock().unwrap_or_else(|e| e.into_inner()).take()) {
        crate::keychain::set(id, &p);
    }
    tty.info("Conectado.");

    let mut refresh = tokio::time::interval(Duration::from_millis(33));
    refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut buttons = 0u8;
    // The server may push clipboard text at any time. It only replaces the
    // local clipboard while the user is working on this desktop.
    let mut last_input: Option<std::time::Instant> = None;
    let clipboard_ok =
        |last: Option<std::time::Instant>| last.is_some_and(|t| t.elapsed() < Duration::from_secs(60));
    loop {
        tokio::select! {
            ev = vnc.recv_event() => {
                let ev = ev.map_err(|e| anyhow!("VNC: {e}"))?;
                handle_event(ev, remote, clipboard_ok(last_input))?;
                // Drain what is already there before repainting.
                while let Ok(Some(ev)) = vnc.poll_event().await {
                    handle_event(ev, remote, clipboard_ok(last_input))?;
                }
                remote.changed();
            }
            i = input.recv_async() => {
                let Ok(i) = i else { break };
                last_input = Some(std::time::Instant::now());
                let events: Vec<X11Event> = match i {
                    Input::Mouse { x, y, buttons: b } => {
                        buttons = b;
                        vec![X11Event::PointerEvent((x, y, b).into())]
                    }
                    Input::Wheel { x, y, dy, dx } => {
                        let mut v = Vec::new();
                        let mut push = |bit: u8, n: i32| {
                            for _ in 0..n.unsigned_abs().min(20) {
                                v.push(X11Event::PointerEvent((x, y, buttons | bit).into()));
                                v.push(X11Event::PointerEvent((x, y, buttons).into()));
                            }
                        };
                        push(if dy > 0 { 8 } else { 16 }, dy);
                        push(if dx > 0 { 64 } else { 32 }, dx);
                        v
                    }
                    Input::Key { key, down } => {
                        keysym(&key).map(|k| vec![X11Event::KeyEvent((k, down).into())]).unwrap_or_default()
                    }
                    Input::Modifier { which, down } => vec![X11Event::KeyEvent((mod_keysym(which), down).into())],
                    Input::Text(t) => t
                        .chars()
                        .flat_map(|c| {
                            let k = match c {
                                '\n' | '\r' => 0xff0d,
                                '\t' => 0xff09,
                                _ => char_keysym(c),
                            };
                            [X11Event::KeyEvent((k, true).into()), X11Event::KeyEvent((k, false).into())]
                        })
                        .collect(),
                    Input::Clipboard(_) => Vec::new(),
                    Input::Close => {
                        let _ = vnc.close().await;
                        return Ok(());
                    }
                };
                for e in events {
                    vnc.input(e).await.map_err(|e| anyhow!("VNC: {e}"))?;
                }
            }
            _ = refresh.tick() => {
                vnc.input(X11Event::Refresh).await.map_err(|e| anyhow!("VNC: {e}"))?;
            }
        }
    }
    Ok(())
}

fn handle_event(ev: VncEvent, remote: &Remote, allow_clipboard: bool) -> Result<()> {
    match ev {
        VncEvent::SetResolution(s) => {
            remote
                .screen
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .resize(s.width as u32, s.height as u32);
            remote.set_active(true);
        }
        VncEvent::RawImage(r, data) => {
            remote
                .screen
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .blit(r.x as u32, r.y as u32, r.width as u32, r.height as u32, &data);
        }
        VncEvent::Copy(dst, src) => {
            remote.screen.lock().unwrap_or_else(|e| e.into_inner()).copy_rect(
                src.x as u32,
                src.y as u32,
                dst.x as u32,
                dst.y as u32,
                dst.width as u32,
                dst.height as u32,
            );
        }
        VncEvent::JpegImage(r, data) => {
            // Decoding is CPU work: tell the runtime so other connections keep moving.
            let decoded = tokio::task::block_in_place(|| {
                let img = image::load_from_memory_with_format(&data, image::ImageFormat::Jpeg).ok()?;
                let (iw, ih) = (img.width(), img.height());
                let mut rgba = img.to_rgba8().into_raw();
                for px in rgba.as_chunks_mut::<4>().0 {
                    px.swap(0, 2);
                }
                Some((iw, ih, rgba))
            });
            if let Some((iw, ih, rgba)) = decoded {
                remote
                    .screen
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .blit(r.x as u32, r.y as u32, iw, ih, &rgba);
            }
        }
        VncEvent::Text(t) => {
            if allow_clipboard {
                set_clipboard(&t);
            }
        }
        VncEvent::Error(e) => return Err(anyhow!("VNC: {e}")),
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::{Column, Line, Point};
    use rustvncserver::VncServer;
    use rustvncserver::server::ServerEvent;

    use super::{VncTarget, connect_session};
    use crate::remote::Input;
    use crate::session::Session;
    use crate::ssh::runtime;

    fn screen(s: &Session) -> String {
        let t = s.term.lock();
        let g = t.grid();
        (0..g.screen_lines() as i32)
            .map(|l| {
                (0..g.columns())
                    .map(|c| g[Point::new(Line(l), Column(c))].c)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Against rustvncserver (an independent RFB server): VNC password asked in
    /// the terminal, picture received, mouse and keys sent back.
    #[test]
    fn against_rustvncserver() {
        let (w, h) = (320u16, 200u16);
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let (server, mut events) = VncServer::new(w, h, "prueba".into(), Some("clave1".into()));
        let mut rgba = vec![0u8; w as usize * h as usize * 4];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let o = (y * w as usize + x) * 4;
                rgba[o] = x as u8; // R
                rgba[o + 1] = y as u8; // G
                rgba[o + 2] = 200; // B
                rgba[o + 3] = 255;
            }
        }
        let server = std::sync::Arc::new(server);
        let srv = server.clone();
        runtime().block_on(async { srv.framebuffer().update_cropped(&rgba, 0, 0, w, h).await.unwrap() });
        let srv = server.clone();
        runtime().spawn(async move {
            let _ = srv.listen(port).await;
        });
        std::thread::sleep(Duration::from_millis(200));

        let s = connect_session(VncTarget {
            host: "127.0.0.1".into(),
            port,
            ..Default::default()
        });
        let start = Instant::now();
        while !screen(&s).contains("Contraseña VNC") {
            assert!(start.elapsed() < Duration::from_secs(10), "{}", screen(&s));
            std::thread::sleep(Duration::from_millis(30));
        }
        s.write(b"clave1\r".to_vec());
        let r = s.remote.clone().unwrap();
        // Wait for the full picture.
        loop {
            {
                let sc = r.screen.lock().unwrap();
                if r.is_active() && sc.width == w as u32 {
                    let px = |x: usize, y: usize| {
                        let o = (y * w as usize + x) * 4;
                        [sc.bgra[o], sc.bgra[o + 1], sc.bgra[o + 2], sc.bgra[o + 3]]
                    };
                    // BGRA, opaque.
                    if px(10, 20) == [200, 20, 10, 255] && px(300, 150) == [200, 150, 44, 255] {
                        break;
                    }
                }
            }
            assert!(start.elapsed() < Duration::from_secs(10), "sin imagen:\n{}", screen(&s));
            std::thread::sleep(Duration::from_millis(30));
        }

        r.input
            .send(Input::Mouse {
                x: 40,
                y: 30,
                buttons: 1,
            })
            .unwrap();
        r.input.send(Input::Text("ñ".into())).unwrap();
        let (mut mouse, mut key) = (false, false);
        let start = Instant::now();
        while !(mouse && key) {
            match events.try_recv() {
                Ok(ServerEvent::PointerMove {
                    x: 40,
                    y: 30,
                    button_mask: 1,
                    ..
                }) => mouse = true,
                Ok(ServerEvent::KeyPress {
                    key: 0xf1, down: true, ..
                }) => key = true,
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
            assert!(start.elapsed() < Duration::from_secs(5), "ratón={mouse} tecla={key}");
        }
    }
}
