#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

if [[ -z "${VERSION:-}" ]]; then
  VERSION="$(awk -F'"' '/^version[[:space:]]*=/ { print $2; exit }' Cargo.toml)"
fi
if [[ -z "$VERSION" ]]; then
  echo "error: could not determine VERSION from Cargo.toml" >&2
  exit 1
fi

TARGET="${TARGET:-}"
OUT_DIR="${OUT_DIR:-dist}"
BUILD_ARGS=(--release)
if [[ -n "$TARGET" ]]; then
  BUILD_ARGS+=(--target "$TARGET")
  BIN="target/$TARGET/release/wyazi"
  case "$TARGET" in
    aarch64-*) ARCH_LABEL="arm64" ;;
    x86_64-*) ARCH_LABEL="x86_64" ;;
    *) ARCH_LABEL="${TARGET%%-*}" ;;
  esac
else
  BIN="target/release/wyazi"
  ARCH_LABEL="$(uname -m)"
fi

echo "==> Building wyazi $VERSION ($ARCH_LABEL)"
cargo build "${BUILD_ARGS[@]}"

mkdir -p "$OUT_DIR"
APP_DIR="$OUT_DIR/wyazi.app"
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS"
cp "$BIN" "$APP_DIR/Contents/MacOS/wyazi"
chmod +x "$APP_DIR/Contents/MacOS/wyazi"

cat > "$APP_DIR/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>wyazi</string>
  <key>CFBundleDisplayName</key>
  <string>wyazi</string>
  <key>CFBundleExecutable</key>
  <string>wyazi</string>
  <key>CFBundleIdentifier</key>
  <string>io.github.geekheitian.wyazi</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key>
  <string>12.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
EOF

echo "==> Ad-hoc signing $APP_DIR"
codesign --force --deep --sign - "$APP_DIR"

ZIP_PATH="$OUT_DIR/wyazi-v${VERSION}-${ARCH_LABEL}.zip"
DMG_PATH="$OUT_DIR/wyazi-v${VERSION}-${ARCH_LABEL}.dmg"
rm -f "$ZIP_PATH" "$DMG_PATH"

echo "==> Creating zip $ZIP_PATH"
ditto -c -k --sequesterRsrc --keepParent "$APP_DIR" "$ZIP_PATH"

STAGING="$(mktemp -d)"
trap 'rm -rf "$STAGING"' EXIT
cp -R "$APP_DIR" "$STAGING/wyazi.app"
ln -s /Applications "$STAGING/Applications"

echo "==> Creating dmg $DMG_PATH"
hdiutil create -volname "wyazi" -srcfolder "$STAGING" -ov -format UDZO "$DMG_PATH"

echo "==> Artifacts"
printf 'app: %s\n' "$APP_DIR"
printf 'zip: %s\n' "$ZIP_PATH"
printf 'dmg: %s\n' "$DMG_PATH"
shasum -a 256 "$ZIP_PATH" "$DMG_PATH"
