//! Serial port sessions (raw 8N1 via termios).

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};

use crate::profiles::Launch;
use crate::session::{GridSize, Resizer, Session};
use crate::ssh::{ChanReader, ChanWriter};

struct NoResize;
impl Resizer for NoResize {
    fn resize(&self, _: GridSize, _: u16, _: u16) {}
}

fn open_port(device: &str, baud: u32) -> std::io::Result<File> {
    let path = std::ffi::CString::new(device).map_err(|_| std::io::Error::other("ruta no válida"))?;
    // SAFETY: plain libc calls on a file descriptor we own.
    unsafe {
        let fd = libc::open(path.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_NONBLOCK);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let file = File::from_raw_fd(fd);
        // Clear O_NONBLOCK after opening so blocking write_all doesn't fail with EAGAIN on paste.
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags >= 0 {
            let _ = libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK);
        }
        // Best-effort exclusive access (ignored on pseudo-terminals).
        let _ = libc::ioctl(fd, libc::TIOCEXCL as libc::c_ulong);

        let mut tio: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(fd, &mut tio) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        libc::cfmakeraw(&mut tio);
        tio.c_cflag &= !(libc::CSIZE | libc::PARENB | libc::CSTOPB | libc::CRTSCTS);
        tio.c_cflag |= libc::CS8 | libc::CLOCAL | libc::CREAD;
        tio.c_cc[libc::VMIN] = 1;
        tio.c_cc[libc::VTIME] = 0;

        // termios only takes the classic rates: tcsetattr rejects anything
        // else, so a custom rate is applied afterwards with IOSSIOSPEED and
        // the port is configured at a placeholder speed first.
        const STANDARD: [u32; 18] = [
            50, 75, 110, 134, 150, 200, 300, 600, 1200, 1800, 2400, 4800, 9600, 19200, 38400, 57600, 115200, 230400,
        ];
        let custom = !STANDARD.contains(&baud);
        let termios_baud = if custom { 9600 } else { baud };
        let speed_ok = libc::cfsetspeed(&mut tio, termios_baud as libc::speed_t) == 0 && !custom;
        if libc::tcsetattr(fd, libc::TCSANOW, &tio) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        if !speed_ok {
            // macOS IOSSIOSPEED ioctl for non-standard / high baud rates (>230400).
            #[cfg(target_os = "macos")]
            {
                const IOSSIOSPEED: libc::c_ulong = 0x8004_5402;
                let speed = baud as libc::speed_t;
                if libc::ioctl(fd, IOSSIOSPEED, &speed) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            #[cfg(not(target_os = "macos"))]
            return Err(std::io::Error::last_os_error());
        }
        Ok(file)
    }
}

pub fn connect_session(device: String, baud: u32) -> Session {
    let (screen_tx, screen_rx) = flume::bounded::<Vec<u8>>(256);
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
    session.launch = Some(Launch::Serial {
        device: device.clone(),
        baud,
    });

    let link = session.link.clone();
    std::thread::spawn(move || {
        use crate::session::{LINK_CONNECTING, LINK_DOWN, set_link};
        let say = |s: String| {
            let _ = screen_tx.send(s.replace('\n', "\r\n").into_bytes());
        };
        loop {
            set_link(&link, LINK_CONNECTING);
            let Some(e) = run_once(&device, baud, &screen_tx, &keys_rx, &link, &say) else {
                break;
            };
            if keys_rx.is_disconnected() {
                break;
            }
            // Stay on screen: closing at once would hide the reason. A drop
            // mid-session starts on a fresh line; a failed open is line one.
            let was_up = link.load(std::sync::atomic::Ordering::Relaxed) == crate::session::LINK_UP;
            set_link(&link, LINK_DOWN);
            say(format!(
                "{}\x1b[31m{e}\x1b[0m\n\x1b[2m{}\x1b[0m\n",
                if was_up { "\n" } else { "" },
                crate::session::RECONNECT_HINT
            ));
            if !crate::session::wait_reconnect_choice(&keys_rx) {
                break;
            }
            say("\n".into());
        }
    });
    session
}

