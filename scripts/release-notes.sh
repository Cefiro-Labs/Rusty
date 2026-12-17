#!/bin/sh
# Generate Markdown release notes for a Cefiro Terminal macOS release.
# Usage: scripts/release-notes.sh [TAG]
# Optional env vars:
#   DMG_PATH   path to the .dmg (default: dist/Cefiro-Terminal-<version>-<arch>.dmg if present)
#   NOTARIZED  "true" if notarized by Apple, otherwise ad-hoc note is shown
#   PREV_TAG   override previous v* tag for the changelog range
#   REPO       GitHub owner/repo for compare link (default: from git remote origin)
set -eu
cd "$(dirname "$0")/.."

CARGO_VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
TAG="${1:-v${CARGO_VERSION}}"
VERSION="${TAG#v}"
ARCH="${APP_ARCH:-$(uname -m)}"
DMG_PATH="${DMG_PATH:-dist/Cefiro-Terminal-${VERSION}-${ARCH}.dmg}"
NOTARIZED="${NOTARIZED:-false}"
if [ -z "${REPO:-}" ]; then
  REPO=$(git remote get-url origin 2>/dev/null | sed -E 's#^.*github\.com[:/]([^/]+/[^/.]+)(\.git)?$#\1#' || true)
fi
VM_VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' vm/Cargo.toml | head -1)

if [ -z "${PREV_TAG:-}" ]; then
  PREV_TAG=$(git tag --list 'v[0-9]*' --sort=-v:refname | grep -Fxv "$TAG" | head -1 || true)
fi

cat <<EOF
## Cefiro Terminal ${TAG}
EOF

CUSTOM_NOTES="docs/releases/${TAG}.md"
if [ -f "$CUSTOM_NOTES" ]; then
  echo ""
  cat "$CUSTOM_NOTES"
fi

cat <<EOF

### Download and install (macOS)

1. Download **\`$(basename "$DMG_PATH")\`** from the **Assets** section of this release and open it.
2. Drag **Cefiro Terminal.app** to **Applications**.

> **Requirements:** macOS 13 or later (Apple Silicon for the VPN gateways in a micro-VM).
EOF

if [ "$NOTARIZED" = "true" ]; then
  cat <<'EOF'
> **Signature:** Signed and notarized with Apple Developer ID.
EOF
else
  cat <<'EOF'
> **Not notarized by Apple.** Check the file's origin and its SHA-256 checksum before opening it.
EOF
fi

if [ -f "${DMG_PATH}.sha256" ]; then
  SHA_LINE=$(cat "${DMG_PATH}.sha256")
  cat <<EOF

### Verification (SHA-256)

\`\`\`
${SHA_LINE}
\`\`\`
EOF
elif [ -f "$DMG_PATH" ]; then
  SHA_LINE=$(cd "$(dirname "$DMG_PATH")" && shasum -a 256 "$(basename "$DMG_PATH")")
  cat <<EOF

### Verification (SHA-256)

\`\`\`
${SHA_LINE}
\`\`\`
EOF
fi

if [ -n "$VM_VERSION" ]; then
  cat <<EOF

- **Gateway micro-VM included in the app:** \`v${VM_VERSION}\` (with \`gvproxy\`, ready to use with no extra downloads)
EOF
fi

if [ ! -f "$CUSTOM_NOTES" ]; then
  echo ""
  echo "### Changes"
  echo ""

  if [ -n "$PREV_TAG" ]; then
    CHANGES=$(git log "${PREV_TAG}..HEAD" --no-merges --pretty=format:'- %s (%h)')
    if [ -n "$CHANGES" ]; then
      printf '%s\n' "$CHANGES"
    else
      echo "- No code changes since \`${PREV_TAG}\`."
    fi
    if [ -n "$REPO" ]; then
      echo ""
      echo "**Full comparison:** https://github.com/${REPO}/compare/${PREV_TAG}...${TAG}"
    fi
  else
    TOTAL=$(git rev-list --count --no-merges HEAD)
    git log -n 40 --no-merges --pretty=format:'- %s (%h)'
    echo ""
    if [ "$TOTAL" -gt 40 ]; then
      echo ""
      echo "_Showing the last 40 of ${TOTAL} commits in this first release._"
    fi
  fi
fi
