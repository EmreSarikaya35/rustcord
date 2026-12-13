#!/bin/sh
# Wraps the release binary in rustcord.app and puts it in a disk image whose
# window shows the app next to the Applications folder. Needs dmgbuild
# (pipx install dmgbuild).
# Usage: scripts/bundle-macos.sh [path to a binary]... ; writes to dist/
# Given one binary per processor (Apple silicon, Intel), they are joined into
# one universal binary, so the same app runs on both.
set -eu

[ "$#" -gt 0 ] || set -- target/release/rustcord
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"
build="${GITHUB_RUN_NUMBER:-1}"
app="dist/rustcord.app"

rm -rf dist
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
if [ "$#" -gt 1 ]; then
  lipo -create "$@" -output "$app/Contents/MacOS/rustcord"
else
  cp "$1" "$app/Contents/MacOS/rustcord"
fi
lipo -info "$app/Contents/MacOS/rustcord"
cp LICENSE "$app/Contents/Resources/LICENSE"

# The app icon, in every size macOS asks for.
iconset="$(mktemp -d)/rustcord.iconset"
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" assets/macos/icon-1024.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
  sips -z "$((size * 2))" "$((size * 2))" assets/macos/icon-1024.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/rustcord.icns"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>rustcord</string>
  <key>CFBundleDisplayName</key><string>rustcord</string>
  <key>CFBundleExecutable</key><string>rustcord</string>
  <key>CFBundleIconFile</key><string>rustcord</string>
  <key>CFBundleIdentifier</key><string>io.github.emresarikaya35.rustcord</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${version}</string>
  <key>CFBundleVersion</key><string>${build}</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.social-networking</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>rustcord sends your microphone to the voice channels and calls you join.</string>
  <key>NSCameraUsageDescription</key><string>rustcord sends your camera when you turn it on in a call.</string>
  <key>NSAppleEventsUsageDescription</key><string>rustcord reads the song playing in Music or in a YouTube Music browser tab to show it as your listening status.</string>
</dict>
</plist>
PLIST

# Not a Developer ID: an ad-hoc signature, which Apple silicon requires to
# run anything at all. Gatekeeper still asks on the first launch.
codesign --force --deep --sign - "$app"
codesign --verify --deep --strict "$app"

# Named after what is inside: "universal" only when both processors are.
case "$(lipo -archs "$app/Contents/MacOS/rustcord")" in
  *x86_64*arm64* | *arm64*x86_64*) kind=universal ;;
  *x86_64*) kind=x86_64 ;;
  *) kind=arm64 ;;
esac
dmgbuild -s scripts/dmg-settings.py -D app="$app" rustcord "dist/rustcord-macos-$kind.dmg"
rm -rf "$app"
ls -lh dist
