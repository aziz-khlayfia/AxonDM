#!/usr/bin/env bash
# Builds the macOS app that Safari needs to install the extension. Runs on a Mac with Xcode.
#
#   scripts/build-safari-app.sh [output folder]
#
# The app is not signed with a developer certificate, so Safari only accepts it while
# "Allow unsigned extensions" is on in its Developer settings.
set -euo pipefail

cd "$(dirname "$0")/.."
[ "$(uname)" = Darwin ] || { echo "The Safari app can only be built on macOS" >&2; exit 1; }
output=${1:-release}
version=$(node -p 'JSON.parse(require("fs").readFileSync("extension/chromium/manifest.json")).version')
mkdir -p "$output"
output=$(cd "$output" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

node scripts/build-extension.mjs safari
# Older versions of Xcode call the same tool a converter.
tool=safari-web-extension-packager
xcrun --find "$tool" > /dev/null 2>&1 || tool=safari-web-extension-converter
xcrun "$tool" extension/dist/safari --project-location "$work" --app-name "AxonDM for Safari" \
  --bundle-identifier com.axondm.AxonDM-for-Safari --swift --macos-only --copy-resources \
  --no-open --no-prompt --force

project=$(find "$work" -maxdepth 3 -name '*.xcodeproj' -print -quit)
[ -n "$project" ] || { echo "Xcode did not create a project" >&2; exit 1; }
xcodebuild -quiet -project "$project" -scheme "AxonDM for Safari" -configuration Release \
  -derivedDataPath "$work/build" -destination 'generic/platform=macOS' \
  MARKETING_VERSION="$version" CODE_SIGN_IDENTITY=- CODE_SIGN_STYLE=Manual DEVELOPMENT_TEAM= build

app="$work/build/Build/Products/Release/AxonDM for Safari.app"
[ -d "$app/Contents/PlugIns" ] || { echo "The app does not contain the extension" >&2; exit 1; }
# ditto keeps the signature intact; zip does not.
ditto -c -k --keepParent "$app" "$output/AxonDM-safari-app-$version.zip"
echo "Created $output/AxonDM-safari-app-$version.zip"
