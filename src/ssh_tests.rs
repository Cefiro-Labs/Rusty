//! End-to-end test: a real SSH server (russh) on localhost with a shell that
//! echoes input and an SFTP subsystem. Exercises Rusty's connect flow through
//! the terminal: host-key prompt, known_hosts, password prompt, PTY, SFTP.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use russh::server::{Auth, ChannelOpenHandle, Msg, Session as SrvSession};
use russh::{Channel, ChannelId};
use russh_sftp::protocol::{File, FileAttributes, Handle, Name, SftpHandle, SftpString, Status, StatusCode, Version};
use tokio::sync::Mutex;

use crate::session::Session;
use crate::ssh::{SshTarget, connect_session, runtime};

// ---- test server ---------------------------------------------------------------

#[derive(Clone, Default)]
struct Srv {
    channels: Arc<Mutex<HashMap<ChannelId, Channel<Msg>>>>,
    pty: Arc<std::sync::Mutex<Option<(u32, u32)>>>,
    shells: Arc<std::sync::Mutex<std::collections::HashSet<ChannelId>>>,
}

impl russh::server::Handler for Srv {
    type Error = anyhow::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if user == "tester" && password == "secret" {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _s: &mut SrvSession,
    ) -> Result<(), Self::Error> {
        self.channels.lock().await.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        cols: u32,
        rows: u32,
        _pw: u32,
        _ph: u32,
        _modes: &[(russh::Pty, u32)],
        s: &mut SrvSession,
    ) -> Result<(), Self::Error> {
        *self.pty.lock().unwrap() = Some((cols, rows));
        s.channel_success(channel)?;
        Ok(())
    }

    async fn shell_request(&mut self, channel: ChannelId, s: &mut SrvSession) -> Result<(), Self::Error> {
        self.shells.lock().unwrap().insert(channel);
        s.data(channel, b"bienvenido\r\n$ ".to_vec())?;
        Ok(())
    }

    async fn data(&mut self, channel: ChannelId, data: &[u8], s: &mut SrvSession) -> Result<(), Self::Error> {
        // Echo only on shell channels (the SFTP channel has its own stream).
        if self.shells.lock().unwrap().contains(&channel) {
            s.data(channel, data.to_vec())?;
            // Test hooks: drop the connection, or exit the shell cleanly.
            if data.ends_with(b"corta\r") {
                s.disconnect(russh::Disconnect::ByApplication, "bye", "en")?;
            } else if data.ends_with(b"exit\r") {
                s.exit_status_request(channel, 0)?;
                s.eof(channel)?;
                s.close(channel)?;
            }
        }
        Ok(())
    }

