//! RDP sessions with IronRDP: TLS + NLA (CredSSP/NTLM), desktop sized to the
//! pane (Retina aware), keyboard (scancodes + Unicode) and mouse.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use ironrdp_connector::{ClientConnector, Credentials, DesktopSize, ServerName};
use ironrdp_graphics::image_processing::PixelFormat;
use ironrdp_input::{Database, MouseButton, MousePosition, Operation, Scancode, WheelRotations};
use ironrdp_pdu::gcc::KeyboardType;
use ironrdp_pdu::rdp::capability_sets::MajorPlatformType;
use ironrdp_pdu::rdp::client_info::{PerformanceFlags, TimezoneInfo};
use ironrdp_session::image::DecodedImage;
use ironrdp_session::{ActiveStage, ActiveStageBuilder, ActiveStageOutput};
use ironrdp_tokio::{FramedWrite, NetworkClient, TokioFramed, split_tokio_framed};
use serde::{Deserialize, Serialize};
use sha2::Digest;

use crate::profiles::Launch;
use crate::remote::{Input, Remote, mod_scancode, scancode};
use crate::session::{GridSize, Resizer, Session};
use crate::ssh::{ChanReader, ChanWriter, Tty, runtime};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdpTarget {
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub keychain_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

impl RdpTarget {
    pub fn label(&self) -> String {
        self.name.clone().unwrap_or_else(|| format!("rdp {}", self.host))
    }
}

struct NoResize;
impl Resizer for NoResize {
    fn resize(&self, _: GridSize, _: u16, _: u16) {}
}

/// Kerberos would need network access to a KDC; NTLM does not.
struct NoNetwork;
impl NetworkClient for NoNetwork {
    async fn send(
        &mut self,
        _req: &ironrdp_connector::sspi::generator::NetworkRequest,
    ) -> ironrdp_connector::ConnectorResult<Vec<u8>> {
        Err(ironrdp_connector::general_err!(
            "Kerberos no está soportado; se usa NTLM"
        ))
    }
}

pub fn connect_session(target: RdpTarget) -> Session {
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
    session.launch = Some(Launch::Rdp(target.clone()));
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
                Err(e) => Err(anyhow!("error interno de la conexión RDP: {e}")),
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

fn known_hosts_path() -> Option<std::path::PathBuf> {
    dirs::home_dir().map(|h| h.join(".config/rusty/rdp_known_hosts"))
}

fn fingerprint(key: &[u8]) -> String {
    let d = sha2::Sha256::digest(key);
    d.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":")
}

/// Trust on first use, like SSH: remember the server key's fingerprint.
async fn check_server_key(tty: &Tty, host: &str, port: u16, key: &[u8]) -> Result<()> {
    let clean_host = host.trim().to_ascii_lowercase();
    if clean_host.is_empty() || clean_host.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        bail!("nombre de host RDP no válido: «{host}»");
    }
    let id = format!("{clean_host}:{port}");
    let fp = fingerprint(key);
    let path = known_hosts_path().ok_or_else(|| anyhow!("no se pudo localizar el directorio HOME"))?;
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    match text
        .lines()
        .find_map(|l| l.split_once(' ').filter(|(h, _)| *h == id).map(|(_, f)| f.to_string()))
    {
        Some(known) if known == fp => Ok(()),
        Some(_) => bail!(
            "¡ATENCIÓN! LA CLAVE DEL SERVIDOR RDP HA CAMBIADO.\n\
             Alguien podría estar interceptando la conexión. Si el cambio es legítimo,\n\
             borra la línea de {id} en {}.",
            path.display()
        ),
        None => {
            tty.print(&format!(
                "No se conoce el servidor '{clean_host}'.\nHuella SHA256 de su clave:\n{fp}\n"
            ));
            loop {
                let a = tty.read_line("¿Seguro que quieres conectar? (yes/no): ", true).await?;
                match a.trim().to_ascii_lowercase().as_str() {
                    "yes" | "y" | "si" | "sí" => break,
                    "no" | "n" => bail!("conexión cancelada"),
                    _ => {}
                }
            }
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let mut next = text;
            if !next.is_empty() && !next.ends_with('\n') {
                next.push('\n');
            }
            next.push_str(&format!("{id} {fp}\n"));
            let tmp = path.with_extension(format!("tmp-{}", crate::profiles::new_id("kh")));
            if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
                }
                use std::io::Write;
                if f.write_all(next.as_bytes()).is_ok() && f.sync_all().is_ok() {
                    let _ = std::fs::rename(&tmp, &path);
                } else {
                    let _ = std::fs::remove_file(&tmp);
                }
            }
            Ok(())
        }
    }
}

