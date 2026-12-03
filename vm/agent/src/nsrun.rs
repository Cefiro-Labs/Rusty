//! `rusty-agent nsrun NETNS -- ARGV…`: runs a VPN client inside a gateway.
//!
//! Joins the gateway's network namespace and creates private mount and PID
//! namespaces, so the client gets its own `/etc` (an overlay: the resolv.conf
//! it writes stays in the gateway) and `/run` and everything it starts dies with it.
//! The process forks: the child is PID 1 of the new PID namespace and execs
//! the client; the parent waits, forwarding signals and the exit code.
//!
//! `rusty-agent ovpn-up` is the OpenVPN `--up` hook: it writes the DNS servers
//! pushed by the server (`foreign_option_N=dhcp-option DNS …`) to that private
//! resolv.conf and marks the tunnel as up.

use crate::util::{self, check, cstr, mount};
use std::sync::atomic::{AtomicI32, Ordering};

static CHILD: AtomicI32 = AtomicI32::new(0);

extern "C" fn forward_signal(sig: libc::c_int) {
    let pid = CHILD.load(Ordering::Relaxed);
    if pid > 0 {
        unsafe { libc::kill(pid, sig) };
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    let [netns, dashdash, argv @ ..] = args else {
        return Err("uso: rusty-agent nsrun NETNS -- ORDEN…".into());
    };
    if dashdash != "--" || argv.is_empty() {
        return Err("uso: rusty-agent nsrun NETNS -- ORDEN…".into());
    }
    util::enter_netns(netns)?;
    check(
        unsafe { libc::unshare(libc::CLONE_NEWNS | libc::CLONE_NEWPID) },
        "unshare",
    )?;
    // Mounts made from now on must not propagate back to the VM.
    mount("none", "/", "", libc::MS_REC | libc::MS_PRIVATE, None)?;
    private_etc()?;
    // Pid files and control sockets (pppd, charon) must not clash between gateways.
    mount(
        "tmpfs",
        "/run",
        "tmpfs",
        libc::MS_NOSUID | libc::MS_NODEV,
        Some("mode=0755,size=8m"),
    )?;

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
        eprintln!("rusty-agent nsrun: {}", r.unwrap_err());
        unsafe { libc::_exit(127) };
    }
    CHILD.store(pid, Ordering::Relaxed);
    unsafe {
        // SIGUSR1/SIGUSR2/SIGHUP: OpenVPN and openconnect restart on them (`gateway::kick`)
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

/// Mounts a writable overlay over `/etc` with an empty resolv.conf.
fn private_etc() -> Result<(), String> {
    mount(
        "tmpfs",
        "/mnt",
        "tmpfs",
        libc::MS_NOSUID | libc::MS_NODEV,
        Some("mode=0755,size=8m"),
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
    std::fs::write("/etc/resolv.conf", "").map_err(|e| format!("/etc/resolv.conf: {e}"))?;
    let _ = std::fs::remove_file("/etc/rusty-vpn-up");
    Ok(())
}

/// The `dhcp-option DNS` values of OpenVPN's `foreign_option_N` variables.
fn pushed_dns(vars: impl Iterator<Item = (String, String)>) -> Vec<String> {
    let mut opts: Vec<(u32, String)> = vars
        .filter_map(|(k, v)| Some((k.strip_prefix("foreign_option_")?.parse().ok()?, v)))
        .collect();
    opts.sort();
    opts.into_iter()
        .filter_map(|(_, v)| {
            let mut w = v.split_whitespace();
            (w.next() == Some("dhcp-option") && matches!(w.next(), Some("DNS" | "DNS6")))
                .then(|| w.next().map(String::from))
                .flatten()
        })
        .collect()
}

pub fn ovpn_up() -> Result<(), String> {
    let servers = pushed_dns(std::env::vars());
    let body: String = servers.iter().map(|s| format!("nameserver {s}\n")).collect();
    std::fs::write("/etc/resolv.conf", body).map_err(|e| format!("/etc/resolv.conf: {e}"))?;
    std::fs::write("/etc/rusty-vpn-up", "").map_err(|e| format!("/etc/rusty-vpn-up: {e}"))?;
    println!(
        "rusty-agent: túnel activo, DNS: {}",
        if servers.is_empty() {
            "ninguno".into()
        } else {
            servers.join(", ")
        }
    );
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
            ("foreign_option_10", "dhcp-option DNS6 fd00::53"),
            ("PATH", "/bin"),
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()));
        assert_eq!(pushed_dns(vars.into_iter()), ["10.0.0.1", "10.0.0.2", "fd00::53"]);
    }
}
