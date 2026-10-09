#!/bin/bash
# Builds dist/Glance-<version>-x86_64.AppImage. Needs appimagetool in PATH or downloads it.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="$(grep -m1 '^version' "$ROOT/Cargo.toml" | cut -d'"' -f2)"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
cd "$ROOT"
cargo build --release -p glance-app
APPDIR="$(mktemp -d)/Glance.AppDir"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/256x256/apps"
install -m755 "$TARGET_DIR/release/glance" "$APPDIR/usr/bin/glance"
install -m644 packaging/linux/glance.desktop "$APPDIR/usr/share/applications/glance.desktop"
install -m644 packaging/linux/glance.desktop "$APPDIR/glance.desktop"
install -m644 packaging/icons/glance-256.png "$APPDIR/usr/share/icons/hicolor/256x256/apps/glance.png"
install -m644 packaging/icons/glance-256.png "$APPDIR/glance.png"
cat > "$APPDIR/AppRun" <<'RUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/glance" "$@"
RUN
chmod +x "$APPDIR/AppRun"
TOOL="$(command -v appimagetool || true)"
if [ -z "$TOOL" ]; then
  TOOL="$(dirname "$APPDIR")/appimagetool"
  curl -fsSL -o "$TOOL" https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
  chmod +x "$TOOL"
fi
mkdir -p dist
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" "$APPDIR" "dist/Glance-$VERSION-x86_64.AppImage"
ls -la dist
