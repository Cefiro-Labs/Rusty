#!/bin/sh
# Build dist/Rusty.app (release). Usage: scripts/bundle.sh
set -e
cd "$(dirname "$0")/.."
cargo build --release
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
APP=dist/Rusty.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/rusty "$APP/Contents/MacOS/rusty"
cp assets/Rusty.icns "$APP/Contents/Resources/Rusty.icns"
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
  <key>LSMinimumSystemVersion</key><string>12.0</string>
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
codesign --force --sign - --entitlements "$ENT" "$APP/Contents/MacOS/rusty"
codesign --force --sign - --entitlements "$ENT" "$APP"
codesign -d --entitlements - --xml "$APP" 2>/dev/null | grep -q com.apple.security.virtualization || {
  echo "Error: $APP no quedó firmada con com.apple.security.virtualization" >&2
  exit 1
}
echo "Listo: $APP"
