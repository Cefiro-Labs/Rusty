//! PID 1 duties: mount the writable parts of the system, configure the
//! uplink, start the control server in a child process and reap orphans.
//!
//! The root filesystem is a read-only EROFS image. `/run`, `/tmp`, `/var` and
//! `/mnt` are tmpfs and `/etc` is an overlay, so nothing persists between
//! boots. The uplink (`eth0`, served by gvproxy on the host) is configured
//! statically from the kernel command line:
//!
//! - `cefiro-terminal.ip=192.168.127.2/24`, `cefiro-terminal.gw=192.168.127.1`, `cefiro-terminal.dns=192.168.127.1`
//! - `cefiro-terminal.listen=vsock:1024` (or `tcp:0.0.0.0:1024` to test under QEMU)

use crate::gateway;
use crate::util::{mount, run};
use std::collections::HashMap;
use std::time::Duration;

pub fn run_as_init() -> Result<(), String> {
    // The kernel starts init without PATH. Still single threaded here.
    unsafe { std::env::set_var("PATH", "/usr/sbin:/usr/bin:/sbin:/bin") };
    if let Err(e) = setup() {
        // Fail closed: never expose the control server without root firewall rules.
        println!(
            "cefiro-terminal-vm-agent: {}",
            msg!("fatal error while starting: {e}; shutting down")
        );
        std::thread::sleep(Duration::from_secs(1));
        unsafe {
            libc::sync();
            libc::reboot(libc::RB_POWER_OFF);
        }
        return Err(e);
    }
    let cmdline = std::fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let params = parse_cmdline(&cmdline);
    let listen = params
        .get("cefiro-terminal.listen")
        .cloned()
        .unwrap_or_else(|| "vsock:1024".into());
    if params.get("cefiro-terminal.allow_exec").is_some_and(|v| v == "1") {
        crate::server::set_allow_exec(true);
    }

    let pid = unsafe { libc::fork() };
    if pid < 0 {
        let e = std::io::Error::last_os_error();
        println!("cefiro-terminal-vm-agent: {}", msg!("fork failed: {e}; shutting down"));
        unsafe {
            libc::sync();
            libc::reboot(libc::RB_POWER_OFF);
        }
        return Err(msg!("fork failed"));
    }
    if pid == 0 {
        if let Err(e) = crate::server::serve(&listen) {
            println!("cefiro-terminal-vm-agent: {e}");
        }
        unsafe { libc::_exit(1) };
    }
    // Reap everything; if the server dies the VM is useless: power off.
    loop {
        let mut status = 0;
        let r = unsafe { libc::waitpid(-1, &mut status, 0) };
        if r == pid {
            println!(
                "cefiro-terminal-vm-agent: {}",
                msg!("the control server exited; shutting down")
            );
            std::thread::sleep(Duration::from_secs(1));
            unsafe {
                libc::sync();
                libc::reboot(libc::RB_POWER_OFF);
            }
        }
        if r < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD) {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

fn setup() -> Result<(), String> {
    let nosuid = libc::MS_NOSUID | libc::MS_NODEV;
    mount("proc", "/proc", "proc", nosuid | libc::MS_NOEXEC, None)?;
    mount("sysfs", "/sys", "sysfs", nosuid | libc::MS_NOEXEC, None)?;
    // devtmpfs is mounted by the kernel (CONFIG_DEVTMPFS_MOUNT)
    // devtmpfs lacks these; `nft -f -` and `wg setconf wg0 /dev/stdin` need them.
    for (link, target) in [
        ("fd", "/proc/self/fd"),
        ("stdin", "/proc/self/fd/0"),
        ("stdout", "/proc/self/fd/1"),
        ("stderr", "/proc/self/fd/2"),
    ] {
        let _ = std::os::unix::fs::symlink(target, format!("/dev/{link}"));
    }
    let _ = std::fs::create_dir("/dev/pts");
    mount(
        "devpts",
        "/dev/pts",
        "devpts",
        libc::MS_NOSUID | libc::MS_NOEXEC,
        Some("ptmxmode=0666"),
    )?;
    for dir in ["/run", "/tmp", "/var", "/mnt"] {
        mount("tmpfs", dir, "tmpfs", nosuid, Some("mode=0755"))?;
    }
    std::fs::set_permissions("/tmp", std::os::unix::fs::PermissionsExt::from_mode(0o1777)).ok();
    for dir in [
        "/run/etc",
        "/run/etc-work",
        "/var/lib/cefiro-terminal",
        "/var/log",
        "/var/tmp",
    ] {
        std::fs::create_dir_all(dir).map_err(|e| format!("{dir}: {e}"))?;
    }
    // charon and pppd write pid files and sockets in /var/run
    let _ = std::os::unix::fs::symlink("/run", "/var/run");
    mount(
        "overlay",
        "/etc",
        "overlay",
        0,
        Some("lowerdir=/etc,upperdir=/run/etc,workdir=/run/etc-work"),
    )?;
    let hostname = b"cefiro-terminal-gw";
    unsafe { libc::sethostname(hostname.as_ptr().cast(), hostname.len()) };

    let cmdline = std::fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let p = parse_cmdline(&cmdline);
    let get = |k: &str, d: &str| p.get(k).cloned().unwrap_or_else(|| d.to_string());
    let (ip, gw, dns) = (
        get("cefiro-terminal.ip", "192.168.127.2/24"),
        get("cefiro-terminal.gw", "192.168.127.1"),
        get("cefiro-terminal.dns", "192.168.127.1"),
    );
    std::fs::write("/etc/resolv.conf", format!("nameserver {dns}\n")).map_err(|e| format!("resolv.conf: {e}"))?;
    gateway::set_uplink_dns(&dns);
    std::fs::write("/etc/hostname", "cefiro-terminal-gw\n").ok();
    run(&["ip", "link", "set", "lo", "up"])?;
    run(&["ip", "link", "set", "eth0", "up"])?;
    run(&["ip", "addr", "add", &ip, "dev", "eth0"])?;
    run(&["ip", "route", "add", "default", "via", &gw])?;
    gateway::set_uplink("eth0");
    gateway::setup_root()?;
    println!("cefiro-terminal-vm-agent: {}", msg!("network ready ({ip} via {gw})"));
    Ok(())
}

fn parse_cmdline(cmdline: &str) -> HashMap<String, String> {
    cmdline
        .split_whitespace()
        .filter_map(|w| w.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn cmdline() {
        let p = super::parse_cmdline(
            "console=hvc0 ro cefiro-terminal.listen=tcp:0.0.0.0:1024 cefiro-terminal.ip=10.0.2.15/24\n",
        );
        assert_eq!(p["cefiro-terminal.listen"], "tcp:0.0.0.0:1024");
        assert_eq!(p["cefiro-terminal.ip"], "10.0.2.15/24");
        assert!(!p.contains_key("ro"));
    }
}
