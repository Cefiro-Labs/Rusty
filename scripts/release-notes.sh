#!/bin/sh
# Generate Markdown release notes for a Rusty macOS release.
# Usage: scripts/release-notes.sh [TAG]
# Optional env vars:
#   DMG_PATH   path to the .dmg (default: dist/Rusty-<version>-<arch>.dmg if present)
#   NOTARIZED  "true" if notarized by Apple, otherwise ad-hoc note is shown
#   PREV_TAG   override previous v* tag for the changelog range
#   REPO       GitHub owner/repo for compare link (default: from git remote origin)
set -eu
cd "$(dirname "$0")/.."

CARGO_VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
TAG="${1:-v${CARGO_VERSION}}"
VERSION="${TAG#v}"
ARCH="${APP_ARCH:-$(uname -m)}"
DMG_PATH="${DMG_PATH:-dist/Rusty-${VERSION}-${ARCH}.dmg}"
NOTARIZED="${NOTARIZED:-false}"
if [ -z "${REPO:-}" ]; then
  REPO=$(git remote get-url origin 2>/dev/null | sed -E 's#^.*github\.com[:/]([^/]+/[^/.]+)(\.git)?$#\1#' || true)
fi
VM_VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' vm/Cargo.toml | head -1)

if [ -z "${PREV_TAG:-}" ]; then
  PREV_TAG=$(git tag --list 'v[0-9]*' --sort=-v:refname | grep -Fxv "$TAG" | head -1 || true)
fi

cat <<EOF
## Rusty ${TAG}
EOF

CUSTOM_NOTES="docs/releases/${TAG}.md"
if [ -f "$CUSTOM_NOTES" ]; then
  echo ""
  cat "$CUSTOM_NOTES"
fi

cat <<EOF

### Descarga e instalación (macOS)

1. Descarga **\`$(basename "$DMG_PATH")\`** desde la sección **Assets** de esta release y ábrelo.
2. Arrastra **Rusty.app** a **Aplicaciones**.

> **Requisitos:** macOS 13 o posterior (Apple Silicon para los gateways VPN en micro-VM).
EOF

if [ "$NOTARIZED" = "true" ]; then
  cat <<'EOF'
> **Firma:** Firmada y notarizada con Apple Developer ID.
EOF
else
  cat <<'EOF'
> **Firma ad-hoc:** Esta compilación no está notarizada por Apple. Si macOS bloquea la apertura la primera vez, ejecuta:
> ```sh
> xattr -dr com.apple.quarantine /Applications/Rusty.app
> ```
EOF
fi

if [ -f "${DMG_PATH}.sha256" ]; then
  SHA_LINE=$(cat "${DMG_PATH}.sha256")
  cat <<EOF

### Verificación (SHA-256)

\`\`\`
${SHA_LINE}
\`\`\`
EOF
elif [ -f "$DMG_PATH" ]; then
  SHA_LINE=$(cd "$(dirname "$DMG_PATH")" && shasum -a 256 "$(basename "$DMG_PATH")")
  cat <<EOF

### Verificación (SHA-256)

\`\`\`
${SHA_LINE}
\`\`\`
EOF
fi

if [ -n "$VM_VERSION" ]; then
  cat <<EOF

- **Micro-VM de gateways incluida en la app:** \`v${VM_VERSION}\` (con \`gvproxy\`, lista para usar sin descargas adicionales)
EOF
fi

if [ ! -f "$CUSTOM_NOTES" ]; then
  echo ""
  echo "### Cambios"
  echo ""

  if [ -n "$PREV_TAG" ]; then
    CHANGES=$(git log "${PREV_TAG}..HEAD" --no-merges --pretty=format:'- %s (%h)')
    if [ -n "$CHANGES" ]; then
      printf '%s\n' "$CHANGES"
    else
      echo "- Sin cambios de código desde \`${PREV_TAG}\`."
    fi
    if [ -n "$REPO" ]; then
      echo ""
      echo "**Comparación completa:** https://github.com/${REPO}/compare/${PREV_TAG}...${TAG}"
    fi
  else
    TOTAL=$(git rev-list --count --no-merges HEAD)
    git log -n 40 --no-merges --pretty=format:'- %s (%h)'
    echo ""
    if [ "$TOTAL" -gt 40 ]; then
      echo ""
      echo "_Mostrando los últimos 40 commits de ${TOTAL} en esta primera release._"
    fi
  fi
fi
