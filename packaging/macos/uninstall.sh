#!/bin/bash
set -euo pipefail

if [ "$(id -u)" -ne 0 ]; then
  echo "请使用 sudo 运行卸载脚本：sudo bash uninstall.sh"
  exit 1
fi

SUPPORT_DIR="/Library/Application Support/NetSplit"
PLIST_DEST="/Library/LaunchDaemons/com.netsplit.daemon.plist"

if [ -x "$SUPPORT_DIR/netsplit-service" ]; then
  echo "卸载前正在安全回滚临时路由与网络服务顺序..."
  "$SUPPORT_DIR/netsplit-service" --disable-and-exit || true
fi

launchctl bootout system/com.netsplit.daemon 2>/dev/null || true
rm -f "$PLIST_DEST"
rm -f "$SUPPORT_DIR/netsplit-service"
rm -f /var/run/netsplit.sock /var/run/netsplit.lock
rm -rf /Applications/NetSplit.app

echo "NetSplit 已安全卸载。如需同时清理配置文件，可手动删除 \"$SUPPORT_DIR\"。"
