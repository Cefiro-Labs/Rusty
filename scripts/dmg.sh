#!/bin/sh
# Build dist/Cefiro-Terminal-<version>-<arch>.dmg and its .sha256 checksum.
# Usage: scripts/dmg.sh
# Optional env vars:
#   SIGN_IDENTITY     codesign identity (default: "-" for ad-hoc)
#   APP_VERSION       override version (default: Cargo.toml)
#   SKIP_BUNDLE=1     reuse existing dist/Cefiro Terminal.app
#   SKIP_BUILD=1      forwarded to scripts/bundle.sh
#   VM_IMAGE_DIR      forwarded to scripts/bundle.sh (default: vm/out if present)
#   REQUIRE_VM_IMAGE=1 forwarded to scripts/bundle.sh
set -eu
cd "$(dirname "$0")/.."

VERSION="${APP_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}"
ARCH="${APP_ARCH:-$(uname -m)}"
SIGN_IDENTITY="${SIGN_IDENTITY:--}"
APP="dist/Cefiro Terminal.app"
DMG_NAME="Cefiro-Terminal-${VERSION}-${ARCH}.dmg"
DMG="dist/${DMG_NAME}"

if [ "${SKIP_BUNDLE:-0}" != "1" ] || [ ! -d "$APP" ]; then
  APP_VERSION="$VERSION" SIGN_IDENTITY="$SIGN_IDENTITY" scripts/bundle.sh
fi

STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT

ditto "$APP" "$STAGE/Cefiro Terminal.app"
ln -s /Applications "$STAGE/Applications"

rm -f "$DMG" "${DMG}.sha256"
hdiutil create \
  -volname "Cefiro Terminal $VERSION" \
  -srcfolder "$STAGE" \
  -ov \
  -format UDZO \
  -imagekey zlib-level=9 \
  "$DMG" >/dev/null

if [ "$SIGN_IDENTITY" != "-" ]; then
  codesign --force --sign "$SIGN_IDENTITY" --timestamp "$DMG"
  codesign --verify --verbose=2 "$DMG"
fi

(cd dist && shasum -a 256 "$DMG_NAME" > "${DMG_NAME}.sha256")

echo "Listo: $DMG"
cat "${DMG}.sha256"
