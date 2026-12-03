#!/usr/bin/env bash
# Builds the root filesystem of the gateway micro-VM: a read-only EROFS image
# with rusty-agent as /sbin/rusty-agent (the kernel runs it as init) and the
# arm64 tools it drives: iproute2, nftables, wireguard-tools, openvpn and a
# static busybox for diagnostics.
#
# Packages come from Ubuntu's arm64 archive (ports.ubuntu.com) and are only
# unpacked, never configured, so no arm64 code runs on the build host. Needs
# apt, dpkg-deb, the Ubuntu archive keyring and erofs-utils (mkfs.erofs):
# any Ubuntu host or GitHub's ubuntu runners.
#
#   AGENT    rusty-agent built for aarch64-unknown-linux-musl (required)
#   OUT      output directory (default: vm/out)
#   SUITE    Ubuntu release (default: noble)
#   MIRROR   default http://ports.ubuntu.com/ubuntu-ports
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
out=${OUT:-$here/../out}
suite=${SUITE:-noble}
mirror=${MIRROR:-http://ports.ubuntu.com/ubuntu-ports}
keyring=/usr/share/keyrings/ubuntu-archive-keyring.gpg
packages=(iproute2 nftables wireguard-tools openvpn busybox-static)

[ -n "${AGENT:-}" ] && [ -f "$AGENT" ] || { echo "Define AGENT con la ruta de rusty-agent (aarch64 musl)" >&2; exit 1; }
[ -f "$keyring" ] || { echo "Falta $keyring (paquete ubuntu-keyring)" >&2; exit 1; }
command -v mkfs.erofs >/dev/null || { echo "Falta mkfs.erofs (paquete erofs-utils)" >&2; exit 1; }
agent=$(realpath "$AGENT")
mkdir -p "$out"
out=$(cd "$out" && pwd)

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
apt_root=$work/apt
rootfs=$work/rootfs
mkdir -p "$apt_root"/etc/apt/{apt.conf.d,preferences.d,sources.list.d} "$apt_root"/var/lib/apt/lists/partial \
    "$apt_root"/var/cache/apt/archives/partial "$apt_root"/var/lib/dpkg "$rootfs"
touch "$apt_root"/var/lib/dpkg/status
for pocket in "$suite" "$suite-updates" "$suite-security"; do
    echo "deb [arch=arm64 signed-by=$keyring] $mirror $pocket main universe"
done > "$apt_root/etc/apt/sources.list"

apt_opts=(-o "Dir=$apt_root" -o "Dir::State::status=$apt_root/var/lib/dpkg/status"
    -o APT::Architecture=arm64 -o APT::Architectures::=arm64 -o "Dir::Etc::trusted=/dev/null"
    -o "Dir::Cache=$apt_root/var/cache/apt" -o "Dir::Cache::archives=$apt_root/var/cache/apt/archives" -o Debug::NoLocking=1 -o APT::Install-Recommends=false -o APT::Sandbox::User=root)
apt-get "${apt_opts[@]}" update -qq
# With an empty dpkg status every dependency is downloaded too.
apt-get "${apt_opts[@]}" install -y -qq --download-only "${packages[@]}" >/dev/null
for deb in "$apt_root"/var/cache/apt/archives/*.deb; do
    dpkg-deb -x "$deb" "$rootfs"
done
ls "$apt_root"/var/cache/apt/archives/*.deb | sed 's|.*/||' > "$out/rootfs-packages.txt"

cd "$rootfs"
# Ubuntu is usr-merged: /bin, /sbin and /lib are links into /usr.
for d in bin sbin lib; do
    mkdir -p "usr/$d"
    if [ -d "$d" ] && [ ! -L "$d" ]; then
        cp -a "$d/." "usr/$d/"
        rm -rf "$d"
    fi
    ln -sfn "usr/$d" "$d"
done
rm -rf usr/share/{doc,man,info,locale,lintian,bug,bash-completion} etc/init.d etc/systemd usr/lib/systemd var
# busybox applets that no package provides (sh, ps, ping…)
for applet in $(busybox --list 2>/dev/null || true); do
    [ -e "usr/bin/$applet" ] || [ -e "usr/sbin/$applet" ] || ln -s busybox "usr/bin/$applet"
done
[ -e usr/bin/sh ] || ln -s busybox usr/bin/sh

install -m 0755 "$agent" usr/sbin/rusty-agent
mkdir -p proc sys dev run tmp var mnt root etc/openvpn
cat > etc/passwd <<'PASSWD'
root:x:0:0:root:/root:/bin/sh
nobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin
PASSWD
cat > etc/group <<'GROUP'
root:x:0:
nogroup:x:65534:
GROUP
printf 'hosts: files dns\n' > etc/nsswitch.conf
printf '127.0.0.1 localhost rusty-gw\n' > etc/hosts
: > etc/resolv.conf
echo "rusty-gw $(date -u +%Y-%m-%d)" > etc/rusty-release

cd "$out"
rm -f rootfs.erofs
mkfs.erofs -zlz4hc --all-root -T0 rootfs.erofs "$rootfs" >/dev/null
echo "Rootfs: $out/rootfs.erofs ($(du -h rootfs.erofs | cut -f1)), $(wc -l < rootfs-packages.txt) paquetes"
