#!/usr/bin/env bash
set -euo pipefail
umask 022
cd "$(dirname "$0")/.."
root=$(mktemp -d)
chmod 755 "$root"
trap 'rm -rf "$root"' EXIT
mkdir -p "$root/DEBIAN" "$root/opt" "$root/usr/share/applications" build/installers
cp -a build/linux/x64/release/bundle "$root/opt/neloa"
chmod -R a+rX "$root/opt/neloa"
test -x "$root/opt/neloa/neloa"
dart run tool/check_bridge.dart "$root/opt/neloa/lib/libneloa_lib.so"
install -Dm644 ../src-tauri/icons/128x128.png "$root/usr/share/icons/hicolor/128x128/apps/neloa.png"
cat > "$root/DEBIAN/control" <<CONTROL
Package: neloa-flutter
Version: ${VERSION}-${BUILD_NUMBER}
Architecture: amd64
Maintainer: Neloa contributors <kure29@users.noreply.github.com>
Depends: libgtk-3-0, libstdc++6, libc6
Recommends: gnome-keyring
Description: Neloa encrypted local file and clipboard transfers
CONTROL
cat > "$root/usr/share/applications/neloa-flutter.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Neloa Flutter
Exec=/opt/neloa/neloa
Icon=neloa
Categories=Network;FileTransfer;
Terminal=false
DESKTOP
dpkg-deb --root-owner-group --build "$root" "build/installers/${PACKAGE}_amd64.deb"
