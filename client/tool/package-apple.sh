#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
out="$PWD/build/installers"
mkdir -p "$out"

# Dart resolves these exports at runtime. A linked app can still be missing them.
check_bridge() {
  xcrun nm -arch "$1" -gjU "$2" > "$stage/exports"
  local symbol
  for symbol in _frb_pde_ffi_dispatcher_primary _frb_init_frb_dart_api_dl _store_dart_post_cobject; do
    if ! grep -Fxq "$symbol" "$stage/exports"; then
      echo "Missing $symbol in $2 ($1)" >&2
      exit 1
    fi
  done
  echo "Verified Flutter Rust exports in $2 ($1)"
}

case "$1" in
  ios)
    app="$stage/Payload/Runner.app"
    mkdir "$stage/Payload"
    ditto --norsrc --noextattr build/ios/iphoneos/Runner.app "$app"
    check_bridge arm64 "$app/Runner"
    test -f "$app/Frameworks/App.framework/App"
    # Discard any ad-hoc linker signatures in the staging copy, including
    # those of embedded frameworks. Do not embed a provisioning profile.
    while IFS= read -r -d '' file; do
      if [[ $(file -b "$file") == *Mach-O* ]]; then
        if codesign -d "$file" 2>/dev/null; then
          codesign --remove-signature "$file"
        fi
        if codesign -d "$file" 2>/dev/null; then
          echo "Unexpected signature on $file" >&2
          exit 1
        fi
      fi
    done < <(find "$app" -type f -print0)
    find "$app" -name _CodeSignature -type d -prune -exec rm -rf {} +
    find "$app" -name embedded.mobileprovision -delete
    ipa="$out/${PACKAGE}_unsigned.ipa"
    (cd "$stage" && zip -qry "$ipa" Payload)
    unzip -tq "$ipa"
    unzip -Z1 "$ipa" > "$stage/contents"
    grep -Fx Payload/Runner.app/Runner "$stage/contents"
    if grep -E '(_CodeSignature/|embedded\.mobileprovision$)' "$stage/contents"; then
      exit 1
    fi
    ;;
  macos)
    app="$stage/disk/Neloa.app"
    mkdir "$stage/disk"
    ditto build/macos/Build/Products/Release/neloa.app "$app"
    for arch in arm64 x86_64; do
      check_bridge "$arch" "$app/Contents/MacOS/neloa"
      xcrun lipo "$app/Contents/Frameworks/App.framework/App" -verify_arch "$arch"
    done
    codesign --force --sign - --entitlements macos/Runner/Release.entitlements "$app"
    codesign --verify --deep --strict "$app"
    ln -s /Applications "$stage/disk/Applications"
    dmg="$out/${PACKAGE}_universal.dmg"
    hdiutil create -volname Neloa -srcfolder "$stage/disk" -format UDZO "$dmg"
    hdiutil verify "$dmg"
    ;;
  *) echo "Expected ios or macos" >&2; exit 2 ;;
esac
