//! The VM itself (macOS only): Virtualization.framework configuration, the
//! gvproxy network and vsock connections to the agent.
//!
//! The network is a virtio-net device attached to a connected unixgram
//! socket; gvproxy (gvisor-tap-vsock, `-listen-vfkit`) sits on the other end
//! and turns the guest's Ethernet frames into ordinary sockets of this user,
//! so the host's routing, DNS and VPNs are never touched.

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchQueueAttr, DispatchRetained};
use objc2::AllocAnyThread;
use objc2::rc::Retained;
use objc2_foundation::{NSArray, NSError, NSFileHandle, NSString, NSURL};
use objc2_virtualization::*;
use std::io;
use std::os::fd::{FromRawFd, IntoRawFd};
use std::os::unix::net::{UnixDatagram, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// Port the agent listens on inside the guest.
pub const AGENT_PORT: u32 = 1024;
/// gvproxy's default subnet expects the guest at 192.168.127.2 with this MAC.
const GUEST_MAC: &str = "5a:94:ef:e4:0c:ee";

pub struct Options {
    pub kernel: PathBuf,
    pub rootfs: PathBuf,
    pub dir: PathBuf,
    pub gvproxy: PathBuf,
    pub cpus: usize,
    pub memory_mib: u64,
    pub console: Option<PathBuf>,
}

/// Objective-C objects only touched on the VM's queue.
struct OnQueue<T>(T);
unsafe impl<T> Send for OnQueue<T> {}
unsafe impl<T> Sync for OnQueue<T> {}

pub struct Vm {
    vm: Arc<OnQueue<Retained<VZVirtualMachine>>>,
    queue: DispatchRetained<DispatchQueue>,
    gvproxy: Child,
}

fn ns_err(e: &NSError) -> String {
    e.localizedDescription().to_string()
}

/// Starts gvproxy and returns it with the datagram socket for the VM.
fn start_network(opts: &Options) -> io::Result<(Child, UnixDatagram)> {
    let gv_sock = opts.dir.join("gvproxy.sock");
    let vm_sock = opts.dir.join("net.sock");
    for p in [&gv_sock, &vm_sock] {
        let _ = std::fs::remove_file(p);
    }
    let log = std::fs::File::create(opts.dir.join("gvproxy.log"))?;
    let child = Command::new(&opts.gvproxy)
        .arg("-listen-vfkit")
        .arg(format!("unixgram://{}", gv_sock.display()))
        .args(["-ssh-port", "-1"])
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .spawn()
        .map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("no se puede lanzar gvproxy ({}): {e}", opts.gvproxy.display()),
            )
        })?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !gv_sock.exists() {
        if Instant::now() > deadline {
            return Err(io::Error::other("gvproxy no ha creado su socket (mira gvproxy.log)"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let sock = UnixDatagram::bind(&vm_sock)?;
    sock.connect(&gv_sock)?;
    for (opt, size) in [(libc::SO_SNDBUF, 1 << 20), (libc::SO_RCVBUF, 4 << 20)] {
        let size: libc::c_int = size;
        let fd = std::os::fd::AsRawFd::as_raw_fd(&sock);
        unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                opt,
                (&size as *const libc::c_int).cast(),
                size_of_val(&size) as _,
            )
        };
    }
    // vfkit's greeting: lets gvproxy learn our address before the first frame.
    sock.send(b"VFKT")?;
    Ok((child, sock))
}

fn file_url(p: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&p.to_string_lossy()))
}

