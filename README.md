# NetSplit · 网络出口分流工具

轻量、开源的 **Windows & macOS** 物理网络出口分流工具。打开即可勾选一个或多个物理网卡 / Wi-Fi 作为指定流量出口，为其分别设置单独 IP 或网段，其余流量自动按 **物理有线 > Wi-Fi** 优先级走其他出口，并在网线拔插时自动切换。

> 严格克制边界：仅管理 IPv4 临时路由与物理出口优先级，**绝不修改**虚拟网卡、VPN、TUN/TAP、系统代理、DNS 或 IPv6。

## 核心特性

- **多物理出口勾选**：自动识别并彻底排除虚拟网卡与 VPN 接口（Hyper-V、VMware、VirtualBox、Wintun、WireGuard、TAP、TUN、Tailscale、ZeroTier、蓝牙等），仅展示真实物理有线网卡与 Wi-Fi。
- **跨网卡 IP / 网段冲突拦截**：前端实时检测 + 后台核心强校验，禁止在不同指定出口上配置重复或重叠的 IP / CIDR。
- **其余流量优先级与断线自动切换**：未勾选的物理出口自动组成默认出口链（物理有线优先、Wi-Fi 备选）。主有线网线断开后自动切换到 Wi-Fi，重插后自动切回有线。
- **单独 IP 与网段分离输入**：4 格分段 IPv4 输入框（自动跳格、支持粘贴完整 IP），网段支持掩码下拉选择、主机位自动归零并实时预览地址范围。
- **安装即授权，日常零弹窗**：Windows 采用本地服务（`NetSplitService` + ACL 命名管道），macOS 采用 `LaunchDaemon`（`/var/run/netsplit.sock`），卸载前自动回滚路由与网卡优先级。
- **开机自启 & 开机自动分流**：后台服务在开机后自动等待网卡就绪并应用分流；同一启动周期已生效时自动跳过。
- **规则导入导出 & 路由诊断**：支持跨平台规则 JSON 导入/导出、一键测试目标实际出口网卡与 TCP 连通性、导出脱敏诊断报告。

## 下载与安装

前往 [GitHub Releases](https://github.com/zhouwei-1019/netsplit/releases) 下载对应平台的安装包：

### Windows
- 下载 `NetSplit_<version>_x64-setup.exe` 并运行（安装时授权一次 UAC，自动注册并启动 `NetSplitService`）。
- 卸载：在「设置 → 应用」中卸载，卸载前会自动执行 `--disable-and-exit` 安全回滚临时路由与跃点数。
- 若未签名触发 SmartScreen 提示，点击「更多信息 → 仍要运行」。

### macOS（Apple Silicon & Intel 通用包）
- 下载 `NetSplit_<version>_macos_universal.pkg` 并安装（安装时输入一次管理员密码，自动注册并启动 `LaunchDaemon`）。
- 若未签名公证被 Gatekeeper 拦截，可右键「打开」，或执行：
  ```bash
  sudo xattr -rd com.apple.quarantine /Applications/NetSplit.app
  ```
- 卸载：运行自带的安全卸载脚本（会先恢复原始网络服务顺序并清理临时路由）：
  ```bash
  sudo bash "/Library/Application Support/NetSplit/uninstall.sh"
  ```

## 架构概览

```text
netsplit/
├── crates/
│   ├── split-core/       # 跨平台核心：校验、重叠检测、三层优先级规划、状态机与单测
│   ├── split-ipc/        # 白名单 RPC 协议（Windows Named Pipe / Unix Domain Socket）
│   ├── split-os-win/     # Windows 原生 Win32 IP Helper API 引擎与内核监听
│   └── split-os-mac/     # macOS 原生 BSD 路由、Service Order 与 scutil 监听
├── apps/
│   ├── daemon/           # 特权后台服务（Windows Service / macOS LaunchDaemon）
│   └── desktop/src-tauri # Tauri v2 桌面端 + 四态系统托盘 + 系统通知
├── src/                  # React + TypeScript + Tailwind CSS 前端
└── packaging/
    ├── windows/          # NSIS 安装/卸载钩子与独立服务脚本
    └── macos/            # LaunchDaemon plist、.pkg 构建与安全卸载脚本
```

## 本地构建

环境要求：Node.js 20+、Rust stable（Windows 需 VS Build Tools / C++；macOS 需 Xcode Command Line Tools）。

```bash
npm install
npm run build
cargo test --workspace
```

打包 Windows 安装包：
```powershell
cargo build --release -p netsplit-daemon
Copy-Item target\release\netsplit-service.exe apps\desktop\src-tauri\resources\netsplit-service.exe -Force
npx tauri build --bundles nsis --config apps\desktop\src-tauri\tauri.conf.json --config apps\desktop\src-tauri\tauri.windows.conf.json
```

打包 macOS 通用 `.pkg` 安装包：
```bash
cargo build --release -p netsplit-daemon --target aarch64-apple-darwin
cargo build --release -p netsplit-daemon --target x86_64-apple-darwin
lipo -create \
  target/aarch64-apple-darwin/release/netsplit-service \
  target/x86_64-apple-darwin/release/netsplit-service \
  -output apps/desktop/src-tauri/resources/netsplit-service
npx tauri build --target universal-apple-darwin --bundles app \
  --config apps/desktop/src-tauri/tauri.conf.json \
  --config apps/desktop/src-tauri/tauri.macos.conf.json
./packaging/macos/build-pkg.sh 0.2.0 universal
```

## 开源协议

基于 [MIT License](LICENSE) 开源。
