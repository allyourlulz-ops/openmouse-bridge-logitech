#!/usr/bin/env bash
# Assembles dist/OpenMouseBridge-Logitech-<version>.zip from the two cross
# builds and a prepared native-hid helper.
#
#   packaging/logitech/package.sh <windows exe> <linux binary> <native-hid dir> \
#       <node-win zip> <node-linux tar.xz>
#
# <native-hid dir> is native-hid/ after `npm ci --omit=dev`; the node archives
# are the official Node.js win-x64 zip and linux-x64 tar.xz. Missing helper
# inputs (pass "-") leave the helper out: the native Logitech driver does not
# need it.
#
# With PLATFORM_ZIPS=1 it also writes the two per-platform update packages
# the in-app updater installs (see src/updater/feed.rs), each with a .sha256:
#   dist/openmouse-bridge-windows-x64-full.zip   (windows-x64/'s files)
#   dist/openmouse-bridge-linux-x64-full.zip     (linux-x64-omarchy/'s files)
# They need the helper and both Node.js runtimes.
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
win_exe="$1"
linux_bin="$2"
native_hid="${3:--}"
node_win="${4:--}"
node_linux="${5:--}"

version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)"
# shellcheck source=/dev/null
. "$root/packaging/logitech/upstreams.env"
upstream_version="${version%-logi.*}"
name="OpenMouseBridge-Logitech-$version"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
out="$stage/$name"
mkdir -p "$out/windows-x64" "$out/linux-x64-omarchy" "$out/THIRD-PARTY-LICENSES"

sed -e "s/@VERSION@/$version/g" -e "s/@UPSTREAM_VERSION@/$upstream_version/g" \
    -e "s/@OPENMOUSE_BRIDGE_SHA@/$OPENMOUSE_BRIDGE_SHA/g" -e "s/@OPENLOGI_SHA@/$OPENLOGI_SHA/g" \
    "$root/packaging/README-LOGITECH.md" >"$out/README-LOGITECH.md"
cp "$root/vendor/openlogi/LICENSE-MIT" "$out/THIRD-PARTY-LICENSES/OpenLogi-LICENSE-MIT"
cp "$root/vendor/openlogi/LICENSE-APACHE" "$out/THIRD-PARTY-LICENSES/OpenLogi-LICENSE-APACHE"
cp "$root/vendor/openlogi/openlogi-hidpp/LICENSE" "$out/THIRD-PARTY-LICENSES/openlogi-hidpp-LICENSE-0BSD"
cp "$root/vendor/gpui-pre-windows/LICENSE-APACHE" "$out/THIRD-PARTY-LICENSES/gpui-LICENSE-APACHE"

# Windows.
win="$out/windows-x64"
cp "$win_exe" "$win/openmouse-bridge.exe"
cp "$root/README.md" "$win/README.md"
cp "$root/assets/fonts/DM-Sans-OFL.txt" "$root/assets/fonts/Inter-OFL.txt" "$win/"

# Linux (Omarchy).
lin="$out/linux-x64-omarchy"
cp "$linux_bin" "$lin/openmouse-bridge"
chmod +x "$lin/openmouse-bridge"
cp "$root/install-linux.sh" "$lin/install-linux.sh"
chmod +x "$lin/install-linux.sh"
cp "$root/packaging/omarchy/OMARCHY.md" "$lin/OMARCHY.md"
cp "$root/README.md" "$lin/README.md"
cp "$root/assets/openmouse-app-icon.png" "$lin/openmouse-app-icon.png"
cp "$root/assets/fonts/DM-Sans-OFL.txt" "$root/assets/fonts/Inter-OFL.txt" "$lin/"

# The Node.js helper (fallback for brands and settings the native drivers do
# not cover), as the upstream release packages it.
helper() {
    local dest="$1" keep="$2"
    mkdir -p "$dest"
    cp -r "$native_hid/package.json" "$native_hid/src" "$native_hid/node_modules" "$dest/"
    [ -f "$native_hid/bridge-server.mjs" ] && cp "$native_hid/bridge-server.mjs" "$dest/"
    find "$dest/node_modules/node-hid/prebuilds" -mindepth 1 -maxdepth 1 -type d \
        ! -name "$keep" -exec rm -rf {} +
    find "$dest/src" -name '*.test.mjs' -delete
}
if [ "$native_hid" != "-" ]; then
    helper "$win/native-hid" HID-win32-x64
    helper "$lin/native-hid" HID-linux-x64
    if [ "$node_win" != "-" ]; then
        tmp="$stage/node-win"
        mkdir -p "$tmp" "$win/native-hid/node"
        unzip -q "$node_win" -d "$tmp"
        cp "$tmp"/node-*-win-x64/node.exe "$win/native-hid/node/node.exe"
        cp "$tmp"/node-*-win-x64/LICENSE "$win/native-hid/node/LICENSE"
    fi
    if [ "$node_linux" != "-" ]; then
        tmp="$stage/node-linux"
        mkdir -p "$tmp" "$lin/native-hid/node/bin"
        tar -xJf "$node_linux" -C "$tmp"
        cp "$tmp"/node-*-linux-x64/bin/node "$lin/native-hid/node/bin/node"
        cp "$tmp"/node-*-linux-x64/LICENSE "$lin/native-hid/node/LICENSE"
        chmod +x "$lin/native-hid/node/bin/node"
    fi
fi

mkdir -p "$root/dist"
rm -f "$root/dist/$name.zip"
(cd "$stage" && zip -qr -9 "$root/dist/$name.zip" "$name")
(cd "$root/dist" && sha256sum "$name.zip" >"$name.zip.sha256")
ls -l "$root/dist/$name.zip"

if [ "${PLATFORM_ZIPS:-0}" = 1 ]; then
    [ "$native_hid" != "-" ] && [ "$node_win" != "-" ] && [ "$node_linux" != "-" ] \
        || { echo "PLATFORM_ZIPS=1 needs the helper and both Node.js runtimes" >&2; exit 1; }
    for pair in "windows-x64:windows-x64" "linux-x64-omarchy:linux-x64"; do
        folder="${pair%%:*}"
        asset="openmouse-bridge-${pair##*:}-full.zip"
        rm -f "$root/dist/$asset"
        # Plain Info-ZIP entries, files at the root: the layout the updater's
        # strict extractor and its file-swap helper expect.
        (cd "$out/$folder" && zip -qr -9 -X "$root/dist/$asset" .)
        (cd "$root/dist" && sha256sum "$asset" >"$asset.sha256")
        ls -l "$root/dist/$asset"
    done
fi