fn config(user: String, password: String, domain: Option<String>, size: (u16, u16, u32)) -> ironrdp_connector::Config {
    ironrdp_connector::Config {
        desktop_size: DesktopSize {
            width: size.0,
            height: size.1,
        },
        monitor_layout: None,
        desktop_scale_factor: size.2,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: None,
        monitor_extended_layout: None,
        relative_mouse_input: false,
        enable_tls: true,
        enable_credssp: true,
        enable_standard_rdp_security: false,
        credentials: Credentials::UsernamePassword {
            username: user,
            password,
        },
        domain,
        client_build: 0,
        client_name: "Rusty".into(),
        keyboard_type: KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        keyboard_functional_keys_count: 12,
        keyboard_layout: 0,
        connection_type: ironrdp_pdu::gcc::ConnectionType::NotUsed,
        ime_file_name: String::new(),
        bitmap: None,
        dig_product_id: String::new(),
        client_dir: "C:\\Windows\\System32\\mstscax.dll".into(),
        alternate_shell: String::new(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: ironrdp_pdu::rdp::capability_sets::RailSupportLevel::empty(),
        platform: MajorPlatformType::MACINTOSH,
        hardware_id: None,
        request_data: None,
        autologon: false,
        enable_audio_playback: false,
        enable_audio_capture: false,
        performance_flags: PerformanceFlags::default(),
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        compression_type: None,
        enable_server_pointer: true,
        // The pointer is drawn into the image: one cursor, at the right place.
        pointer_software_rendering: true,
        multitransport_flags: None,
        support_dyn_vc_gfx_protocol: false,
    }
}

/// rustls is built with two crypto backends here; pick one, once.
fn init_tls() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

async fn run(target: &RdpTarget, tty: &Tty, remote: &Arc<Remote>, input: &flume::Receiver<Input>) -> Result<()> {
    init_tls();
    let user = if target.user.is_empty() {
        tty.read_line("Usuario: ", true).await?
    } else {
        target.user.clone()
    };
    let saved = crate::keychain::get_async(target.keychain_id.clone()).await;
    let password = match saved.clone() {
        Some(p) => p,
        None => {
            tty.read_line(&format!("Contraseña de {user} en {}: ", target.host), false)
                .await?
        }
    };
    let domain = (!target.domain.is_empty()).then(|| target.domain.clone());

    // Give the pane a moment to report its size.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let size = remote.wanted_size();
    tty.info(&format!(
        "Conectando a {}:{} (RDP, {}×{})…",
        target.host, target.port, size.0, size.1
    ));

    // Every network step of the handshake is bounded, and the whole of it is
    // abandoned if the tab closes meanwhile.
    let step = Duration::from_secs(20);
    let late = || anyhow!("tiempo de espera agotado");
    let handshake = async {
    let stream = tokio::time::timeout(
        Duration::from_secs(15),
        tokio::net::TcpStream::connect((target.host.as_str(), target.port)),
    )
    .await
    .map_err(|_| late())??;
    let client_addr = stream.local_addr()?;
    let mut framed = TokioFramed::new(stream);
    let mut connector = ClientConnector::new(config(user, password.clone(), domain, size), client_addr);

    let should_upgrade = tokio::time::timeout(step, ironrdp_tokio::connect_begin(&mut framed, &mut connector))
        .await
        .map_err(|_| late())?
        .map_err(|e| anyhow!("{e}"))?;
    let (stream, leftover) = framed.into_inner();
    let (tls, cert) = tokio::time::timeout(step, ironrdp_tls::upgrade(stream, &target.host))
        .await
        .map_err(|_| late())?
        .map_err(|e| anyhow!("TLS: {e}"))?;
    let key = ironrdp_tls::extract_tls_server_public_key(&cert)
        .ok_or_else(|| anyhow!("el servidor no presentó una clave pública"))?
        .to_vec();
    check_server_key(tty, &target.host, target.port, &key).await?;
    let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);
    let mut framed = TokioFramed::new_with_leftover(tls, leftover);
    let mut no_network = NoNetwork;
    let outcome = tokio::time::timeout(
        Duration::from_secs(30),
        ironrdp_tokio::connect_finalize(
            upgraded,
            connector,
            &mut framed,
            &mut no_network,
            ServerName::new(target.host.clone()),
            key,
            None,
        ),
    )
    .await
    .map_err(|_| late())?
    .map_err(|e| {
        // Forget the saved password only when the server rejected the
        // credentials, judged by error kind: other CredSSP failures (clock
        // skew, no domain controller, protocol trouble) say nothing about it.
        use ironrdp_connector::sspi::ErrorKind as Sspi;
        use ironrdp_connector::sspi::credssp::NStatusCode as Nt;
        let is_auth_err = match e.kind() {
            ironrdp_connector::ConnectorErrorKind::AccessDenied => true,
            ironrdp_connector::ConnectorErrorKind::Credssp(c) => match c.nstatus {
                // The server's own verdict, when it sends one.
                Some(status) => [
                    Nt::WRONG_PASSWORD,
                    Nt::LOGON_FAILURE,
                    Nt::PASSWORD_EXPIRED,
                    Nt::INVALID_ACCOUNT_NAME,
                ]
                .contains(&status),
                None => matches!(
                    c.error_type,
                    Sspi::LogonDenied | Sspi::UnknownCredentials | Sspi::NoCredentials
                ),
            },
            _ => false,
        };
        if is_auth_err
            && saved.is_some()
            && let Some(id) = &target.keychain_id
        {
            crate::keychain::forget(id);
        }
        anyhow!("RDP: {e}")
    })?;
    let result = outcome.into_connected().map_err(|e| anyhow!("RDP: {e}"))?;
    Ok::<_, anyhow::Error>((framed, result))
    };
    let (framed, result) = tokio::select! {
        r = handshake => r?,
        _ = crate::remote::until_closed(input) => return Ok(()),
    };
    if saved.is_none()
        && let Some(id) = &target.keychain_id
    {
        crate::keychain::set(id, &password);
    }

    let ds = result.desktop_size;
    let activation_factory = result.activation_factory;
    let mut image = DecodedImage::new(PixelFormat::BgrA32, ds.width, ds.height);
    remote
        .screen
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .resize(ds.width as u32, ds.height as u32);
    remote.set_active(true);
    let mut stage: ActiveStage = ActiveStageBuilder {
        static_channels: result.static_channels,
        user_channel_id: result.user_channel_id,
        io_channel_id: result.io_channel_id,
        message_channel_id: result.message_channel_id,
        share_id: result.share_id,
        compression_type: result.compression_type,
        enable_server_pointer: result.enable_server_pointer,
        pointer_software_rendering: result.pointer_software_rendering,
    }
    .build();
    let (mut reader, mut writer) = split_tokio_framed(framed);
    let mut db = Database::new();

    loop {
        let mut closing = false;
        let outputs = tokio::select! {
            frame = reader.read_pdu() => {
                let (action, payload) = frame.map_err(|e| anyhow!("conexión: {e}"))?;
                stage.process(&mut image, action, &payload, None).map_err(|e| anyhow!("RDP: {e}"))?
            }
            i = input.recv_async() => {
                let Ok(i) = i else { break };
                if i == Input::Close {
                    closing = true;
                    stage.graceful_shutdown().map_err(|e| anyhow!("{e}"))?
                } else {
                    let ops = operations(&i, &db);
                    let events = db.apply(ops);
                    if events.is_empty() {
                        Vec::new()
                    } else {
                        stage.process_fastpath_input(&mut image, &events).map_err(|e| anyhow!("RDP: {e}"))?
                    }
                }
            }
        };
        let mut dirty_rects = Vec::new();
        for out in outputs {
            match out {
                ActiveStageOutput::ResponseFrame(frame) => {
                    tokio::time::timeout(Duration::from_secs(10), writer.write_all(&frame))
                        .await
                        .map_err(|_| anyhow!("tiempo de espera agotado enviando trama RDP"))?
                        .map_err(|e| anyhow!("conexión: {e}"))?;
                }
                ActiveStageOutput::GraphicsUpdate(rect) => dirty_rects.push(rect),
                ActiveStageOutput::Terminate(reason) => {
                    tty.info(&format!("Sesión RDP terminada: {reason}"));
                    return Ok(());
                }
                ActiveStageOutput::DeactivateAll => {
                    // Deactivation-Reactivation: the server renegotiates the
                    // session (a resolution change, typically) on this same
                    // connection, and then carries on.
                    use ironrdp_connector::connection_activation::ConnectionActivationState as Activation;
                    let mut sequence = activation_factory.create();
                    let mut buf = ironrdp_pdu::ironrdp_core::WriteBuf::new();
                    let negotiated = tokio::time::timeout(Duration::from_secs(20), async {
                        loop {
                            let written =
                                ironrdp_tokio::single_sequence_step_read(&mut reader, &mut sequence, &mut buf)
                                    .await
                                    .map_err(|e| anyhow!("RDP: {e}"))?;
                            if written.size().is_some() {
                                writer
                                    .write_all(buf.filled())
                                    .await
                                    .map_err(|e| anyhow!("conexión: {e}"))?;
                            }
                            if let Activation::Finalized {
                                desktop_size,
                                share_id,
                                static_channel_chunk_size,
                                enable_server_pointer,
                                pointer_software_rendering,
                                ..
                            } = sequence.connection_activation_state()
                            {
                                break Ok::<_, anyhow::Error>((
                                    desktop_size,
                                    share_id,
                                    static_channel_chunk_size,
                                    enable_server_pointer,
                                    pointer_software_rendering,
                                ));
                            }
                        }
                    })
                    .await
                    .map_err(|_| anyhow!("tiempo de espera agotado reactivando la sesión RDP"))??;
                    let (size, share_id, chunk_size, server_pointer, software_pointer) = negotiated;
                    if !stage.reactivate(
                        sequence.io_channel_id(),
                        sequence.user_channel_id(),
                        share_id,
                        server_pointer,
                        software_pointer,
                        chunk_size,
                    ) {
                        bail!("RDP: el servidor negoció un tamaño de canal no válido al reactivar");
                    }
                    image = DecodedImage::new(PixelFormat::BgrA32, size.width, size.height);
                    remote
                        .screen
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .resize(size.width as u32, size.height as u32);
                    dirty_rects.clear();
                    remote.changed();
                }
                _ => {}
            }
        }
        if closing {
            return Ok(());
        }
        if !dirty_rects.is_empty() {
            let mut s = remote.screen.lock().unwrap_or_else(|e| e.into_inner());
            let (w, h) = (image.width() as u32, image.height() as u32);
            let resized = s.width != w || s.height != h;
            if resized {
                s.resize(w, h);
            }
            let src = image.data();
            if src.len() == s.bgra.len() {
                let stride = (w as usize) * 4;
                if resized {
                    s.bgra.copy_from_slice(src);
                    for a in s.bgra.iter_mut().skip(3).step_by(4) {
                        *a = 255;
                    }
                } else {
                    for rect in dirty_rects {
                        let x0 = (rect.left as usize).min(w as usize);
                        let x1 = ((rect.right as usize) + 1).min(w as usize);
                        let y0 = (rect.top as usize).min(h as usize);
                        let y1 = ((rect.bottom as usize) + 1).min(h as usize);
                        if x0 >= x1 || y0 >= y1 {
                            continue;
                        }
                        for y in y0..y1 {
                            let start = y * stride + x0 * 4;
                            let end = y * stride + x1 * 4;
                            s.bgra[start..end].copy_from_slice(&src[start..end]);
                            for a in s.bgra[start..end].iter_mut().skip(3).step_by(4) {
                                *a = 255;
                            }
                        }
                    }
                }
            }
            drop(s);
            remote.changed();
        }
    }
    Ok(())
}

