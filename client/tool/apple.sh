#!/bin/bash
# Build the architectures used by the Xcode targets. device and simulator
# must never be combined in the same archive.
set -euo pipefail
cd "$(dirname "$0")/../rust"
case "${1:-}" in
  ios) targets=(aarch64-apple-ios); output=ios ;;
  simulator) targets=(aarch64-apple-ios-sim x86_64-apple-ios); output=ios ;;
  macos)
    export MACOSX_DEPLOYMENT_TARGET=12.0
    targets=(aarch64-apple-darwin x86_64-apple-darwin)
    output=macos
    ;;
  *) echo 'usage: bash tool/apple.sh ios|simulator|macos' >&2; exit 2 ;;
esac
libs=()
for target in "${targets[@]}"; do
  rustup target add "$target"
  cargo build --locked --release --target "$target"
  libs+=("target/$target/release/libneloa_lib.a")
done
mkdir -p "target/$output"
xcrun lipo -create "${libs[@]}" -output "target/$output/libneloa_lib.a"
