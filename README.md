<h1 align="center">
  <img src="assets/icon.svg" alt="Cefiro Terminal icon" width="128" height="128">
  <br>Cefiro Terminal
</h1>
<p align="center">
  The macOS terminal for managing all your machines from a single window.
  <br />
  <a href="#about">About</a>
  ·
  <a href="https://github.com/Cefiro-Labs/cefiro-terminal/releases/latest">Download</a>
  ·
  <a href="docs/manual.md">Manual</a>
  ·
  <a href="#building">Building</a>
</p>

<p align="center">
  <img src="docs/images/cefiro-terminal.png" alt="Cefiro Terminal with an SSH session on web-01 through a bastion, and the connections sidebar" width="900">
</p>

## About

Cefiro Terminal is a native macOS terminal written in Rust. It brings the local shell, SSH,
remote desktop and your Proxmox and TrueNAS servers together as tabs in one window, with
every connection saved in your sidebar.

Each connection can go out through a **gateway**: a proxy, an SSH jump host, or a **VPN that
runs isolated in a Linux micro-VM**. You can keep several clients' VPNs open at once, even
when their subnets overlap, without touching the Mac's network.

## Features

|  |  |
|---|---|
| **Terminal** | Tabs, splits and windows, 34 themes (20 with animated backgrounds), search, links, Kitty images and zsh, bash and fish integration. |
| **SSH and SFTP** | Keys, agent, certificates, ProxyJump, port forwarding and X11, with an SFTP panel over the same connection. |
| **Remote desktop** | RDP and VNC in another tab, with clipboard and, over RDP, sound and shared drives. |
| **Proxmox VE and TrueNAS** | A dashboard of your virtual machines and containers (and TrueNAS apps), with their consoles and power actions. |
| **Gateways and VPNs** | WireGuard, OpenVPN, AnyConnect, GlobalProtect, Fortinet, IPsec and more, each isolated in the micro-VM. |
| **And also** | Telnet, serial port, Zmodem, startup scripts, passwords in the Keychain and automatic updates. |

## Download

Download the `.dmg` from the [latest release](https://github.com/Cefiro-Labs/cefiro-terminal/releases/latest)
and drag **Cefiro Terminal.app** to Applications. Requires macOS 13 or later on Apple silicon.
The app checks GitHub for updates.

If you tried Rusty, install Cefiro Terminal separately. Your Rusty profiles and passwords stay where they were. [Details of the change](docs/releases/v0.4.0.md) (in Spanish).

## Manual

The [manual](docs/manual.md) (in Spanish) covers every feature in detail: shortcuts, profiles
and folders, gateways and VPNs, each protocol, SFTP and settings.

## Building

```bash
cargo run --release   # run
cargo test            # tests
scripts/bundle.sh     # build dist/Cefiro Terminal.app
```

The code's architecture and conventions are in [AGENTS.md](AGENTS.md); the gateways'
micro-VM is described in [vm/README.md](vm/README.md).

## License

Cefiro Terminal is distributed under the [Apache License 2.0](LICENSE). The micro-VM includes
software under other licenses (the GPL-2.0 Linux kernel and Ubuntu packages); its source code
is published with each release. More details in the [manual](docs/manual.md#licencia).