    async fn subsystem_request(&mut self, id: ChannelId, name: &str, s: &mut SrvSession) -> Result<(), Self::Error> {
        if name == "sftp" {
            let ch = self.channels.lock().await.remove(&id).unwrap();
            s.channel_success(id)?;
            russh_sftp::server::run(ch.into_stream(), Sftp::default()).await;
        } else {
            s.channel_failure(id)?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Sftp {
    listed: bool,
}

impl russh_sftp::server::Handler for Sftp {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn init(&mut self, _v: u32, _e: HashMap<String, String>) -> Result<Version, Self::Error> {
        Ok(Version::new())
    }

    async fn realpath(&mut self, id: u32, _p: SftpString) -> Result<Name, Self::Error> {
        Ok(Name {
            id,
            files: vec![File::dummy("/home/tester")],
        })
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, Self::Error> {
        self.listed = false;
        Ok(Handle {
            id,
            handle: path.into(),
        })
    }

    async fn readdir(&mut self, id: u32, _h: SftpHandle) -> Result<Name, Self::Error> {
        if self.listed {
            return Err(StatusCode::Eof);
        }
        self.listed = true;
        Ok(Name {
            id,
            files: vec![
                File::new("notas.txt", FileAttributes::dummy()),
                File::new("logs", FileAttributes::dummy()),
            ],
        })
    }

    async fn close(&mut self, id: u32, _h: SftpHandle) -> Result<Status, Self::Error> {
        Ok(Status {
            id,
            status_code: StatusCode::Ok,
            error_message: "Ok".into(),
            language_tag: "en".into(),
        })
    }
}

// ---- helpers ---------------------------------------------------------------------

fn screen(s: &Session) -> String {
    let term = s.term.lock();
    let grid = term.grid();
    let mut out = String::new();
    for line in 0..grid.screen_lines() as i32 {
        for col in 0..grid.columns() {
            out.push(grid[Point::new(Line(line), Column(col))].c);
        }
        out.push('\n');
    }
    out
}

fn wait_count(s: &Session, needle: &str, n: usize) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if screen(s).matches(needle).count() >= n {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timeout esperando {n}× {needle:?}; pantalla:\n{}", screen(s));
}

fn wait_exited(s: &Session) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if let Ok(crate::session::SessionEvent::Exited) = s.events.recv_timeout(Duration::from_millis(50)) {
            return;
        }
    }
    panic!("la sesión no terminó; pantalla:\n{}", screen(s));
}

fn wait_for(s: &Session, needle: &str) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if screen(s).contains(needle) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timeout esperando {needle:?}; pantalla:\n{}", screen(s));
}

#[test]
fn ssh_end_to_end() {
    // Isolate from the real ~/.ssh: temp HOME (known_hosts, default keys) and no agent.
    let home = std::env::temp_dir().join(format!("rusty-test-{}", std::process::id()));
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    unsafe {
        std::env::set_var("HOME", &home);
        std::env::remove_var("SSH_AUTH_SOCK");
    }

    // Host key generated by ssh-keygen.
    let key_path = home.join("hostkey");
    let ok = std::process::Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&key_path)
        .status()
        .unwrap();
    assert!(ok.success());
    let host_key = russh::keys::load_secret_key(&key_path, None).unwrap();

