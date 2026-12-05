<div align="center">
  <img src="assets/neloa-icon.svg" alt="Neloa" width="104" />
  <h1>Neloa</h1>
  <p><strong>无需账号，在你的设备之间安全传输文件与剪贴板。</strong></p>
  <p>Local-first encrypted file and clipboard transfer across your devices — without an account.</p>
  <p>
    <a href="https://github.com/kure29/Neloa/actions/workflows/ci.yml"><img src="https://github.com/kure29/Neloa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
    <a href="https://github.com/kure29/Neloa/releases/latest"><img src="https://img.shields.io/github/v/release/kure29/Neloa?label=release" alt="Latest release" /></a>
    <a href="LICENSE"><img src="https://img.shields.io/github/license/kure29/Neloa" alt="Apache License 2.0" /></a>
    <img src="https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white" alt="Tauri 2" />
    <img src="https://img.shields.io/badge/Platforms-macOS%20%7C%20Windows%20%7C%20Android%20%7C%20iOS-555" alt="Supported platforms" />
  </p>
  <p>
    <a href="#简体中文"><strong>简体中文</strong></a> ·
    <a href="#english"><strong>English</strong></a> ·
    <a href="https://github.com/kure29/Neloa/releases/latest">下载 / Download</a> ·
    <a href="https://kure29.github.io/Neloa/">中文文档</a> ·
    <a href="https://kure29.github.io/Neloa/en/">English Docs</a>
  </p>
</div>

---

## 简体中文

> [!IMPORTANT]
> 当前稳定版本为 **0.1.13**。macOS 与 Windows 安装包无商业代码签名；iOS 分发的是未签名 IPA，需使用你自己的 Apple 证书和描述文件重签后安装。

Neloa 是一款面向个人多设备的**本地优先**文件与纯文本剪贴板传输工具。它不依赖账号系统，也不把文件上传到第三方云盘：局域网内通过 QUIC 直连，跨网络时可接入你自己部署的轻量 WebSocket 中继。无论走哪条路径，配对与应用数据始终由 **Noise XX** 端到端加密保护。

### 核心特性

- **零账号，本地建立信任**：设备间通过核对六位数字验证码（SAS）完成一次性配对，信任关系只保存在本机。
- **端到端加密与完整性校验**：所有文件与剪贴板内容均由 Noise XX 加密；文件传输需经接收端显式确认，并在完成时校验大小与 SHA-256。
- **显式路径控制**：每台已配对设备单独保存你指定的连接方式，Neloa 从不自动推荐、猜测或在失败后静默切路。
- **克制的剪贴板同步**：默认关闭，仅同步开启后新复制的纯文本，自动拦截超长内容与常见私钥/凭据格式，且不写入本地历史记录。
- **可选自建中继**：提供 [Rust / Docker 中继](relay/README.md) 与 [Cloudflare Workers 中继](relay-worker/README.md) 两种部署形态，中继服务器只转发密文，无法读取任何内容。
- **跨平台原生体验**：基于 Tauri 2 + React + Rust 构建，为桌面端（侧边栏双栏）与移动端（底部标签栏与触控面板）分别适配。

### 连接方式

每台设备都必须由你明确选择连接方式并按设备持久化；首次配对同样可经局域网或中继完成，且始终要求两端核对并确认同一组六位验证码。

| 连接方式 | 适用范围 | 发现与底层传输 | 端到端加密 | 可用状态 |
| --- | --- | --- | --- | --- |
| **局域网（LAN）** | 同一局域网内的全部平台 | Bonjour / mDNS + QUIC（UDP 48631） | Noise XX | **0.1.13 稳定版** |
| **自建中继（Relay）** | 跨网络设备 | 自建 WebSocket（`wss://`）转发密文 | Noise XX | **0.1.13 稳定版** |
| **点对点 Wi-Fi** | 附近的 Android 设备之间（无需同一局域网） | Wi-Fi Direct + QUIC | Noise XX | 当前源码（未含于 0.1.13） |
| **蓝牙（BLE）** | 附近的 macOS / iOS 设备之间 | BLE 发现 + 带顺序与背压控制的 GATT 字节流 | Noise XX | 当前源码（未含于 0.1.13） |

### 下载与安装

