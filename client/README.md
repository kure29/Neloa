# Neloa · Flutter

原生 Flutter 客户端使用 flutter_rust_bridge 调用共享 Rust 实现。旧客户端的入口仍在仓库根目录。请先退出另一版本，两个进程会使用同一网络端口和系统密钥服务。

## 开发

从仓库根目录进入 `client/`，安装 Flutter 3.50.4、稳定版 Rust 及目标系统所需的 Flutter 工具链。

```sh
flutter pub get
flutter analyze
flutter test
cargo test --locked --manifest-path rust/Cargo.toml --lib
```

| 目标 | 编译命令 |
| --- | --- |
| Linux | `flutter build linux`，需 GTK 3 开发包、Clang、CMake、Ninja |
| Windows x64 | `flutter build windows`，使用 Visual Studio C++ 和 Rust MSVC |
| Android ARM64 | 安装 Android SDK 36、NDK 28.2.13676358 和 JDK 21，执行 `rustup target add aarch64-linux-android`、`cargo install cargo-ndk --version 4.1.2 --locked`、`flutter build apk --debug --target-platform android-arm64` |
| macOS | 在 Mac 上执行 `bash tool/apple.sh macos && flutter build macos` |
| iOS 真机 | 在 Mac 上执行 `bash tool/apple.sh ios && flutter build ios --no-codesign`，安装前需自行签名 |
| iOS 模拟器 | `bash tool/apple.sh simulator && flutter build ios --simulator` |

Windows 和 Linux 使用 CMake 打包动态库，Android 使用 Gradle 调用 cargo-ndk。Apple 平台使用静态库，每次修改 Rust 后请重新运行对应的构建脚本。更改 Rust API 时，用 cargo-expand 和 flutter_rust_bridge_codegen 2.13.0 在本目录运行 `flutter_rust_bridge_codegen generate`。Linux 可运行 `cargo build --manifest-path rust/Cargo.toml && dart run tool/check_bridge.dart rust/target/debug/libneloa_lib.so` 检查实际事件流和命令通道。

## 迁移边界

- Rust crate 与旧版共用 `src-tauri/src`，Flutter 构建不加载 Tauri 或 WebView。保留原协议、密钥库、信任检查和传输校验。Android 和 iOS 原生工程引用已有 Wi-Fi Direct、Keyring 和 Bonjour 源文件，需保留完整仓库。
- 传输历史在本机保存最近 200 条。旧 WebView 中的历史和主题不会自动导入。应用数据路径和凭据的可用性依赖系统、应用标识和签名，升级前备份原应用数据，在新端核对本机身份指纹与信任列表。
- 仅在前台并启用同步时访问剪贴板。iOS 选择器可能先复制文件到缓存。移动端接收到的文件保存在应用文档目录的 Neloa 子目录。可在传输记录中选择“分享或保存文件”导出。
- Android 通过系统选择器授权读取文件。完整且可定位的本地文件可直接发送，云端流等不可定位的来源会写入临时缓存，关闭文件时清除。文件地址只在当前会话中用于重试，失去授权后需要重新选择文件。
- Android 传输期间启用前台服务，全部暂停或结束后停止。Android 13 及以上首次传输时会请求通知权限，拒绝后仍可传输。关闭任务、系统省电限制或超时可能中断传输。
- 当前保留旧版安装包发布流程。发布替换前需用实际设备验证跨版本配对、断点续传、移动平台权限、后台切换以及系统签名。请勿使用调试签名覆盖已安装的正式应用。

## 生成安装包

在 GitHub Actions 选择 **Flutter installers**，从 `main` 运行。各平台使用同一版源码，产物保存在该次运行的 Artifacts 中，SHA-256 在运行摘要中。此流程不会发布或替换 GitHub Release。

- Windows x64 提供未签名的安装程序。macOS 通用 DMG 包含临时签名的应用，未经公证。Linux x64 提供 Debian 安装包。
- Android ARM64 使用仓库已有的 `ANDROID_KEYSTORE_BASE64` 和 `ANDROID_KEYSTORE_PASSWORD` 签名。构建号需高于已发布 APK 的 versionCode。
- iOS 提供未签名的真机 IPA。安装前需要使用自己的 Apple 证书和描述文件重新签名。