/// Translate one input event into IronRDP operations.
fn operations(i: &Input, db: &Database) -> Vec<Operation> {
    let _ = db;
    let sc = |code: u16| Scancode::from_u16(code);
    match i {
        Input::Mouse { x, y, buttons } => {
            let mut ops = vec![Operation::MouseMove(MousePosition { x: *x, y: *y })];
            for (bit, b) in [
                (1u8, MouseButton::Left),
                (2, MouseButton::Middle),
                (4, MouseButton::Right),
            ] {
                ops.push(if buttons & bit != 0 {
                    Operation::MouseButtonPressed(b)
                } else {
                    Operation::MouseButtonReleased(b)
                });
            }
            ops
        }
        Input::Wheel { x, y, dy, dx } => {
            let mut ops = vec![Operation::MouseMove(MousePosition { x: *x, y: *y })];
            if *dy != 0 {
                let units = (*dy).saturating_mul(120).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                ops.push(Operation::WheelRotations(WheelRotations {
                    is_vertical: true,
                    rotation_units: units,
                }));
            }
            if *dx != 0 {
                let units = (*dx).saturating_mul(120).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                ops.push(Operation::WheelRotations(WheelRotations {
                    is_vertical: false,
                    rotation_units: units,
                }));
            }
            ops
        }
        Input::Key { key, down } => match scancode(key) {
            Some(code) if *down => vec![Operation::KeyPressed(sc(code))],
            Some(code) => vec![Operation::KeyReleased(sc(code))],
            None => Vec::new(),
        },
        Input::Modifier { which, down } => {
            let code = sc(mod_scancode(*which));
            vec![if *down {
                Operation::KeyPressed(code)
            } else {
                Operation::KeyReleased(code)
            }]
        }
        Input::Text(t) => t
            .chars()
            .flat_map(|c| {
                if c == '\n' || c == '\r' {
                    [Operation::KeyPressed(sc(0x1c)), Operation::KeyReleased(sc(0x1c))]
                } else {
                    [Operation::UnicodeKeyPressed(c), Operation::UnicodeKeyReleased(c)]
                }
            })
            .collect(),
        Input::Close => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_to_operations() {
        let db = Database::new();
        let ops = operations(&Input::Text("ñA\n".into()), &db);
        assert_eq!(ops.len(), 6);
        assert!(matches!(ops[0], Operation::UnicodeKeyPressed('ñ')));
        assert!(matches!(ops[4], Operation::KeyPressed(_)));
        let ops = operations(
            &Input::Key {
                key: "left".into(),
                down: true,
            },
            &db,
        );
        assert!(matches!(ops.as_slice(), [Operation::KeyPressed(sc)] if *sc == Scancode::from_u16(0xe04b)));
        assert_eq!(fingerprint(b"x").len(), 32 * 3 - 1);
    }
}

/// Against a real RDP server process (IronRDP's server, NLA):
/// RUSTY_RDP_SERVER="<binary> <cert.pem> <key.pem>".
#[cfg(test)]
mod real {
    use std::io::BufRead;
    use std::time::{Duration, Instant};

    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::{Column, Line, Point};

    use super::{RdpTarget, connect_session};
    use crate::remote::{Input, Mod};
    use crate::session::Session;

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

    fn wait(s: &Session, needle: &str) {
        let start = Instant::now();
        while !screen(s).contains(needle) {
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "esperando {needle:?}:\n{}",
                screen(s)
            );
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    #[test]
    #[ignore]
    fn against_ironrdp_server() {
        let spec = std::env::var("RUSTY_RDP_SERVER").unwrap();
        let mut parts = spec.split_whitespace();
        let (bin, cert, key) = (parts.next().unwrap(), parts.next().unwrap(), parts.next().unwrap());
        let home = std::env::temp_dir().join(format!("rusty-rdp-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        unsafe { std::env::set_var("HOME", &home) };
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut child = std::process::Command::new(bin)
            .args([&port.to_string(), cert, key, "ana", "s3cr3t"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let (tx, rx) = flume::unbounded::<String>();
        let out = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for l in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                let _ = tx.send(l);
            }
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), "READY");

        let target = RdpTarget {
            host: "127.0.0.1".into(),
            port,
            user: "ana".into(),
            ..Default::default()
        };
        let s = connect_session(target.clone());
        wait(&s, "Contraseña de ana");
        s.write(b"s3cr3t\r".to_vec());
        wait(&s, "(yes/no)");
        s.write(b"yes\r".to_vec());
        let r = s.remote.clone().unwrap();
        let start = Instant::now();
        loop {
            {
                let sc = r.screen.lock().unwrap();
                if r.is_active() && sc.width == 640 && sc.height == 400 {
                    let px = |x: usize, y: usize| {
                        let o = (y * 640 + x) * 4;
                        [sc.bgra[o], sc.bgra[o + 1], sc.bgra[o + 2], sc.bgra[o + 3]]
                    };
                    if px(10, 10) == [0, 0, 255, 255]
                        && px(600, 10) == [0, 255, 0, 255]
                        && px(10, 390) == [255, 0, 0, 255]
                        && px(600, 390) == [255, 255, 255, 255]
                    {
                        break;
                    }
                }
            }
            assert!(start.elapsed() < Duration::from_secs(15), "sin imagen:\n{}", screen(&s));
            std::thread::sleep(Duration::from_millis(30));
        }

        r.input
            .send(Input::Mouse {
                x: 123,
                y: 45,
                buttons: 1,
            })
            .unwrap();
        r.input
            .send(Input::Modifier {
                which: Mod::Control,
                down: true,
            })
            .unwrap();
        r.input
            .send(Input::Key {
                key: "c".into(),
                down: true,
            })
            .unwrap();
        r.input.send(Input::Text("ñ".into())).unwrap();
        let (mut moved, mut clicked, mut ctrl, mut c, mut enye) = (false, false, false, false, false);
        let start = Instant::now();
        while !(moved && clicked && ctrl && c && enye) {
            if let Ok(l) = rx.recv_timeout(Duration::from_millis(200)) {
                moved |= l.contains("Move") && l.contains("x: 123") && l.contains("y: 45");
                clicked |= l.contains("LeftPressed");
                ctrl |= l.starts_with("KEY Pressed") && l.contains("code: 29");
                c |= l.starts_with("KEY Pressed") && l.contains("code: 46");
                enye |= l.contains("UnicodePressed") && l.contains("241");
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "movido={moved} clic={clicked} ctrl={ctrl} c={c} ñ={enye}"
            );
        }

        // Second time: same server key, no question; a wrong password is refused.
        drop(s);
        let s = connect_session(target);
        wait(&s, "Contraseña de ana");
        s.write(b"mala\r".to_vec());
        wait(&s, "Pulsa R");
        assert!(!screen(&s).contains("(yes/no)"), "{}", screen(&s));
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&home);
    }
}
