#!/bin/sh
# Builds Surface.app for this Mac and installs it in ~/Applications.
#   ./build.sh            build and install
#   ./build.sh --no-install
set -eu
cd "$(dirname "$0")"

swift build -c release --arch arm64 --arch x86_64
BIN="$(swift build -c release --arch arm64 --arch x86_64 --show-bin-path)/Surface"

APP=build/Surface.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/Surface"
cp Info.plist "$APP/Contents/Info.plist"

# App icon from Marie's web-app icon.
ICON_SRC=../../src/web/marie-icon-512.png
ICONSET=build/Surface.iconset
rm -rf "$ICONSET"; mkdir -p "$ICONSET"
for size in 16 32 128 256; do
  sips -z $size $size "$ICON_SRC" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z $double $double "$ICON_SRC" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done
cp "$ICON_SRC" "$ICONSET/icon_512x512.png"
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/Surface.icns"

# Ad-hoc signature with the sandbox entitlements (mic, network, location).
codesign --force --sign - --entitlements Surface.entitlements --options runtime "$APP"
codesign --verify --strict "$APP"
echo "Built $APP"

if [ "${1:-}" != "--no-install" ]; then
  mkdir -p "$HOME/Applications"
  rm -rf "$HOME/Applications/Surface.app"
  cp -R "$APP" "$HOME/Applications/Surface.app"
  echo "Installed in ~/Applications/Surface.app"
fi
