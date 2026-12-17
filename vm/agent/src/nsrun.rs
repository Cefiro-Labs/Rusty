//! `cefiro-terminal-vm-agent nsrun [--dir DIR] NETNS -- ARGV…`: runs a VPN client inside a gateway.
//!
//! Joins the gateway's network namespace and creates private mount and PID
//! namespaces, so the client gets its own `/etc` (an overlay), `/run`, `/tmp`,
//! and `/var/lib/cefiro-terminal` (only its own state dir when `--dir` is given), and
//! everything it starts dies with it.
//! The process forks: the child is PID 1 of the new PID namespace and execs
//! the client; the parent waits, forwarding signals and the exit code.
//!
//! `cefiro-terminal-vm-agent ovpn-up` / `ovpn-down` are OpenVPN's hooks: they write the DNS
//! servers pushed by the server (`foreign_option_N=dhcp-option DNS …`) to the
//! gateway's private `/run/cefiro-terminal-dns` (leaving `/etc/resolv.conf` intact so
//! OpenVPN can re-resolve its server hostname on reconnect) and mark the tunnel
//! up/down via `/run/cefiro-terminal-vpn-up`.

use crate::util::{self, check, cstr, mount};
use std::path::Path;
use std::sync::atomic::{AtomicI32, Ordering};

pub const UP_MARKER: &str = "/run/cefiro-terminal-vpn-up";
pub const DNS_FILE: &str = "/run/cefiro-terminal-dns";

static CHILD: AtomicI32 = AtomicI32::new(0);

extern "C" fn forward_signal(sig: libc::c_int) {
    let pid = CHILD.load(Ordering::Relaxed);
    if pid > 0 {
        unsafe { libc::kill(pid, sig) };
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    let (gw_dir, rest) = match args {
        [flag, dir, rest @ ..] if flag == "--dir" => (Some(dir.as_str()), rest),
        _ => (None, args),
    };
    let [netns, dashdash, argv @ ..] = rest else {
        return Err("usage: cefiro-terminal-vm-agent nsrun [--dir DIR] NETNS -- COMMAND…".into());
    };
    if dashdash != "--" || argv.is_empty() {
        return Err("usage: cefiro-terminal-vm-agent nsrun [--dir DIR] NETNS -- COMMAND…".into());
    }
    util::enter_netns(netns)?;
    check(
        unsafe { libc::unshare(libc::CLONE_NEWNS | libc::CLONE_NEWPID) },
        "unshare",
    )?;
    // Mounts made from now on must not propagate back to the VM.
    mount("none", "/", "", libc::MS_REC | libc::MS_PRIVATE, None)?;
    private_etc()?;
    // Pid files, control sockets (pppd, charon) and cefiro-terminal-dns/marker live here.
    mount(
        "tmpfs",
        "/run",
        "tmpfs",
        libc::MS_NOSUID | libc::MS_NODEV,
        Some("mode=0755,size=8m"),
    )?;
    if let Some(dir) = gw_dir {
        isolate_state_dirs(dir)?;
    }

    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(format!("fork: {}", std::io::Error::last_os_error()));
    }
    if pid == 0 {
        // PID 1 of the gateway: its own /proc, then the client.
        let r = (|| -> Result<(), String> {
            check(unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) }, "prctl")?;
            mount(
                "proc",
                "/proc",
                "proc",
                libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
                None,
            )?;
            let c_args: Vec<_> = argv.iter().map(|a| cstr(a)).collect();
            let mut ptrs: Vec<*const libc::c_char> = c_args.iter().map(|a| a.as_ptr()).collect();
            ptrs.push(std::ptr::null());
            unsafe { libc::execvp(ptrs[0], ptrs.as_ptr()) };
            Err(format!("{}: {}", argv[0], std::io::Error::last_os_error()))
        })();
        eprintln!("cefiro-terminal-vm-agent nsrun: {}", r.unwrap_err());
        unsafe { libc::_exit(127) };
    }
    CHILD.store(pid, Ordering::Relaxed);
    unsafe {
        // SIGUSR1/SIGUSR2/SIGHUP: OpenVPN, openconnect and IPsec restart on them (`gateway::kick`)
        for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGUSR1, libc::SIGUSR2, libc::SIGHUP] {
            libc::signal(sig, forward_signal as *const () as libc::sighandler_t);
        }
    }
    let mut status = 0;
    loop {
        let r = unsafe { libc::waitpid(pid, &mut status, 0) };
        if r == pid {
            break;
        }
        if r < 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return Err(format!("waitpid: {}", std::io::Error::last_os_error()));
        }
    }
    let code = if libc::WIFEXITED(status) {
        libc::WEXITSTATUS(status)
    } else {
        128 + libc::WTERMSIG(status)
    };
    std::process::exit(code);
}

/// Mounts a writable overlay over `/etc`, preserving `/etc/resolv.conf` so
/// VPN clients can resolve their VPN server hostnames via the VM's uplink DNS.
fn private_etc() -> Result<(), String> {
    mount(
        "tmpfs",
        "/mnt",
        "tmpfs",
        libc::MS_NOSUID | libc::MS_NODEV,
        Some("mode=0755,size=16m"),
    )?;
    for d in ["/mnt/etc", "/mnt/work"] {
        std::fs::create_dir(d).map_err(|e| format!("{d}: {e}"))?;
    }
    mount(
        "overlay",
        "/etc",
        "overlay",
        0,
        Some("lowerdir=/etc,upperdir=/mnt/etc,workdir=/mnt/work"),
    )?;
    let _ = std::fs::remove_file("/etc/cefiro-terminal-vpn-up");
    Ok(())
}