fn configuration(opts: &Options, net: UnixDatagram) -> Result<Retained<VZVirtualMachineConfiguration>, String> {
    unsafe {
        let boot = VZLinuxBootLoader::initWithKernelURL(VZLinuxBootLoader::alloc(), &file_url(&opts.kernel));
        boot.setCommandLine(&NSString::from_str(
            "console=hvc0 root=/dev/vda rootfstype=erofs ro init=/sbin/rusty-agent panic=-1 quiet",
        ));
        let cfg = VZVirtualMachineConfiguration::new();
        let boot: &VZBootLoader = &boot;
        cfg.setBootLoader(Some(boot));
        cfg.setCPUCount(opts.cpus);
        cfg.setMemorySize(opts.memory_mib * 1024 * 1024);

        let disk = VZDiskImageStorageDeviceAttachment::initWithURL_readOnly_error(
            VZDiskImageStorageDeviceAttachment::alloc(),
            &file_url(&opts.rootfs),
            true,
        )
        .map_err(|e| format!("{}: {}", opts.rootfs.display(), ns_err(&e)))?;
        let disk: &VZStorageDeviceAttachment = &disk;
        let block =
            VZVirtioBlockDeviceConfiguration::initWithAttachment(VZVirtioBlockDeviceConfiguration::alloc(), disk);
        let block: &VZStorageDeviceConfiguration = &block;
        cfg.setStorageDevices(&NSArray::from_slice(&[block]));

        let console_out = match &opts.console {
            Some(path) => {
                let f = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
                NSFileHandle::initWithFileDescriptor_closeOnDealloc(NSFileHandle::alloc(), f.into_raw_fd(), true)
            }
            None => NSFileHandle::fileHandleWithStandardOutput(),
        };
        let serial_att = VZFileHandleSerialPortAttachment::initWithFileHandleForReading_fileHandleForWriting(
            VZFileHandleSerialPortAttachment::alloc(),
            None,
            Some(&console_out),
        );
        let serial = VZVirtioConsoleDeviceSerialPortConfiguration::new();
        let serial_att: &VZSerialPortAttachment = &serial_att;
        serial.setAttachment(Some(serial_att));
        let serial: &VZSerialPortConfiguration = &serial;
        cfg.setSerialPorts(&NSArray::from_slice(&[serial]));

        let entropy = VZVirtioEntropyDeviceConfiguration::new();
        let entropy: &VZEntropyDeviceConfiguration = &entropy;
        cfg.setEntropyDevices(&NSArray::from_slice(&[entropy]));

        let vsock = VZVirtioSocketDeviceConfiguration::new();
        let vsock: &VZSocketDeviceConfiguration = &vsock;
        cfg.setSocketDevices(&NSArray::from_slice(&[vsock]));

        let balloon = VZVirtioTraditionalMemoryBalloonDeviceConfiguration::new();
        let balloon: &VZMemoryBalloonDeviceConfiguration = &balloon;
        cfg.setMemoryBalloonDevices(&NSArray::from_slice(&[balloon]));

        let handle =
            NSFileHandle::initWithFileDescriptor_closeOnDealloc(NSFileHandle::alloc(), net.into_raw_fd(), true);
        let att = VZFileHandleNetworkDeviceAttachment::initWithFileHandle(
            VZFileHandleNetworkDeviceAttachment::alloc(),
            &handle,
        );
        let nic = VZVirtioNetworkDeviceConfiguration::new();
        let mac =
            VZMACAddress::initWithString(VZMACAddress::alloc(), &NSString::from_str(GUEST_MAC)).expect("valid MAC");
        nic.setMACAddress(&mac);
        let att: &VZNetworkDeviceAttachment = &att;
        nic.setAttachment(Some(att));
        let nic: &VZNetworkDeviceConfiguration = &nic;
        cfg.setNetworkDevices(&NSArray::from_slice(&[nic]));

        cfg.validateWithError()
            .map_err(|e| format!("configuración de la VM no válida: {}", ns_err(&e)))?;
        Ok(cfg)
    }
}

