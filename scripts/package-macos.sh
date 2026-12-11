#!/usr/bin/env bash
# Builds dist/xshared.app and dist/xshared-macos-<arch>.dmg from a release
# binary. Runs on macOS only; the icon is the committed app-icon.icns.
set -euo pipefail

binary="${1:?usage: package-macos.sh <binary> <arch> [output-dir]}"
arch="${2:?usage: package-macos.sh <binary> <arch> [output-dir]}"
out="${3:-dist}"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"

app="$out/xshared.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/xshared"
chmod +x "$app/Contents/MacOS/xshared"
cp assets/icons/app-icon.icns "$app/Contents/Resources/AppIcon.icns"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleName</key><string>xshared</string>
  <key>CFBundleDisplayName</key><string>xshared</string>
  <key>CFBundleIdentifier</key><string>com.mrbvrz.xshared</string>
  <key>CFBundleExecutable</key><string>xshared</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSHumanReadableCopyright</key><string>MIT</string>
</dict>
</plist>
PLIST

# Apple Silicon refuses unsigned bundles; ad-hoc signing is enough for a
# downloaded, unnotarized build after the quarantine attribute is cleared.
codesign --force --deep --sign - "$app" >/dev/null 2>&1 || true

dmg="$out/xshared-macos-$arch.dmg"
rm -f "$dmg"
hdiutil create -quiet -volname xshared -srcfolder "$app" -ov -format UDZO "$dmg"
echo "packaged $app and $dmg"