/// Gives the gateway private `/tmp`, `/var/tmp` and `/var/lib/cefiro-terminal` containing
/// ONLY its own state directory `gw_dir`, hiding other gateways' credentials.
fn isolate_state_dirs(gw_dir: &str) -> Result<(), String> {
    mount(
        "tmpfs",
        "/tmp",
        "tmpfs",
        libc::MS_NOSUID | libc::MS_NODEV,
        Some("mode=1777,size=16m"),
    )?;
    if Path::new("/var/tmp").exists() {
        mount(
            "tmpfs",
            "/var/tmp",
            "tmpfs",
            libc::MS_NOSUID | libc::MS_NODEV,
            Some("mode=1777,size=8m"),
        )?;
    }
    if Path::new("/var/lib/cefiro-terminal").exists() {
        let has_dir = Path::new(gw_dir).exists();
        if has_dir {
            std::fs::create_dir_all("/mnt/gw").map_err(|e| format!("/mnt/gw: {e}"))?;
            mount(gw_dir, "/mnt/gw", "", libc::MS_BIND, None)?;
        }
        mount(
            "tmpfs",
            "/var/lib/cefiro-terminal",
            "tmpfs",
            libc::MS_NOSUID | libc::MS_NODEV,
            Some("mode=0700,size=4m"),
        )?;
        if has_dir {
            std::fs::create_dir_all(gw_dir).map_err(|e| format!("{gw_dir}: {e}"))?;
            std::fs::set_permissions(gw_dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))
                .map_err(|e| format!("{gw_dir}: {e}"))?;
            mount("/mnt/gw", gw_dir, "", libc::MS_BIND, None)?;
            unsafe { libc::umount2(cstr("/mnt/gw").as_ptr(), libc::MNT_DETACH) };
        }
    }
    Ok(())
}

/// The `dhcp-option DNS`/`DNS6` and `DOMAIN`/`DOMAIN-SEARCH` values of
/// OpenVPN's `foreign_option_N` variables.
fn pushed_dns_and_domains(vars: impl Iterator<Item = (String, String)>) -> (Vec<String>, Vec<String>) {
    let mut opts: Vec<(u32, String)> = vars
        .filter_map(|(k, v)| Some((k.strip_prefix("foreign_option_")?.parse().ok()?, v)))
        .collect();
    opts.sort();
    let mut servers = Vec::new();
    let mut domains = Vec::new();
    for (_, v) in opts {
        let mut w = v.split_whitespace();
        if w.next() != Some("dhcp-option") {
            continue;
        }
        match w.next() {
            Some("DNS" | "DNS6") => {
                if let Some(ip) = w.next()
                    && ip.parse::<std::net::IpAddr>().is_ok()
                {
                    servers.push(ip.to_string());
                }
            }
            Some("DOMAIN" | "DOMAIN-SEARCH") => {
                for dom in w {
                    let dom = dom.trim_matches('.');
                    if !dom.is_empty()
                        && dom
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                        && !domains.iter().any(|d: &String| d.eq_ignore_ascii_case(dom))
                    {
                        domains.push(dom.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    (servers, domains)
}

pub fn ovpn_up() -> Result<(), String> {
    let (servers, domains) = pushed_dns_and_domains(std::env::vars());
    let mut body = String::new();
    if !domains.is_empty() {
        body.push_str(&format!("search {}\n", domains.join(" ")));
    }
    for s in &servers {
        body.push_str(&format!("nameserver {s}\n"));
    }
    std::fs::write(DNS_FILE, body).map_err(|e| format!("{DNS_FILE}: {e}"))?;
    std::fs::write(UP_MARKER, "").map_err(|e| format!("{UP_MARKER}: {e}"))?;
    let dns = if servers.is_empty() {
        msg!("none")
    } else {
        servers.join(", ")
    };
    println!("cefiro-terminal-vm-agent: {}", msg!("tunnel up, DNS: {dns}"));
    Ok(())
}

pub fn ovpn_down() -> Result<(), String> {
    let _ = std::fs::remove_file(UP_MARKER);
    let _ = std::fs::remove_file(DNS_FILE);
    println!("cefiro-terminal-vm-agent: {}", msg!("OpenVPN tunnel closed"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pushed_dns() {
        let vars = [
            ("foreign_option_2", "dhcp-option DNS 10.0.0.2"),
            ("foreign_option_1", "dhcp-option DNS 10.0.0.1"),
            ("foreign_option_3", "dhcp-option DOMAIN corp"),
            ("foreign_option_4", "dhcp-option DOMAIN-SEARCH sub.corp"),
            ("foreign_option_10", "dhcp-option DNS6 fd00::53"),
            ("PATH", "/bin"),
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()));
        let (dns, domains) = pushed_dns_and_domains(vars.into_iter());
        assert_eq!(dns, ["10.0.0.1", "10.0.0.2", "fd00::53"]);
        assert_eq!(domains, ["corp", "sub.corp"]);
    }
}
