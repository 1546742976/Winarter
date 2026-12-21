#!/bin/bash
# Build a macOS Safari Web Extension and embed it before sealing the DMG.
set -euo pipefail
root="$PWD/src-tauri/target/universal-apple-darwin/release/bundle"
app="$root/macos/Winarter.app"
version="$(node -p 'require("./package.json").version')"
workspace="$(mktemp -d)"
mkdir -p "$workspace/xcode" "$workspace/image" "$root/dmg"
tool=safari-web-extension-packager
if ! xcrun --find "$tool" >/dev/null 2>&1; then tool=safari-web-extension-converter; fi
xcrun "$tool" "$PWD/src-tauri/extensions/safari" \
  --app-name WinarterSafari --bundle-identifier io.winarter.desktop --swift \
  --project-location "$workspace/xcode" --macos-only --copy-resources --no-open --no-prompt
project="$(find "$workspace/xcode" -name '*.xcodeproj' -type d -print -quit)"
handler="$(find "$workspace/xcode" -name 'SafariWebExtensionHandler.swift' -type f -print -quit)"
test -d "$project" && test -f "$handler"
cp safari/SafariWebExtensionHandler.swift "$handler"
target="$(xcodebuild -project "$project" -list -json | node -e 'let t=JSON.parse(require("node:fs").readFileSync(0,"utf8")).project.targets.find(x=>x.includes("Extension"));if(!t)process.exit(1);console.log(t)')"
xcodebuild -quiet -project "$project" -target "$target" -configuration Release -sdk macosx \
  "ARCHS=arm64 x86_64" ONLY_ACTIVE_ARCH=NO MACOSX_DEPLOYMENT_TARGET=11.0 \
  CODE_SIGNING_ALLOWED=NO CODE_SIGNING_REQUIRED=NO \
  PRODUCT_BUNDLE_IDENTIFIER=io.winarter.desktop.Safari CURRENT_PROJECT_VERSION="$version" MARKETING_VERSION="$version" \
  CONFIGURATION_BUILD_DIR="$workspace/products" build
plugin="$(find "$workspace/products" -name '*.appex' -type d -print -quit)"
test -d "$plugin"
mkdir -p "$app/Contents/PlugIns"
dest="$app/Contents/PlugIns/WinarterSafari.appex"
ditto "$plugin" "$dest"
info="$dest/Contents/Info.plist"
bin="$(plutil -extract CFBundleExecutable raw "$info")"
lipo "$dest/Contents/MacOS/$bin" -verify_arch arm64 x86_64
test -f "$dest/Contents/Resources/manifest.json"
codesign --force --sign - --entitlements safari/extension.entitlements "$dest"
codesign --force --sign - "$app"
codesign --verify --strict --deep "$app"
xcrun swiftc -swift-version 5 -framework SafariServices safari/SafariWebExtensionHandler.swift safari/Integration.swift -o "$workspace/check"
node tests/safari.mjs "$app/Contents/MacOS/winarter" "$workspace/check"
ditto "$app" "$workspace/image/Winarter.app"
ln -s /Applications "$workspace/image/Applications"
hdiutil create -fs HFS+ -volname "Winarter" -srcfolder "$workspace/image" -format UDZO -ov "$root/dmg/Winarter_${version}_universal.dmg"
