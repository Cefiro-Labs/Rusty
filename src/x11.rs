//! The local X server (XQuartz on macOS) for X11 forwarding.

use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq)]
pub enum Socket {
    Unix(PathBuf),
    Tcp(String, u16),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Display {
    pub socket: Socket,
    pub screen: u32,
    /// MIT-MAGIC-COOKIE-1, hex.
    pub cookie: String,
}

/// Parse a DISPLAY value: "/private/tmp/…/org.xquartz:0", ":0", "host:10.0".
pub fn parse_display(d: &str) -> Option<(Socket, u32)> {
    let (head, tail) = d.rsplit_once(':')?;
    let (num, screen) = match tail.split_once('.') {
        Some((n, s)) => (n.parse::<u16>().ok()?, s.parse().ok()?),
        None => (tail.parse::<u16>().ok()?, 0),
    };
    let socket = if d.starts_with('/') {
        // XQuartz: the socket file is the whole DISPLAY value.
        Socket::Unix(PathBuf::from(d))
    } else if head.is_empty() || head == "unix" {
        Socket::Unix(PathBuf::from(format!("/tmp/.X11-unix/X{num}")))
    } else {
        Socket::Tcp(head.to_string(), 6000u16.checked_add(num)?)
    };
    Some((socket, screen))
}

fn random_cookie() -> Result<String, String> {
    let mut b = [0u8; 16];
    getrandom_fill(&mut b).map_err(|e| format!("no se pudo generar cookie X11: {e}"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

fn getrandom_fill(b: &mut [u8]) -> std::io::Result<()> {
    use std::io::Read;
    std::fs::File::open("/dev/urandom")?.read_exact(b)
}

/// The local display, with its cookie from `xauth` when available.
pub fn local_display() -> Result<Display, String> {
    let d = std::env::var("DISPLAY")
        .ok()
        .filter(|d| !d.is_empty())
        .ok_or("no hay DISPLAY: instala XQuartz y ábrelo para usar X11")?;
    if d.starts_with('-') {
        return Err(format!("DISPLAY no válido: {d}"));
    }
    let (socket, screen) = parse_display(&d).ok_or_else(|| format!("DISPLAY no válido: {d}"))?;
    let cookie = ["/opt/X11/bin/xauth", "xauth"]
        .iter()
        .find_map(|bin| {
            let out = std::process::Command::new(bin).args(["list", &d]).output().ok()?;
            let text = String::from_utf8(out.stdout).ok()?;
            text.lines().find_map(|l| {
                let mut f = l.split_whitespace();
                let (_, proto, hex) = (f.next()?, f.next()?, f.next()?);
                (proto == "MIT-MAGIC-COOKIE-1").then(|| hex.to_string())
            })
        })
        .map(Ok)
        .unwrap_or_else(random_cookie)?;
    Ok(Display { socket, screen, cookie })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displays() {
        assert_eq!(
            parse_display("/private/tmp/com.apple.launchd.x/org.xquartz:0"),
            Some((Socket::Unix("/private/tmp/com.apple.launchd.x/org.xquartz:0".into()), 0))
        );
        assert_eq!(parse_display(":1"), Some((Socket::Unix("/tmp/.X11-unix/X1".into()), 0)));
        assert_eq!(
            parse_display("10.0.0.2:10.1"),
            Some((Socket::Tcp("10.0.0.2".into(), 6010), 1))
        );
        assert_eq!(parse_display("nada"), None);
        assert_eq!(parse_display("host:60000"), None);
        assert_eq!(random_cookie().unwrap().len(), 32);
    }
}
