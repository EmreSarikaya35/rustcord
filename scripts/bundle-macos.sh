#!/bin/sh
# Wraps the release binary in rustcord.app and zips it.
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

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>rustcord</string>
  <key>CFBundleDisplayName</key><string>rustcord</string>
  <key>CFBundleExecutable</key><string>rustcord</string>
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
ditto -c -k --sequesterRsrc --keepParent "$app" "dist/rustcord-macos-$kind.zip"
ls -lh dist
