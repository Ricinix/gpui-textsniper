#!/usr/bin/env bash
# Package GPUI TextSniper.app into a compressed drag-to-Applications .dmg image.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
PROFILE="${PROFILE:-release}"
APP_NAME="GPUI TextSniper"
APP_DIR="$TARGET_DIR/$APP_NAME.app"
VOL_NAME="${VOL_NAME:-$APP_NAME}"

SKIP_BUILD=0
OPEN_AFTER=0
for arg in "$@"; do
  case "$arg" in
    --skip-build) SKIP_BUILD=1 ;;
    --open) OPEN_AFTER=1 ;;
    -h|--help)
      cat <<'EOF'
Usage: bash packaging/dmg.sh [options]

Options:
  --skip-build   Package the existing target/GPUI TextSniper.app without rebuilding
  --open         Reveal/open the generated .dmg when done
  -h, --help     Show this help message

Environment variables:
  PROFILE        Cargo profile to build (default: release; set to debug for faster local builds)
  SIGN_IDENTITY  Optional Keychain code-signing identity for both .app and .dmg
  OUT_DMG        Custom output .dmg path
  VOL_NAME       Mounted DMG volume name (default: GPUI TextSniper)
EOF
      exit 0
      ;;
    *)
      echo "Unknown option: $arg" >&2
      exit 1
      ;;
  esac
done

if [[ "$SKIP_BUILD" -eq 0 ]]; then
  PROFILE="$PROFILE" bash "$ROOT/packaging/bundle.sh"
fi

if [[ ! -d "$APP_DIR" ]]; then
  echo "error: app bundle not found at $APP_DIR" >&2
  echo "Run without --skip-build or run 'bash packaging/bundle.sh' first." >&2
  exit 1
fi

VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP_DIR/Contents/Info.plist" 2>/dev/null || echo "0.1.0")"
ARCH="$(uname -m)"
OUT_DMG="${OUT_DMG:-$TARGET_DIR/GPUI-TextSniper-${VERSION}-${ARCH}.dmg}"

STAGE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/gpui-textsniper-dmg.XXXXXX")"
cleanup() {
  rm -rf "$STAGE_DIR"
}
trap cleanup EXIT

echo "==> Staging DMG contents…"
cp -R "$APP_DIR" "$STAGE_DIR/$APP_NAME.app"
ln -s /Applications "$STAGE_DIR/Applications"

# Compute an explicit volume size with headroom so hdiutil's auto-sizing does not
# fail with ENOSPC on macOS APFS/HFS+ temporary images. Unused space compresses away
# in UDZO.
STAGE_KB="$(du -sk "$STAGE_DIR" | awk '{print $1}')"
DMG_SIZE_MB="$(( (STAGE_KB / 1024) + 32 ))"

mkdir -p "$(dirname "$OUT_DMG")"
rm -f "$OUT_DMG"

echo "==> Creating $OUT_DMG (${DMG_SIZE_MB}m volume)"
hdiutil create \
  -volname "$VOL_NAME" \
  -srcfolder "$STAGE_DIR" \
  -fs HFS+ \
  -size "${DMG_SIZE_MB}m" \
  -ov \
  -format UDZO \
  -imagekey zlib-level=9 \
  "$OUT_DMG"

if [[ -n "${SIGN_IDENTITY:-}" ]]; then
  echo "==> Signing DMG with identity: $SIGN_IDENTITY"
  codesign --force --sign "$SIGN_IDENTITY" "$OUT_DMG"
fi

SIZE="$(du -h "$OUT_DMG" | awk '{print $1}')"
SHA256="$(shasum -a 256 "$OUT_DMG" | awk '{print $1}')"
echo "==> Done: $OUT_DMG ($SIZE)"
echo "SHA-256: $SHA256"

if [[ "$OPEN_AFTER" -eq 1 ]]; then
  open -R "$OUT_DMG"
fi