从 [GitHub Releases 最新版本](https://github.com/kure29/Neloa/releases/latest) 获取安装包（Release 页面同时提供每个文件的 SHA-256 校验值）：

| 平台 | 0.1.13 下载文件 | 说明 |
| --- | --- | --- |
| macOS | `Neloa_0.1.13_universal.dmg` | Apple Silicon / Intel 通用包，ad-hoc 签名 |
| Windows | `Neloa_0.1.13_x64-setup.exe` | Windows x64 NSIS 安装程序，无商业签名 |
| Android 真机 | `Neloa_0.1.13_arm64.apk` | ARM64，使用项目固定密钥签名 |
| iOS | `Neloa_0.1.13_unsigned.ipa` | 未签名，须使用自己的证书与描述文件重签 |

> [!NOTE]
> macOS / iOS 首次启动请允许「本地网络」权限；桌面端防火墙需放行入站连接（mDNS UDP 5353 / QUIC UDP 48631）。当前源码还会请求蓝牙权限，用于发现附近的 Apple 设备并建立用户显式选择的 BLE 连接。

### 30 秒快速上手

1. 在两台设备上安装并打开 Neloa；局域网直连时接入同一网络，跨网络时在「设置」中配置同一个[自建中继](https://kure29.github.io/Neloa/guide/relay)。
2. 选择目标设备并指定连接方式，核对两端显示的六位数字后分别确认配对。
3. 选择一个或多个文件（macOS / Windows 也支持直接将文件拖入窗口）。
4. 接收端确认保存后开始传输，传输完成时自动校验文件大小与 SHA-256。

### 文档索引

完整使用指南见 [在线中文文档](https://kure29.github.io/Neloa/)，仓库内对应资料如下：

| 主题 | 位置 |
| --- | --- |
| 使用指南（安装、配对、传输、剪贴板、排错） | [docs/guide/](docs/guide/index.md) |
| 架构与威胁模型 | [docs/reference/architecture.md](docs/reference/architecture.md) |
| Rust / Docker 中继部署与线协议 | [relay/README.md](relay/README.md) |
| Cloudflare Workers 中继部署 | [relay-worker/README.md](relay-worker/README.md) |
| 移动端构建与真机验收 | [docs/build/mobile.md](docs/build/mobile.md) |
| Windows 安装程序构建 | [docs/build/windows.md](docs/build/windows.md) |
| 目录结构与开发命令 | [docs/project/structure.md](docs/project/structure.md) |

### 本地开发

需要 Node.js 20+、npm、Rust stable，以及对应平台的 [Tauri 2 环境依赖](https://v2.tauri.app/start/prerequisites/)。

```bash
npm install
npm run tauri dev     # 启动桌面客户端（支持 macOS / Windows / Linux）
npm test              # 运行前端与 Cloudflare 中继单元测试
npm run docs:dev      # 本地预览文档站
```

```text
src/                         React 界面与 Tauri 调用桥
src-tauri/                   客户端 Rust 核心及原生工程（桌面 / Android / iOS）
relay/                       自建 Rust 中继服务与 Docker Compose
relay-worker/                Cloudflare Workers / Durable Objects 中继
crates/neloa-relay-protocol/ 客户端与中继共享线协议
docs/                        双语文档站（VitePress）
```

> [!WARNING]
> `src-tauri/gen/` 下的移动端生成工程包含 Android 多播锁、Wi-Fi Direct 桥接、iOS Bonjour 适配等自定义原生代码，**请勿重新运行** `tauri android init` 或 `tauri ios init`。

---

## English

> [!IMPORTANT]
> Current stable release: **0.1.13**. macOS and Windows installers are not commercially code-signed; the iOS IPA is unsigned and must be re-signed with your own Apple certificate and provisioning profile.

Neloa is a **local-first** file and plain-text clipboard transfer app built for your own devices. It requires no account and never uploads your files to a cloud drive: peers connect directly over QUIC on the local network, or through a lightweight WebSocket relay you host yourself. Pairing and application data are protected end to end with **Noise XX** on every route.

### Highlights

- **No accounts, local trust only**: Devices pair once by visually comparing a six-digit verification code (SAS); trust lives strictly on your devices.
- **End-to-end encryption & verification**: Every transfer and clipboard payload is encrypted with Noise XX. Incoming files require explicit recipient consent and are verified by size and SHA-256 on completion.
- **Explicit per-peer routing**: You choose the transport route for each device, and Neloa remembers it. It never recommends, guesses, or silently switches routes on failure.
- **Safe clipboard sync**: Off by default; syncs only newly copied plain text while blocking oversized payloads and common private-key patterns, without writing clipboard contents to transfer history.
- **Self-hosted relay options**: Deploy your own [Rust / Docker relay](relay/README.md) or [Cloudflare Workers relay](relay-worker/README.md). The relay only forwards opaque ciphertext and cannot inspect payloads.
- **Native desktop & mobile UX**: Built with Tauri 2, React, and Rust, with dedicated desktop (full-height sidebar split view) and mobile (bottom tab bar and touch sheets) shells.

### Connection Routes

Each device requires an explicit route selection stored per peer. Initial pairing also works over the relay and always requires both devices to confirm the same six-digit code.

| Route | Scope | Discovery & Transport | E2E Encryption | Availability |
| --- | --- | --- | --- | --- |
| **Local network (LAN)** | Any platforms on the same LAN | Bonjour / mDNS + QUIC (UDP 48631) | Noise XX | **0.1.13 stable** |
| **Self-hosted Relay** | Devices across different networks | Self-hosted WebSocket (`wss://`) | Noise XX | **0.1.13 stable** |
| **Wi-Fi Direct** | Nearby Android devices (no shared LAN required) | Wi-Fi Direct + QUIC | Noise XX | Current source (post-0.1.13) |
| **Bluetooth (BLE)** | Nearby macOS / iOS devices | BLE discovery + ordered, backpressured GATT stream | Noise XX | Current source (post-0.1.13) |

### Download & Install

Grab prebuilt packages from the [latest GitHub Release](https://github.com/kure29/Neloa/releases/latest) (each release lists SHA-256 checksums for every artifact):

| Platform | 0.1.13 Artifact | Notes |
| --- | --- | --- |
| macOS | `Neloa_0.1.13_universal.dmg` | Apple Silicon & Intel universal build, ad-hoc signed |
| Windows | `Neloa_0.1.13_x64-setup.exe` | Windows x64 NSIS installer, not commercially signed |
| Android | `Neloa_0.1.13_arm64.apk` | ARM64, signed with the project's fixed release key |
| iOS | `Neloa_0.1.13_unsigned.ipa` | Unsigned; must be re-signed with your own certificate and profile |

> [!NOTE]
> Allow **Local Network** access on macOS and iOS on first launch, and allow inbound connections through your desktop firewall (mDNS UDP 5353 / QUIC UDP 48631). The current source tree also requests Bluetooth permission on Apple platforms for nearby BLE discovery and explicit BLE transport.

### Quick Start (30 seconds)

1. Install and open Neloa on two devices. Join the same network for LAN transfers, or configure the same [self-hosted relay](https://kure29.github.io/Neloa/en/guide/relay) in **Settings** for cross-network use.
2. Pick the peer and select its route, then compare and confirm the matching six-digit code on both devices.
3. Choose one or more files (on macOS and Windows you can also drag and drop files directly into the window).
4. Once the recipient accepts, Neloa transfers the file and verifies its byte length and SHA-256 checksum before finalizing it.

### Documentation

Read the full [English documentation](https://kure29.github.io/Neloa/en/), or browse the repository guides directly:

| Topic | Path |
| --- | --- |
| User guide (install, pairing, transfers, clipboard, troubleshooting) | [docs/en/guide/](docs/en/guide/index.md) |
| Architecture & threat model | [docs/en/reference/architecture.md](docs/en/reference/architecture.md) |
| Rust / Docker relay deployment & wire protocol | [relay/README.md](relay/README.md) |
| Cloudflare Workers relay | [relay-worker/README.md](relay-worker/README.md) |
| Mobile build & device verification | [docs/en/build/mobile.md](docs/en/build/mobile.md) |
| Windows installer build | [docs/en/build/windows.md](docs/en/build/windows.md) |
| Repository layout & commands | [docs/en/project/structure.md](docs/en/project/structure.md) |

### Development

Install Node.js 20+, npm, Rust stable, and the platform-specific [Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/):

```bash
npm install
npm run tauri dev     # Desktop app (macOS / Windows / Linux)
npm test              # Frontend and Cloudflare relay unit tests
npm run docs:dev      # Preview VitePress documentation locally
```

```text
src/                         React UI and Tauri command/event bridge
src-tauri/                   Rust core and native projects (Desktop / Android / iOS)
relay/                       Self-hosted Rust relay server & Docker Compose
relay-worker/                Cloudflare Workers / Durable Objects relay
crates/neloa-relay-protocol/ Shared wire protocol crate
docs/                        Bilingual documentation site (VitePress)
```

> [!WARNING]
> Generated mobile projects under `src-tauri/gen/` contain custom native code (Android multicast lock, Wi-Fi Direct bridge, iOS Bonjour adapter). **Do not** re-run `tauri android init` or `tauri ios init`.

---

## License

Neloa is licensed under the [Apache License 2.0](LICENSE) / 本项目基于 [Apache License 2.0](LICENSE) 协议开源。
