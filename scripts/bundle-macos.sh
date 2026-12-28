#!/bin/sh
# Builds dist/WiSAK.app. macOS allows scanning only to an app with location
# permission, so `cargo run` is not enough.
#
#   scripts/bundle-macos.sh          build, then start it with: open dist/WiSAK.app
#   scripts/bundle-macos.sh --universal   for Intel and Apple silicon (releases)
#
# The signature is made on this Mac (ad hoc), without an Apple account. After a
# rebuild macOS may ask for location again. To use a certificate instead, set
# SIGN_IDENTITY to its name.
set -eu
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app=dist/WiSAK.app

# The oldest macOS it runs on; also goes into Info.plist.
export MACOSX_DEPLOYMENT_TARGET=11.0
if [ "${1:-}" = --universal ]; then
    arm=aarch64-apple-darwin intel=x86_64-apple-darwin
    cargo build --release --locked --bin wisak --target $arm --target $intel
    program=target/wisak-universal
    lipo -create -output $program target/$arm/release/wisak target/$intel/release/wisak
else
    cargo build --release --locked --bin wisak
    program=target/release/wisak
fi

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp $program "$app/Contents/MacOS/wisak"

icons=$(mktemp -d)/wisak.iconset
mkdir "$icons"
for size in 16 32 128 256; do
    sips -z $size $size assets/icon-256.png --out "$icons/icon_${size}x${size}.png" >/dev/null
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/wisak.icns"
rm -r "$(dirname "$icons")"

why="WiSAK needs this to list nearby WiFi networks. It does not read or store your location."
cat >"$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>io.github.yuuchilyann.wisak</string>
    <key>CFBundleName</key><string>WiSAK</string>
    <key>CFBundleExecutable</key><string>wisak</string>
    <key>CFBundleIconFile</key><string>wisak</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSMinimumSystemVersion</key><string>$MACOSX_DEPLOYMENT_TARGET</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSLocationUsageDescription</key><string>$why</string>
    <key>NSLocationWhenInUseUsageDescription</key><string>$why</string>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign "${SIGN_IDENTITY:--}" "$app"
echo "Built $app. Start it with: open $app"
