#!/usr/bin/env bash
# Downloads gvproxy (gvisor-tap-vsock, Apache-2.0) for macOS into vm/out,
# checking its SHA-256. rusty-vmm also finds the one installed with podman.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=${OUT:-$here/../out}
version=${GVPROXY_VERSION:-v0.8.7}
sha256=${GVPROXY_SHA256:-}
mkdir -p "$out"
url="https://github.com/containers/gvisor-tap-vsock/releases/download/$version/gvproxy-darwin"
curl -fL --proto '=https' -o "$out/gvproxy.part" "$url"
got=$(shasum -a 256 "$out/gvproxy.part" | cut -d' ' -f1)
if [ -n "$sha256" ] && [ "$got" != "$sha256" ]; then
    rm -f "$out/gvproxy.part"
    echo "SHA-256 incorrecto para gvproxy $version: $got (esperaba $sha256)" >&2
    exit 1
fi
chmod +x "$out/gvproxy.part"
mv "$out/gvproxy.part" "$out/gvproxy"
echo "gvproxy $version en $out/gvproxy (sha256 $got)"
