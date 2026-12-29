#!/usr/bin/env bash
# Packs the extension of every browser into a ZIP file.
#
#   scripts/pack-extension.sh [output folder]
set -euo pipefail

cd "$(dirname "$0")/.."
output=${1:-release}
version=$(node -p 'JSON.parse(require("fs").readFileSync("extension/chromium/manifest.json")).version')
mkdir -p "$output"
output=$(cd "$output" && pwd)

node scripts/build-extension.mjs
for script in extension/dist/*/*.js; do node --check "$script"; done

for browser in chromium firefox safari; do
  archive="$output/AxonDM-$browser-$version.zip"
  rm -f "$archive"
  (cd "extension/dist/$browser" && zip -qr -X "$archive" .)
  echo "Created $archive"
done
