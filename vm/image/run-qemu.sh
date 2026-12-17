#!/usr/bin/env bash
# Boots the gateway VM under QEMU on Linux, for testing without a Mac.
# The agent listens on TCP instead of vsock; its port is forwarded to
# 127.0.0.1:$PORT (default 10240). Console on stdout (Ctrl-A X quits).
#
#   OUT     directory with Image and rootfs.erofs (default: vm/out)
#   ROOTFS  root image to boot (default: $OUT/rootfs.erofs)
#   PORT  local port for the control protocol
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=${OUT:-$here/../out}
port=${PORT:-10240}
rootfs=${ROOTFS:-$out/rootfs.erofs}
accel=tcg
[ "$(uname -m)" = aarch64 ] && [ -w /dev/kvm ] && accel=kvm
exec qemu-system-aarch64 -M virt -accel "$accel" -cpu max -smp 2 -m 512 -nographic -no-reboot \
    -kernel "$out/Image" \
    -append "console=ttyAMA0 root=/dev/vda rootfstype=erofs ro init=/sbin/cefiro-terminal-vm-agent panic=-1 quiet \
cefiro-terminal.listen=tcp:0.0.0.0:1024 cefiro-terminal.ip=10.0.2.15/24 cefiro-terminal.gw=10.0.2.2 cefiro-terminal.dns=10.0.2.3 cefiro-terminal.allow_exec=1" \
    -drive "file=$rootfs,format=raw,if=none,id=root,readonly=on" -device virtio-blk-pci,drive=root \
    -netdev "user,id=n0,hostfwd=tcp:127.0.0.1:$port-:1024" -device virtio-net-pci,netdev=n0 \
    -device virtio-rng-pci
