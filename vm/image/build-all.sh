#!/usr/bin/env bash
# Builds the whole VM image into vm/out: cefiro-terminal-vm-agent (static, aarch64 musl),
# the kernel `Image` and `rootfs.erofs`. Linux only (see build-kernel.sh and
# build-rootfs.sh for what each step needs).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
export OUT=${OUT:-$here/../out}
cd "$here/.."
if [ "$(uname -m)" != aarch64 ]; then
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=${CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER:-aarch64-linux-gnu-gcc}
fi
cargo build --release -p cefiro-terminal-vm-agent --target aarch64-unknown-linux-musl
export AGENT=$PWD/target/aarch64-unknown-linux-musl/release/cefiro-terminal-vm-agent
"$here/build-kernel.sh"
"$here/build-rootfs.sh"
(cd "$OUT" && sha256sum Image rootfs.erofs > SHA256SUMS)
echo "Imagen lista en $OUT"
