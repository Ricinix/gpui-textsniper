#!/usr/bin/env bash
# Build a proper .app bundle for GPUI TextSniper.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
PROFILE="${PROFILE:-release}"
BIN_NAME="gpui-textsniper"
APP_NAME="GPUI TextSniper"
APP_DIR="$TARGET_DIR/$APP_NAME.app"
CONTENTS="$APP_DIR/Contents"
MACOS_DIR="$CONTENTS/MacOS"
RESOURCES_DIR="$CONTENTS/Resources"

echo "==> Building ($PROFILE)…"
if [[ "$PROFILE" == "release" ]]; then
  cargo build --release
  BIN="$TARGET_DIR/release/$BIN_NAME"
else
  cargo build
  BIN="$TARGET_DIR/debug/$BIN_NAME"
fi

echo "==> Assembling $APP_DIR"
rm -rf "$APP_DIR"
mkdir -p "$MACOS_DIR" "$RESOURCES_DIR"
cp "$BIN" "$MACOS_DIR/$BIN_NAME"
chmod +x "$MACOS_DIR/$BIN_NAME"
cp "$ROOT/packaging/Info.plist" "$CONTENTS/Info.plist"

# Optional icon
if [[ -f "$ROOT/packaging/AppIcon.icns" ]]; then
  cp "$ROOT/packaging/AppIcon.icns" "$RESOURCES_DIR/AppIcon.icns"
  /usr/libexec/PlistBuddy -c "Add :CFBundleIconFile string AppIcon" "$CONTENTS/Info.plist" 2>/dev/null \
    || /usr/libexec/PlistBuddy -c "Set :CFBundleIconFile AppIcon" "$CONTENTS/Info.plist"
fi

# Sign the assembled bundle so the signature uses its CFBundleIdentifier.
# Ad hoc signing still ties the designated requirement to this build's hash.
echo "==> Signing with identity: ${SIGN_IDENTITY:-ad hoc}"
codesign --force --sign "${SIGN_IDENTITY:--}" "$APP_DIR"
codesign --verify --strict "$APP_DIR"

echo "==> Done: $APP_DIR"
echo "Open with: open \"$APP_DIR\""

if [[ "${1:-}" == "--open" ]]; then
  open "$APP_DIR"
fi