/// One session on the port. `None` = the tab was closed; `Some(reason)` = the
/// port could not be opened or went away.
fn run_once(
    device: &str,
    baud: u32,
    screen_tx: &flume::Sender<Vec<u8>>,
    keys_rx: &flume::Receiver<Vec<u8>>,
    link: &crate::session::Link,
    say: &dyn Fn(String),
) -> Option<String> {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let port = match open_port(device, baud) {
        Ok(p) => p,
        Err(e) => return Some(format!("No se pudo abrir {device}: {e}")),
    };
    crate::session::set_link(link, crate::session::LINK_UP);
    say(format!("\x1b[2mConectado a {device} a {baud} baudios.\x1b[0m\n"));
    let Ok(mut writer) = port.try_clone() else {
        return Some("No se pudo duplicar el descriptor serie.".into());
    };
    // Set when the tab is closed (the key channel disconnects).
    let closed = Arc::new(AtomicBool::new(false));
    // Set when this session ends, so the key thread stops taking keys that
    // belong to the reconnect prompt.
    let done = Arc::new(AtomicBool::new(false));
    let writer_thread = {
        let (closed, done, keys_rx) = (closed.clone(), done.clone(), keys_rx.clone());
        std::thread::spawn(move || {
            loop {
                if done.load(Ordering::Relaxed) {
                    return;
                }
                match keys_rx.recv_timeout(std::time::Duration::from_millis(200)) {
                    Ok(bytes) => {
                        if writer.write_all(&bytes).is_err() {
                            return;
                        }
                    }
                    Err(flume::RecvTimeoutError::Timeout) => {}
                    Err(flume::RecvTimeoutError::Disconnected) => break,
                }
            }
            closed.store(true, Ordering::Relaxed);
        })
    };
    // Poll so a closed tab ends the loop.
    let mut reader = port;
    let fd = reader.as_raw_fd();
    let mut buf = vec![0u8; 8192];
    let mut failure = None;
    loop {
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        let r = unsafe { libc::poll(&mut pfd, 1, 200) };
        if closed.load(Ordering::Relaxed) {
            break;
        }
        if r == 0 {
            continue;
        }
        if r < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            failure = Some("Error leyendo el puerto serie.".to_string());
            break;
        }
        if pfd.revents & libc::POLLIN != 0 {
            match reader.read(&mut buf) {
                Ok(0) => {
                    failure = Some("El dispositivo se ha desconectado.".to_string());
                    break;
                }
                Ok(n) => {
                    if screen_tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) => {}
                Err(e) => {
                    failure = Some(format!("El dispositivo se ha desconectado: {e}"));
                    break;
                }
            }
        }
        if pfd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
            failure = Some("El dispositivo se ha desconectado.".to_string());
            break;
        }
    }
    done.store(true, Ordering::Relaxed);
    let _ = writer_thread.join();
    failure
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::os::fd::FromRawFd;
    use std::time::{Duration, Instant};

    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::{Column, Line, Point};

    /// A pseudo-terminal pair stands in for a USB serial adapter.
    #[test]
    fn talks_to_a_pty() {
        let (mut master, mut slave) = (0, 0);
        // SAFETY: openpty fills two fds; ttyname returns a static buffer.
        let slave_path = unsafe {
            assert_eq!(
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut()
                ),
                0
            );
            std::ffi::CStr::from_ptr(libc::ttyname(slave))
                .to_string_lossy()
                .to_string()
        };
        let mut master = unsafe { std::fs::File::from_raw_fd(master) };
        let s = super::connect_session(slave_path.clone(), 9600);
        let screen = || {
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
        };
        let start = Instant::now();
        while !screen().contains("Conectado") {
            assert!(start.elapsed() < Duration::from_secs(5), "{}", screen());
            std::thread::sleep(Duration::from_millis(20));
        }
        master.write_all(b"U-Boot 2026\r\n").unwrap();
        while !screen().contains("U-Boot 2026") {
            assert!(start.elapsed() < Duration::from_secs(5), "{}", screen());
            std::thread::sleep(Duration::from_millis(20));
        }
        s.write(b"reset\r".to_vec());
        let mut got = Vec::new();
        let mut b = [0u8; 64];
        while !got.ends_with(b"reset\r") {
            let n = master.read(&mut b).unwrap();
            got.extend_from_slice(&b[..n]);
        }
        unsafe { libc::close(slave) };
    }

    #[test]
    fn missing_device_shows_error() {
        let s = super::connect_session("/dev/cu.no-existe".into(), 9600);
        let start = Instant::now();
        loop {
            let text: String = {
                let t = s.term.lock();
                let g = t.grid();
                (0..g.columns()).map(|c| g[Point::new(Line(0), Column(c))].c).collect()
            };
            if text.contains("No se pudo abrir") {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "{text}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
