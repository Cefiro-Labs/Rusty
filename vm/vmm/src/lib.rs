//! Host side of the Rusty gateway micro-VM (macOS, Apple silicon).
//!
//! - [`image`]: kernel, root filesystem and gvproxy on the Mac.
//! - [`daemon`]: keeps the VM running in the background for the app.
//! - [`vpn`]: WireGuard and OpenVPN configurations → `gw_up` requests.
//! - [`saml`]: single sign-on in the Mac's browser (FortiGate, Cisco).
//! - [`bridge`]: the agent's control protocol over any stream (vsock here,
//!   pipes in tests), the control socket and SOCKS5 servers.
//! - `vm` and `sign` (macOS only): Virtualization.framework and the
//!   entitlement it needs.
//!
//! Rusty runs the daemon as `rusty --vmd`; the `rusty-vmm` binary of this
//! crate is a stand-alone launcher for testing.

// Off macOS only the protocol pieces and their tests are built.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

pub mod bridge;
pub mod daemon;
pub mod image;
pub mod saml;
#[cfg(target_os = "macos")]
pub mod sign;
#[cfg(target_os = "macos")]
pub mod vm;
pub mod vpn;
