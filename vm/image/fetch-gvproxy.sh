#!/usr/bin/env bash
# Downloads gvproxy (gvisor-tap-vsock, Apache-2.0) for macOS into vm/out,
# checking its SHA-256. cefiro-terminal-vmm also finds the one installed with podman.
# scripts/bundle.sh writes the notices of the Go modules it links
# (scripts/go-licenses.py), so a new version needs no license bookkeeping here.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=${OUT:-$here/../out}
version=${GVPROXY_VERSION:-v0.8.9}
sha256=${GVPROXY_SHA256:-c6f7b4bc7f21bf810b5cf54e04d979b014c5d96472a03a9e97fe62a00940067c}
if [ -z "$sha256" ]; then
    echo "Define GVPROXY_SHA256 para verificar la descarga de gvproxy" >&2
    exit 1
fi
mkdir -p "$out"
url="https://github.com/containers/gvisor-tap-vsock/releases/download/$version/gvproxy-darwin"
curl -fL --proto '=https' --proto-redir '=https' -o "$out/gvproxy.part" "$url"
got=$(shasum -a 256 "$out/gvproxy.part" | cut -d' ' -f1)
if [ "$got" != "$sha256" ]; then
    rm -f "$out/gvproxy.part"
    echo "SHA-256 incorrecto para gvproxy $version: $got (esperaba $sha256)" >&2
    exit 1
fi
chmod +x "$out/gvproxy.part"
mv "$out/gvproxy.part" "$out/gvproxy"
echo "gvproxy $version en $out/gvproxy (sha256 $got)"
