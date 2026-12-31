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

DAEMON_BIN="$APP_PATH/Contents/Resources/netsplit-service"
if [ ! -f "$DAEMON_BIN" ]; then
  echo "Error: Daemon binary not found at $DAEMON_BIN"
  ls -la "$APP_PATH/Contents/Resources" || true
  exit 1
fi
chmod 0755 "$DAEMON_BIN"

mkdir -p "$OUT_DIR"
mkdir -p "$STAGE_DIR/root/Applications"
mkdir -p "$STAGE_DIR/root/Library/Application Support/NetSplit"
mkdir -p "$STAGE_DIR/scripts"

cp -R "$APP_PATH" "$STAGE_DIR/root/Applications/NetSplit.app"
cp packaging/macos/com.netsplit.daemon.plist "$STAGE_DIR/root/Library/Application Support/NetSplit/com.netsplit.daemon.plist"
cp packaging/macos/uninstall.sh "$STAGE_DIR/root/Library/Application Support/NetSplit/uninstall.sh"
chmod 0755 "$STAGE_DIR/root/Library/Application Support/NetSplit/uninstall.sh"

cp packaging/macos/scripts/preinstall "$STAGE_DIR/scripts/preinstall"
cp packaging/macos/scripts/postinstall "$STAGE_DIR/scripts/postinstall"
chmod 0755 "$STAGE_DIR/scripts/preinstall" "$STAGE_DIR/scripts/postinstall"

pkgbuild --analyze --root "$STAGE_DIR/root" "$STAGE_DIR/components.plist"
/usr/libexec/PlistBuddy -c "Set :0:BundleIsRelocatable false" "$STAGE_DIR/components.plist" 2>/dev/null || true

PKG_OUT="$OUT_DIR/NetSplit_${VERSION}_macos_${ARCH}.pkg"

pkgbuild \
  --root "$STAGE_DIR/root" \
  --component-plist "$STAGE_DIR/components.plist" \
  --install-location / \
  --scripts "$STAGE_DIR/scripts" \
  --identifier com.netsplit.desktop \
  --version "$VERSION" \
  "$STAGE_DIR/NetSplit-component.pkg"

PAYLOAD_LIST="$(pkgutil --payload-files "$STAGE_DIR/NetSplit-component.pkg")"
echo "Verifying .pkg payload contents..."
for expected in "NetSplit.app" "netsplit-service" "com.netsplit.daemon.plist" "uninstall.sh"; do
  if ! printf '%s\n' "$PAYLOAD_LIST" | grep -q "$expected"; then
    echo "Error: Missing expected payload entry: $expected"
    exit 1
  fi
done

cat > "$STAGE_DIR/distribution.xml" <<EOF
<?xml version="1.0" encoding="utf-8"?>
<installer-gui-script minSpecVersion="2">
  <title>NetSplit ${VERSION}</title>
  <options customize="never" require-scripts="false"/>
  <domains enable_localSystem="true"/>
  <choices-outline>
    <line choice="default">
      <line choice="com.netsplit.desktop"/>
    </line>
  </choices-outline>
  <choice id="default"/>
  <choice id="com.netsplit.desktop" visible="false">
    <pkg-ref id="com.netsplit.desktop"/>
  </choice>
  <pkg-ref id="com.netsplit.desktop" version="${VERSION}">NetSplit-component.pkg</pkg-ref>
</installer-gui-script>
EOF

productbuild \
  --distribution "$STAGE_DIR/distribution.xml" \
  --package-path "$STAGE_DIR" \
  "$PKG_OUT"

echo "Built macOS installer: $PKG_OUT"
ls -lh "$PKG_OUT"
