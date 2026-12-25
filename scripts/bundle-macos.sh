#!/usr/bin/env sh
# Wrap a posprint-sim binary in "POS Print Simulator.app" (icon, no Terminal).
# Usage: scripts/bundle-macos.sh <binary> <output dir>
set -e
[ $# -eq 2 ] || { echo "usage: $0 <binary> <output dir>" >&2; exit 2; }
root="$(cd "$(dirname "$0")/.." && pwd)"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)"
app="$2/POS Print Simulator.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$1" "$app/Contents/MacOS/posprint-sim"
cp "$root/crates/app/assets/icon.icns" "$app/Contents/Resources/icon.icns"
cp "$root/LICENSE" "$app/Contents/Resources/LICENSE"
cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>POS Print Simulator</string>
  <key>CFBundleDisplayName</key><string>POS Print Simulator</string>
  <key>CFBundleIdentifier</key><string>com.posprint.simulator</string>
  <key>CFBundleExecutable</key><string>posprint-sim</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHumanReadableCopyright</key><string>by Black Mamba Asia - public domain (Unlicense), no rights reserved</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
EOF
plutil -lint -s "$app/Contents/Info.plist"
# Ad-hoc signature: enough to run locally, not for distribution.
codesign --force --sign - "$app"
echo "bundled: $app"
