#!/usr/bin/env bash
# Builds the arm64 kernel of the gateway micro-VM: an uncompressed `Image`
# (what Virtualization.framework's VZLinuxBootLoader expects on Apple silicon)
# with everything built in from kernel.config.
#
# Needs a Linux host with an aarch64 cross compiler and the kernel build
# tools (Debian/Ubuntu: gcc-aarch64-linux-gnu make flex bison bc libssl-dev).
#
#   KERNEL_TARBALL  kernel source tarball (default: Ubuntu's linux-source package,
#                   /usr/src/linux-source-*/linux-source-*.tar.bz2)
#   OUT             output directory (default: vm/out)
#   CROSS_COMPILE   default aarch64-linux-gnu- (empty when building on arm64)
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
out=${OUT:-$here/../out}
mkdir -p "$out"
out=$(cd "$out" && pwd)

tarball=${KERNEL_TARBALL:-$(ls /usr/src/linux-source-*/linux-source-*.tar.* 2>/dev/null | sort -V | tail -1)}
if [ -z "$tarball" ] || [ ! -f "$tarball" ]; then
    echo "No encuentro las fuentes del kernel: instala linux-source o define KERNEL_TARBALL" >&2
    exit 1
fi
if [ "$(uname -m)" = aarch64 ]; then cross=${CROSS_COMPILE-}; else cross=${CROSS_COMPILE-aarch64-linux-gnu-}; fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
echo "Fuentes: $tarball"
tar -xf "$tarball" -C "$work" --strip-components=1

mk() { make -C "$work" ARCH=arm64 CROSS_COMPILE="$cross" "$@"; }
# allnoconfig + KCONFIG_ALLCONFIG: everything off except what the fragment asks for.
mk KCONFIG_ALLCONFIG="$here/kernel.config" allnoconfig >/dev/null

missing=0
while IFS= read -r line; do
    case "$line" in CONFIG_*=*) ;; *) continue ;; esac
    if ! grep -qx "$line" "$work/.config"; then
        echo "Falta en la configuración final: $line" >&2
        missing=1
    fi
done < "$here/kernel.config"
[ "$missing" = 0 ] || exit 1

mk -j"$(nproc)" Image
cp "$work/arch/arm64/boot/Image" "$out/Image"
cp "$work/.config" "$out/kernel.config.full"
echo "Kernel: $out/Image ($(du -h "$out/Image" | cut -f1))"
