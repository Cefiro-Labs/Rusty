#!/bin/sh
# Build dist/Rusty.app (release).
# Usage: scripts/bundle.sh
# Optional env vars:
#   SIGN_IDENTITY     codesign identity (default: "-" for ad-hoc)
#   APP_VERSION       override version written to Info.plist (default: Cargo.toml)
#   SKIP_BUILD=1      reuse existing target/release/rusty
#   VM_IMAGE_DIR      directory containing Image, rootfs.erofs (and optionally gvproxy)
#                     defaults to vm/out if present
#   REQUIRE_VM_IMAGE=1 fail if Image or rootfs.erofs are not found in VM_IMAGE_DIR
set -eu
cd "$(dirname "$0")/.."

if [ "${SKIP_BUILD:-0}" != "1" ]; then
  cargo build --release
fi

VERSION="${APP_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}"
SIGN_IDENTITY="${SIGN_IDENTITY:--}"
APP=dist/Rusty.app

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/rusty "$APP/Contents/MacOS/rusty"
cp assets/Rusty.icns "$APP/Contents/Resources/Rusty.icns"

VM_DIR="${VM_IMAGE_DIR:-vm/out}"
BUNDLED_VM=0
BUNDLED_GVPROXY=0
if [ -f "$VM_DIR/Image" ] && [ -f "$VM_DIR/rootfs.erofs" ]; then
  mkdir -p "$APP/Contents/Resources/vm"
  cp "$VM_DIR/Image" "$APP/Contents/Resources/vm/Image"
  cp "$VM_DIR/rootfs.erofs" "$APP/Contents/Resources/vm/rootfs.erofs"
  BUNDLED_VM=1
elif [ "${REQUIRE_VM_IMAGE:-0}" = "1" ]; then
  echo "Error: falta Image o rootfs.erofs en $VM_DIR (REQUIRE_VM_IMAGE=1)" >&2
  exit 1
fi

GVPROXY_SRC="${GVPROXY_BIN:-$VM_DIR/gvproxy}"
if [ -f "$GVPROXY_SRC" ]; then
  cp "$GVPROXY_SRC" "$APP/Contents/MacOS/gvproxy"
  chmod +x "$APP/Contents/MacOS/gvproxy"
  BUNDLED_GVPROXY=1
fi
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Rusty</string>
  <key>CFBundleDisplayName</key><string>Rusty</string>
  <key>CFBundleIdentifier</key><string>dev.rusty.terminal</string>
  <key>CFBundleExecutable</key><string>rusty</string>
  <key>CFBundleIconFile</key><string>Rusty</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict>
</plist>
PLIST

# The gateway micro-VM (rusty --vmd) needs the virtualization entitlement.
ENT=$(mktemp)
trap 'rm -f "$ENT"' EXIT
cat > "$ENT" <<ENTITLEMENTS
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>com.apple.security.virtualization</key><true/>
</dict>
</plist>
ENTITLEMENTS

xattr -cr "$APP" 2>/dev/null || true

if [ "$SIGN_IDENTITY" = "-" ]; then
  if [ "$BUNDLED_GVPROXY" = "1" ]; then
    codesign --force --sign - "$APP/Contents/MacOS/gvproxy"
  fi
  codesign --force --sign - --entitlements "$ENT" "$APP/Contents/MacOS/rusty"
  codesign --force --sign - --entitlements "$ENT" "$APP"
else
  if [ "$BUNDLED_GVPROXY" = "1" ]; then
    codesign --force --sign "$SIGN_IDENTITY" --options runtime --timestamp "$APP/Contents/MacOS/gvproxy"
  fi
  codesign --force --sign "$SIGN_IDENTITY" --options runtime --timestamp --entitlements "$ENT" "$APP/Contents/MacOS/rusty"
  codesign --force --sign "$SIGN_IDENTITY" --options runtime --timestamp --entitlements "$ENT" "$APP"
fi

codesign --verify --deep --strict "$APP"
codesign -d --entitlements - --xml "$APP" 2>/dev/null | grep -q com.apple.security.virtualization || {
  echo "Error: $APP no quedó firmada con com.apple.security.virtualization" >&2
  exit 1
}
echo "Listo: $APP (v$VERSION, firma: $SIGN_IDENTITY, vm incluida: $BUNDLED_VM, gvproxy: $BUNDLED_GVPROXY)"