    let srv = Srv::default();
    let pty = srv.pty.clone();
    let listener = runtime()
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let config = Arc::new(russh::server::Config {
        keys: vec![host_key],
        ..Default::default()
    });
    runtime().spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let (cfg, h) = (config.clone(), srv.clone());
            tokio::spawn(async move {
                if let Ok(running) = russh::server::run_stream(cfg, sock, h).await {
                    let _ = running.await;
                }
            });
        }
    });

    let target = SshTarget {
        alias: None,
        host: "127.0.0.1".into(),
        port,
        user: "tester".into(),
        identity_files: vec![],
        proxy_jump: None,
        auth: crate::ssh::AuthMethod::Auto,
        keychain_id: None,
        ..Default::default()
    };

    // 1st connection: unknown host -> prompt, then password prompt.
    let s = connect_session(target.clone());
    wait_for(&s, "(yes/no)");
    s.write(b"yes\r".to_vec());
    wait_for(&s, "password:");
    s.write(b"wrong\r".to_vec());
    wait_for(&s, "Permission denied");
    s.write(b"secret\r".to_vec());
    wait_for(&s, "bienvenido");
    s.write("hola ñandú\r".as_bytes().to_vec());
    wait_for(&s, "hola ñandú");
    assert_eq!(
        *pty.lock().unwrap(),
        Some((80, 24)),
        "PTY solicitado con el tamaño inicial"
    );

    let kh = std::fs::read_to_string(home.join(".ssh/known_hosts")).unwrap();
    assert!(
        kh.contains(&format!("[127.0.0.1]:{port}")),
        "host guardado en known_hosts: {kh}"
    );

    // SFTP over the same authenticated connection.
    let handle = loop {
        if let Some(h) = s.ssh_handle.lock().unwrap().clone() {
            break h;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let names = runtime().block_on(async move {
        let ch = handle.channel_open_session().await.unwrap();
        ch.request_subsystem(true, "sftp").await.unwrap();
        let sftp = russh_sftp::client::SftpSession::new(ch.into_stream()).await.unwrap();
        let home = sftp.canonicalize(".".to_string()).await.unwrap().to_string();
        let mut names: Vec<String> = sftp
            .read_dir(home.clone())
            .await
            .unwrap()
            .map(|e| e.file_name().to_string())
            .collect();
        names.sort();
        (home, names)
    });
    assert_eq!(names.0, "/home/tester");
    assert_eq!(names.1, vec!["logs", "notas.txt"]);

    // 2nd connection: host is known now -> straight to the password prompt.
    let s2 = connect_session(target.clone());
    wait_for(&s2, "password:");
    assert!(!screen(&s2).contains("(yes/no)"));
    s2.write(b"secret\r".to_vec());
    wait_for(&s2, "bienvenido");
    let first = s2.ssh_handle.lock().unwrap().clone().expect("conectado");

    // Connection lost -> offer to reconnect; "r" reconnects on the same tab.
    s2.write(b"corta\r".to_vec());
    wait_for(&s2, "Press R");
    assert!(screen(&s2).contains("lost"), "{}", screen(&s2));
    assert!(s2.ssh_handle.lock().unwrap().is_none(), "sin conexión mientras espera");
    s2.write(b"r".to_vec());
    wait_count(&s2, "password:", 2);
    s2.write(b"secret\r".to_vec());
    wait_count(&s2, "bienvenido", 2);
    let second = s2.ssh_handle.lock().unwrap().clone().expect("reconectado");
    assert!(!Arc::ptr_eq(&first, &second), "conexión nueva tras reconectar");

    // A clean `exit` closes the tab instead of offering to reconnect.
    s2.write(b"exit\r".to_vec());
    wait_exited(&s2);
    assert_eq!(screen(&s2).matches("Press R").count(), 1, "exit no ofrece reconectar");

    // Through a SOCKS5 gateway: the name is resolved by the proxy, and the
    // host key goes to the gateway's own known_hosts, so the same address
    // on the gateway's network is asked about again instead of matching.
    let (sport, seen) = crate::gateway::testing::socks5_server("servidor-interno");
    let gw = crate::gateway::testing::socks5_gateway(sport);
    let s3 = connect_session(SshTarget {
        host: "servidor-interno".into(),
        gateway: Some(gw.clone()),
        ..target.clone()
    });
    wait_for(&s3, "(yes/no)");
    assert!(screen(&s3).contains("gateway “Prueba”"), "{}", screen(&s3));
    s3.write(b"yes\r".to_vec());
    wait_for(&s3, "password:");
    s3.write(b"secret\r".to_vec());
    wait_for(&s3, "bienvenido");
    assert_eq!(seen.lock().unwrap().as_slice(), [format!("servidor-interno:{port}")]);
    let gw_kh = std::fs::read_to_string(gw.known_hosts_path()).unwrap();
    assert!(gw_kh.contains(&format!("[servidor-interno]:{port}")), "{gw_kh}");
    let kh = std::fs::read_to_string(home.join(".ssh/known_hosts")).unwrap();
    assert!(!kh.contains("servidor-interno"), "{kh}");
    drop(s3);

    drop(s);
    drop(s2);
    let _ = std::fs::remove_dir_all(&home);
}

/// Keep the real ~/.ssh/known_hosts untouched.
fn isolated_home(tag: &str) {
    let home = std::env::temp_dir().join(format!("rusty-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    unsafe {
        std::env::set_var("HOME", &home);
        std::env::remove_var("SSH_AUTH_SOCK");
    }
}

/// Against a real OpenSSH: RUSTY_SSHD_PORT, RUSTY_SSHD_KEY must be set.
#[test]
#[ignore]
fn real_openssh_sftp() {
    isolated_home("sftp");
    let port: u16 = std::env::var("RUSTY_SSHD_PORT").unwrap().parse().unwrap();
    let key = std::env::var("RUSTY_SSHD_KEY").unwrap();
    let target = SshTarget {
        alias: None,
        host: "127.0.0.1".into(),
        port,
        user: std::env::var("USER").unwrap(),
        identity_files: vec![key.into()],
        proxy_jump: None,
        auth: crate::ssh::AuthMethod::Auto,
        keychain_id: None,
        ..Default::default()
    };
    let s = connect_session(target);
    let start = Instant::now();
    let handle = loop {
        if screen(&s).contains("(yes/no)") {
            s.write(b"yes\r".to_vec());
        }
        if let Some(h) = s.ssh_handle.lock().unwrap().clone() {
            break h;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "{}", screen(&s));
        std::thread::sleep(Duration::from_millis(50));
    };
    std::thread::sleep(Duration::from_millis(500));
    let r = runtime().block_on(async move {
        let ch = handle.channel_open_session().await.map_err(|e| format!("open: {e}"))?;
        ch.request_subsystem(true, "sftp")
            .await
            .map_err(|e| format!("subsys: {e}"))?;
        let sftp = russh_sftp::client::SftpSession::new(ch.into_stream())
            .await
            .map_err(|e| format!("init: {e}"))?;
        let home = sftp
            .canonicalize(".".to_string())
            .await
            .map_err(|e| format!("canon: {e}"))?
            .to_string();
        let n = sftp
            .read_dir(home.clone())
            .await
            .map_err(|e| format!("readdir: {e}"))?
            .count();
        Ok::<_, String>((home, n))
    });
    eprintln!("{r:?}\n{}", screen(&s));
    r.unwrap();
}

/// Transfers against a real OpenSSH (same env vars as above).
#[test]
#[ignore]
fn real_openssh_transfers() {
    isolated_home("xfer");
    use crate::sftp_panel::{download_file, upload_file};
    let port: u16 = std::env::var("RUSTY_SSHD_PORT").unwrap().parse().unwrap();
    let key = std::env::var("RUSTY_SSHD_KEY").unwrap();
    let target = SshTarget {
        alias: None,
        host: "127.0.0.1".into(),
        port,
        user: std::env::var("USER").unwrap(),
        identity_files: vec![key.into()],
        proxy_jump: None,
        auth: crate::ssh::AuthMethod::Auto,
        keychain_id: None,
        ..Default::default()
    };
    let s = connect_session(target);
    let start = Instant::now();
    let mut answered = false;
    let handle = loop {
        if !answered && screen(&s).contains("(yes/no)") {
            s.write(b"yes\r".to_vec());
            answered = true;
        }
        if let Some(h) = s.ssh_handle.lock().unwrap().clone() {
            break h;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "{}", screen(&s));
        std::thread::sleep(Duration::from_millis(50));
    };
    let dir = std::env::temp_dir().join(format!("rusty-xfer-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
    std::fs::write(dir.join("src.bin"), &data).unwrap();
    let d = dir.clone();
    let r = runtime().block_on(async move {
        let ch = handle.channel_open_session().await.map_err(|e| e.to_string())?;
        ch.request_subsystem(true, "sftp").await.map_err(|e| e.to_string())?;
        let sftp = russh_sftp::client::SftpSession::new(ch.into_stream())
            .await
            .map_err(|e| e.to_string())?;
        let remote = d.join("up.bin").to_string_lossy().to_string();
        let mut up = 0;
        upload_file(
            &sftp,
            &d.join("src.bin"),
            remote.clone(),
            &Default::default(),
            &Default::default(),
            |n| up += n,
        )
        .await
        .map_err(|e| format!("upload: {e}"))?;
        let mut down = 0;
        download_file(
            &sftp,
            remote,
            &d.join("down.bin"),
            &Default::default(),
            &Default::default(),
            |n| down += n,
        )
        .await
        .map_err(|e| format!("download: {e}"))?;
        Ok::<_, String>((up, down))
    });
    eprintln!("{r:?}");
    let (up, down) = r.unwrap();
    assert_eq!((up, down), (data.len() as u64, data.len() as u64));
    assert_eq!(std::fs::read(dir.join("up.bin")).unwrap(), data);
    assert_eq!(std::fs::read(dir.join("down.bin")).unwrap(), data);

    // Folders: upload a tree, rename, chmod, download it back, delete it.
    use crate::sftp_panel::{download_dir, remove_dir_all, upload_dir};
    let tree = dir.join("arbol");
    std::fs::create_dir_all(tree.join("sub/más")).unwrap();
    std::fs::write(tree.join("a.txt"), b"hola").unwrap();
    std::fs::write(tree.join("sub/más/b.txt"), b"adios").unwrap();
    let remote_root = dir.join("remoto");
    std::fs::create_dir_all(&remote_root).unwrap();
    let (rr, d, t) = (remote_root.to_string_lossy().to_string(), dir.clone(), tree.clone());
    let handle = s.ssh_handle.lock().unwrap().clone().unwrap();
    runtime()
        .block_on(async move {
            let ch = handle.channel_open_session().await.map_err(|e| e.to_string())?;
            ch.request_subsystem(true, "sftp").await.map_err(|e| e.to_string())?;
            let sftp = russh_sftp::client::SftpSession::new(ch.into_stream())
                .await
                .map_err(|e| e.to_string())?;
            let mut total = 0;
            upload_dir(
                &sftp,
                &t,
                &rr,
                &Default::default(),
                &Default::default(),
                |n| total = n,
                |_| {},
            )
            .await?;
            assert_eq!(total, 9);
            // Again, several at once and skipping what is there: nothing is copied,
            // but the progress still adds up.
            let skip = crate::sftp_panel::XferOpts {
                on_exists: crate::sftp_panel::OnExists::Skip,
                parallel: 4,
                ..Default::default()
            };
            let mut done = 0;
            let skipped = upload_dir(&sftp, &t, &rr, &Default::default(), &skip, |_| {}, |n| done += n).await?;
            assert_eq!((skipped, done), (2, 9));
            sftp.rename(format!("{rr}/arbol"), format!("{rr}/árbol"))
                .await
                .map_err(|e| e.to_string())?;
            let attrs = russh_sftp::protocol::FileAttributes {
                permissions: Some(0o600),
                ..russh_sftp::protocol::FileAttributes::empty()
            };
            sftp.set_metadata(format!("{rr}/árbol/a.txt"), attrs)
                .await
                .map_err(|e| e.to_string())?;
            let m = sftp
                .metadata(format!("{rr}/árbol/a.txt"))
                .await
                .map_err(|e| e.to_string())?;
            assert_eq!(m.permissions.map(|p| p & 0o777), Some(0o600), "chmod aplicado");
            download_dir(
                &sftp,
                &format!("{rr}/árbol"),
                &d.join("bajado"),
                &Default::default(),
                &Default::default(),
                |_| {},
                |_| {},
            )
            .await?;
            remove_dir_all(&sftp, &format!("{rr}/árbol")).await?;
            Ok::<_, String>(())
        })
        .unwrap();
    assert_eq!(std::fs::read(dir.join("bajado/sub/más/b.txt")).unwrap(), b"adios");
    assert_eq!(std::fs::read(dir.join("bajado/a.txt")).unwrap(), b"hola");
    assert!(!remote_root.join("árbol").exists(), "la carpeta remota se borró");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Forwards (L/R/D, added live too), agent forwarding, ProxyCommand and a host
/// certificate, against a real OpenSSH. Also needs RUSTY_SSHD_CA (CA public key
/// that signed the server's HostCertificate).
#[test]
#[ignore]
fn real_openssh_extras() {
    use crate::forward::{Forward, ForwardKind, Status};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let port: u16 = std::env::var("RUSTY_SSHD_PORT").unwrap().parse().unwrap();
    let key = std::env::var("RUSTY_SSHD_KEY").unwrap();
    let ca = std::fs::read_to_string(std::env::var("RUSTY_SSHD_CA").unwrap()).unwrap();
    isolated_home("extras");
    let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
    // Only the CA is trusted: no plain key in known_hosts.
    std::fs::write(
        home.join(".ssh/known_hosts"),
        format!("@cert-authority [127.0.0.1]:{port} {ca}"),
    )
    .unwrap();
    // An empty agent to forward.
    let sock = home.join("agent.sock");
    let _ = std::fs::remove_file(&sock);
    std::process::Command::new("ssh-agent")
        .arg("-a")
        .arg(&sock)
        .output()
        .unwrap();
    unsafe { std::env::set_var("SSH_AUTH_SOCK", &sock) };

    // Echo server as the forward destination; free ports for the listeners.
    let echo = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let eport = echo.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in echo.incoming().flatten() {
            std::thread::spawn(move || {
                let mut r = s.try_clone().unwrap();
                let mut w = s;
                let _ = std::io::copy(&mut r, &mut w);
            });
        }
    });
    let free = || {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    };
    let (pl, pd, pr, plive) = (free(), free(), free(), free());

    let target = SshTarget {
        host: "127.0.0.1".into(),
        port,
        user: std::env::var("USER").unwrap(),
        identity_files: vec![key.into()],
        forwards: vec![
            Forward {
                kind: ForwardKind::Local,
                spec: format!("{pl}:127.0.0.1:{eport}"),
            },
            Forward {
                kind: ForwardKind::Dynamic,
                spec: format!("{pd}"),
            },
            Forward {
                kind: ForwardKind::Remote,
                spec: format!("{pr}:127.0.0.1:{eport}"),
            },
        ],
        agent_forward: true,
        proxy: crate::proxy::Proxy {
            kind: crate::proxy::ProxyKind::Command,
            value: "nc %h %p".into(),
        },
        ..Default::default()
    };
    let s = connect_session(target);
    wait_for(&s, "Valid host certificate");
    assert!(!screen(&s).contains("(yes/no)"), "el certificado evita la pregunta");
    let fw = s.forwards.clone().unwrap();
    let start = Instant::now();
    while !fw.list().iter().all(|e| e.status == Status::Active) {
        assert!(start.elapsed() < Duration::from_secs(10), "{:?}", fw.list());
        std::thread::sleep(Duration::from_millis(50));
    }

    let ping = |mut c: std::net::TcpStream| {
        use std::io::{Read, Write};
        c.write_all(b"ping").unwrap();
        let mut b = [0u8; 4];
        c.read_exact(&mut b).unwrap();
        assert_eq!(&b, b"ping");
    };
    ping(std::net::TcpStream::connect(("127.0.0.1", pl)).unwrap()); // -L
    ping(std::net::TcpStream::connect(("127.0.0.1", pr)).unwrap()); // -R (server listens here too)
    runtime().block_on(async {
        // -D through our own SOCKS client.
        let p = crate::proxy::Proxy {
            kind: crate::proxy::ProxyKind::Socks5,
            value: format!("127.0.0.1:{pd}"),
        };
        let mut c = crate::proxy::connect(&p, "127.0.0.1", eport, "u").await.unwrap();
        c.write_all(b"ping").await.unwrap();
        let mut b = [0u8; 4];
        c.read_exact(&mut b).await.unwrap();
        assert_eq!(&b, b"ping");
    });

    // A forward added while connected, then removed.
    let handle = s.ssh_handle.lock().unwrap().clone();
    fw.add(
        Forward {
            kind: ForwardKind::Local,
            spec: format!("{plive}:127.0.0.1:{eport}"),
        },
        handle.clone(),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    ping(std::net::TcpStream::connect(("127.0.0.1", plive)).unwrap());
    let id = fw.list().last().unwrap().id;
    fw.remove(id, handle);
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        std::net::TcpStream::connect(("127.0.0.1", plive)).is_err(),
        "redirección quitada"
    );

    // The remote shell sees the forwarded (empty) agent: exit 1, not 2.
    s.write(b"ssh-add -l; echo FIN-$?\r".to_vec());
    wait_for(&s, "FIN-1");
    drop(s);

    // A CA that did not sign the certificate: refused, back to the plain key.
    let other = home.join("otra-ca");
    std::process::Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&other)
        .status()
        .unwrap();
    let other_pub = std::fs::read_to_string(other.with_extension("pub")).unwrap();
    std::fs::write(
        home.join(".ssh/known_hosts"),
        format!("@cert-authority [127.0.0.1]:{port} {other_pub}"),
    )
    .unwrap();
    let s = connect_session(SshTarget {
        host: "127.0.0.1".into(),
        port,
        user: std::env::var("USER").unwrap(),
        identity_files: vec![std::env::var("RUSTY_SSHD_KEY").unwrap().into()],
        ..Default::default()
    });
    wait_for(&s, "(yes/no)");
    assert!(screen(&s).contains("not accepted"), "{}", screen(&s));
    let _ = std::fs::remove_file(&sock);
}
