#!/bin/bash
set -euo pipefail

VERSION="${1:-0.2.0}"
ARCH="${2:-universal}"
APP_PATH="${3:-target/universal-apple-darwin/release/bundle/macos/NetSplit.app}"
OUT_DIR="target/release/bundle/pkg"
STAGE_DIR="$(mktemp -d)"

trap 'rm -rf "$STAGE_DIR"' EXIT

if [ ! -d "$APP_PATH" ]; then
  echo "Error: App bundle not found at $APP_PATH"
  exit 1
fi

mkdir -p "$OUT_DIR"
mkdir -p "$STAGE_DIR/Applications"
mkdir -p "$STAGE_DIR/Library/Application Support/NetSplit"
mkdir -p "$STAGE_DIR/scripts"

cp -R "$APP_PATH" "$STAGE_DIR/Applications/NetSplit.app"
cp packaging/macos/com.netsplit.daemon.plist "$STAGE_DIR/Library/Application Support/NetSplit/com.netsplit.daemon.plist"
cp packaging/macos/uninstall.sh "$STAGE_DIR/Library/Application Support/NetSplit/uninstall.sh"
chmod 0755 "$STAGE_DIR/Library/Application Support/NetSplit/uninstall.sh"

cp packaging/macos/scripts/preinstall "$STAGE_DIR/scripts/preinstall"
cp packaging/macos/scripts/postinstall "$STAGE_DIR/scripts/postinstall"
chmod 0755 "$STAGE_DIR/scripts/preinstall" "$STAGE_DIR/scripts/postinstall"

PKG_OUT="$OUT_DIR/NetSplit_${VERSION}_macos_${ARCH}.pkg"

pkgbuild \
  --root "$STAGE_DIR/Applications" \
  --install-location /Applications \
  --scripts "$STAGE_DIR/scripts" \
  --identifier com.netsplit.desktop \
  --version "$VERSION" \
  "$STAGE_DIR/app.pkg"

pkgbuild \
  --root "$STAGE_DIR/Library" \
  --install-location /Library \
  --identifier com.netsplit.daemon.support \
  --version "$VERSION" \
  "$STAGE_DIR/support.pkg"

cat > "$STAGE_DIR/distribution.xml" <<EOF
<?xml version="1.0" encoding="utf-8"?>
<installer-gui-script minSpecVersion="2">
  <title>NetSplit ${VERSION}</title>
  <options customize="never" require-scripts="false"/>
  <choices-outline>
    <line choice="default">
      <line choice="com.netsplit.desktop"/>
      <line choice="com.netsplit.daemon.support"/>
    </line>
  </choices-outline>
  <choice id="default"/>
  <choice id="com.netsplit.desktop" visible="false">
    <pkg-ref id="com.netsplit.desktop"/>
  </choice>
  <choice id="com.netsplit.daemon.support" visible="false">
    <pkg-ref id="com.netsplit.daemon.support"/>
  </choice>
  <pkg-ref id="com.netsplit.desktop" version="${VERSION}">app.pkg</pkg-ref>
  <pkg-ref id="com.netsplit.daemon.support" version="${VERSION}">support.pkg</pkg-ref>
</installer-gui-script>
EOF

productbuild \
  --distribution "$STAGE_DIR/distribution.xml" \
  --package-path "$STAGE_DIR" \
  "$PKG_OUT"

echo "Built macOS installer: $PKG_OUT"
ls -lh "$PKG_OUT"
