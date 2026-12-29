#!/bin/sh
# Makes PodSight.app and a disk image of it from a built program:
# script/package-mac.sh target/release/podsight
#
# The app is not signed by a known developer and not notarized. The signature
# below names nobody, but without any, macOS calls a downloaded app damaged
# and offers no way to open it.
set -eu

[ $# -eq 1 ] || { echo "usage: $0 <program>" >&2; exit 2; }

root=$(cd "$(dirname "$0")/.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml" | head -1)
out="$root/target/package"
folder="$out/PodSight"
app="$folder/PodSight.app"

rm -rf "$folder"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$1" "$app/Contents/MacOS/podsight"
cp "$root/assets/PodSight.icns" "$app/Contents/Resources/"
cp "$root/LICENSE" "$app/Contents/Resources/"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDisplayName</key><string>PodSight</string>
    <key>CFBundleExecutable</key><string>podsight</string>
    <key>CFBundleIconFile</key><string>PodSight</string>
    <key>CFBundleIdentifier</key><string>app.podsight.desktop</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>CFBundleName</key><string>PodSight</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
    <key>LSMinimumSystemVersion</key><string>12.0</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - "$app"
codesign --verify --strict "$app"

# The way to install it: drag the app to the folder next to it.
ln -s /Applications "$folder/Applications"
image="$out/podsight-macos-$(lipo -archs "$1").dmg"
hdiutil create -quiet -ov -volname PodSight -srcfolder "$folder" -format UDZO "$image"
echo "$image"