impl Vm {
    pub fn start(opts: &Options) -> Result<Vm, String> {
        if !unsafe { VZVirtualMachine::isSupported() } {
            return Err("este Mac no admite Virtualization.framework".into());
        }
        let (gvproxy, net) = start_network(opts).map_err(|e| e.to_string())?;
        let mut gv = Some(gvproxy);
        let cleanup = |gv: &mut Option<Child>| {
            if let Some(mut c) = gv.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        };
        let cfg = match configuration(opts, net) {
            Ok(c) => c,
            Err(e) => {
                cleanup(&mut gv);
                return Err(e);
            }
        };
        let queue = DispatchQueue::new("rusty.vm", DispatchQueueAttr::SERIAL);
        let vm = unsafe { VZVirtualMachine::initWithConfiguration_queue(VZVirtualMachine::alloc(), &cfg, &queue) };
        let vm = Arc::new(OnQueue(vm));
        let (tx, rx) = mpsc::channel::<Result<(), String>>();
        let vm2 = vm.clone();
        queue.exec_async(move || {
            let block = RcBlock::new(move |err: *mut NSError| {
                let r = match unsafe { err.as_ref() } {
                    None => Ok(()),
                    Some(e) => Err(ns_err(e)),
                };
                let _ = tx.send(r);
            });
            unsafe { vm2.0.startWithCompletionHandler(&block) };
        });
        match rx.recv_timeout(Duration::from_secs(30)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                cleanup(&mut gv);
                return Err(format!("la VM no arranca: {e}"));
            }
            Err(_) => {
                cleanup(&mut gv);
                return Err("la VM no arranca (sin respuesta)".into());
            }
        }
        Ok(Vm {
            vm,
            queue,
            gvproxy: gv.take().unwrap(),
        })
    }

    /// A function that opens a new vsock connection to the agent.
    pub fn dialer(&self) -> crate::bridge::Dial {
        let (vm, queue) = (self.vm.clone(), self.queue.clone());
        Arc::new(move || {
            let (tx, rx) = mpsc::channel::<io::Result<UnixStream>>();
            let vm = vm.clone();
            queue.exec_async(move || {
                let tx = OnQueue(tx);
                let block = RcBlock::new(move |conn: *mut VZVirtioSocketConnection, err: *mut NSError| {
                    let r = match (unsafe { conn.as_ref() }, unsafe { err.as_ref() }) {
                        (Some(c), _) => {
                            // Our own descriptor: the connection object closes its one.
                            let fd = unsafe { libc::dup(c.fileDescriptor()) };
                            if fd < 0 {
                                Err(io::Error::last_os_error())
                            } else {
                                Ok(unsafe { UnixStream::from_raw_fd(fd) })
                            }
                        }
                        (None, Some(e)) => Err(io::Error::other(ns_err(e))),
                        (None, None) => Err(io::Error::other("vsock: sin conexión")),
                    };
                    let _ = tx.0.send(r);
                });
                let devices = unsafe { vm.0.socketDevices() };
                let Some(dev) = devices.firstObject() else {
                    block.call((std::ptr::null_mut(), std::ptr::null_mut()));
                    return;
                };
                match dev.downcast::<VZVirtioSocketDevice>() {
                    Ok(dev) => unsafe { dev.connectToPort_completionHandler(AGENT_PORT, &block) },
                    Err(_) => block.call((std::ptr::null_mut(), std::ptr::null_mut())),
                }
            });
            rx.recv_timeout(Duration::from_secs(10))
                .map_err(|_| io::Error::other("vsock: sin respuesta"))?
        })
    }

    pub fn state(&self) -> VZVirtualMachineState {
        let (tx, rx) = mpsc::channel();
        let vm = self.vm.clone();
        self.queue.exec_sync(move || {
            let _ = tx.send(unsafe { vm.0.state() });
        });
        rx.recv().unwrap_or(VZVirtualMachineState::Error)
    }

    pub fn is_running(&self) -> bool {
        matches!(
            self.state(),
            VZVirtualMachineState::Running | VZVirtualMachineState::Starting
        )
    }

    /// Hard stop (the guest was asked to power off first, if possible).
    pub fn stop(&mut self) {
        if self.is_running() {
            let (tx, rx) = mpsc::channel::<()>();
            let vm = self.vm.clone();
            self.queue.exec_async(move || {
                let tx = OnQueue(tx);
                let block = RcBlock::new(move |_err: *mut NSError| {
                    let _ = tx.0.send(());
                });
                unsafe { vm.0.stopWithCompletionHandler(&block) };
            });
            let _ = rx.recv_timeout(Duration::from_secs(10));
        }
        let _ = self.gvproxy.kill();
        let _ = self.gvproxy.wait();
    }
}
