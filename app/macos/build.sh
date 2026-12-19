#!/bin/sh
# Builds Factory.app for this Mac and installs it in ~/Applications.
#   ./build.sh            build and install
#   ./build.sh --no-install
set -eu
cd "$(dirname "$0")"

swift build -c release --arch arm64 --arch x86_64
BIN="$(swift build -c release --arch arm64 --arch x86_64 --show-bin-path)/FactoryBar"

APP=build/Factory.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
cp "$BIN" "$APP/Contents/MacOS/FactoryBar"
cp Info.plist "$APP/Contents/Info.plist"

# Ad-hoc signature. No App Sandbox: the app has to run python3, git and gh.
codesign --force --sign - "$APP"
codesign --verify --strict "$APP"
echo "Built $APP"

if [ "${1:-}" != "--no-install" ]; then
  mkdir -p "$HOME/Applications"
  rm -rf "$HOME/Applications/Factory.app"
  cp -R "$APP" "$HOME/Applications/Factory.app"
  echo "Installed in ~/Applications/Factory.app"
fi
