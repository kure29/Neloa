<div align="center">
  <img src="assets/neloa-icon.svg" alt="Neloa" width="104" />
  <h1>Neloa</h1>
  <p><strong>Local-first encrypted file and clipboard transfer across your devices — without an account.</strong></p>
  <p>
    <a href="https://github.com/kure29/Neloa/actions/workflows/ci.yml"><img src="https://github.com/kure29/Neloa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
    <a href="https://github.com/kure29/Neloa/releases/latest"><img src="https://img.shields.io/github/v/release/kure29/Neloa?label=release" alt="Latest release" /></a>
    <a href="LICENSE"><img src="https://img.shields.io/github/license/kure29/Neloa" alt="Apache License 2.0" /></a>
    <img src="https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white" alt="Tauri 2" />
    <img src="https://img.shields.io/badge/Platforms-macOS%20%7C%20Windows%20%7C%20Android%20%7C%20iOS-555" alt="Supported platforms" />
  </p>
  <p>
    <a href="README.md">简体中文</a> ·
    <strong>English</strong> ·
    <a href="https://github.com/kure29/Neloa/releases/latest">Download Latest</a> ·
    <a href="https://kure29.github.io/Neloa/en/">Documentation</a>
  </p>
</div>

> [!IMPORTANT]
> Current stable release: **0.1.13**. macOS and Windows installers are not commercially code-signed; the iOS IPA is unsigned and must be re-signed with your own Apple certificate and provisioning profile.

Neloa is a **local-first** file and plain-text clipboard transfer app built for your own devices. It requires no account and never uploads your files to a cloud drive: peers connect directly over QUIC on the local network, or through a lightweight WebSocket relay you host yourself. Pairing and application data are protected end to end with **Noise XX** on every route.

## Highlights

- **No accounts, local trust only**: Devices pair once by visually comparing a six-digit verification code (SAS); trust lives strictly on your devices.
- **End-to-end encryption & verification**: Every transfer and clipboard payload is encrypted with Noise XX. Incoming files require explicit recipient consent and are verified by size and SHA-256 on completion.
- **Explicit per-peer routing**: You choose the transport route for each device, and Neloa remembers it. It never recommends, guesses, or silently switches routes on failure.
- **Safe clipboard sync**: Off by default; syncs only newly copied plain text while blocking oversized payloads and common private-key patterns, without writing clipboard contents to transfer history.
- **Self-hosted relay options**: Deploy your own [Rust / Docker relay](relay/README.md) or [Cloudflare Workers relay](relay-worker/README.md). The relay only forwards opaque ciphertext and cannot inspect payloads.
- **Native desktop & mobile UX**: Built with Tauri 2, React, and Rust, with dedicated desktop (full-height sidebar split view) and mobile (bottom tab bar and touch sheets) shells.

## Connection Routes

Each device requires an explicit route selection stored per peer. Initial pairing also works over the relay and always requires both devices to confirm the same six-digit code.

| Route | Scope | Discovery & Transport | E2E Encryption | Availability |
| --- | --- | --- | --- | --- |
| **Local network (LAN)** | Any platforms on the same LAN | Bonjour / mDNS + QUIC (UDP 48631) | Noise XX | **0.1.13 stable** |
| **Self-hosted Relay** | Devices across different networks | Self-hosted WebSocket (`wss://`) | Noise XX | **0.1.13 stable** |
| **Wi-Fi Direct** | Nearby Android devices (no shared LAN required) | Wi-Fi Direct + QUIC | Noise XX | Current source (post-0.1.13) |
| **Bluetooth (BLE)** | Nearby macOS / iOS devices | BLE discovery + ordered, backpressured GATT stream | Noise XX | Current source (post-0.1.13) |

## Download & Install

Grab prebuilt packages from the [latest GitHub Release](https://github.com/kure29/Neloa/releases/latest) (each release lists SHA-256 checksums for every artifact):

| Platform | 0.1.13 Artifact | Notes |
| --- | --- | --- |
| macOS | `Neloa_0.1.13_universal.dmg` | Apple Silicon & Intel universal build, ad-hoc signed |
| Windows | `Neloa_0.1.13_x64-setup.exe` | Windows x64 NSIS installer, not commercially signed |
| Android | `Neloa_0.1.13_arm64.apk` | ARM64, signed with the project's fixed release key |
| iOS | `Neloa_0.1.13_unsigned.ipa` | Unsigned; must be re-signed with your own certificate and profile |

> [!NOTE]
> Allow **Local Network** access on macOS and iOS on first launch, and allow inbound connections through your desktop firewall (mDNS UDP 5353 / QUIC UDP 48631). The current source tree also requests Bluetooth permission on Apple platforms for nearby BLE discovery and explicit BLE transport.

## Quick Start (30 seconds)

1. Install and open Neloa on two devices. Join the same network for LAN transfers, or configure the same [self-hosted relay](https://kure29.github.io/Neloa/en/guide/relay) in **Settings** for cross-network use.
2. Pick the peer and select its route, then compare and confirm the matching six-digit code on both devices.
3. Choose one or more files (on macOS and Windows you can also drag and drop files directly into the window).
4. Once the recipient accepts, Neloa transfers the file and verifies its byte length and SHA-256 checksum before finalizing it.

## Documentation

Read the full [English documentation](https://kure29.github.io/Neloa/en/) (or [中文文档](https://kure29.github.io/Neloa/)), or browse the repository guides directly:

| Topic | Path |
| --- | --- |
| User guide (install, pairing, transfers, clipboard, troubleshooting) | [docs/en/guide/](docs/en/guide/index.md) |
| Architecture & threat model | [docs/en/reference/architecture.md](docs/en/reference/architecture.md) |
| Rust / Docker relay deployment & wire protocol | [relay/README.md](relay/README.md) |
| Cloudflare Workers relay | [relay-worker/README.md](relay-worker/README.md) |
| Mobile build & device verification | [docs/en/build/mobile.md](docs/en/build/mobile.md) |
| Windows installer build | [docs/en/build/windows.md](docs/en/build/windows.md) |
| Repository layout & commands | [docs/en/project/structure.md](docs/en/project/structure.md) |

## Development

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

## License

Neloa is licensed under the [Apache License 2.0](LICENSE).
