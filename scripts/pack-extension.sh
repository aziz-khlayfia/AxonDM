#!/usr/bin/env bash
# Packs the extension of every browser into a ZIP file. With the matching keys it also creates a
# CRX file for Chromium and a signed XPI file for Firefox.
#
#   scripts/pack-extension.sh [output folder]
#
# AMO_JWT_ISSUER and AMO_JWT_SECRET are API keys of addons.mozilla.org. With them the Firefox
# extension is uploaded to Mozilla for signing, without being listed in the store.
# EXTENSION_KEY holds the private key itself (PEM). The key decides the ID of the extension, so
# always use the same one: with another key browsers see a second, unrelated extension.
set -euo pipefail

cd "$(dirname "$0")/.."
output=${1:-release}
version=$(node -p 'JSON.parse(require("fs").readFileSync("extension/chromium/manifest.json")).version')
name="AxonDM-chromium-$version"
notice() { if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::warning::$1"; else echo "$1"; fi; }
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

# Private files are only kept in a private folder.
umask 077
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

if [ -n "${AMO_JWT_ISSUER:-}" ] && [ -n "${AMO_JWT_SECRET:-}" ]; then
  # Mozilla signs every version once, so a repeated release must not fail here.
  # The signing tool has no use for the Chromium key, so it does not get to see it.
  if env -u EXTENSION_KEY WEB_EXT_API_KEY="$AMO_JWT_ISSUER" WEB_EXT_API_SECRET="$AMO_JWT_SECRET" \
    npx --yes web-ext@10.10.0 sign --channel unlisted \
    --source-dir extension/dist/firefox --artifacts-dir "$work/firefox"; then
    install -m 644 "$work"/firefox/*.xpi "$output/AxonDM-firefox-$version.xpi"
    echo "Created $output/AxonDM-firefox-$version.xpi"
  else
    notice "No XPI file: Mozilla did not sign version $version. It signs each version only once."
  fi
else
  notice "No XPI file: the secrets AMO_JWT_ISSUER and AMO_JWT_SECRET are not set. docs/releases.md explains them."
fi

if [ -z "${EXTENSION_KEY:-}" ]; then
  notice "No CRX file: the secret EXTENSION_KEY is not set. docs/releases.md explains how to create it."
  exit 0
fi

chrome=""
for candidate in google-chrome google-chrome-stable chromium chromium-browser; do
  if command -v "$candidate" > /dev/null; then chrome=$candidate; break; fi
done
[ -n "$chrome" ] || { echo "Chrome or Chromium is needed to create a CRX file" >&2; exit 1; }

printf '%s\n' "$EXTENSION_KEY" > "$work/key.pem"
cp -r extension/dist/chromium "$work/$name"
# Chrome also prints harmless messages, so the resulting file decides whether it worked.
timeout 60 "$chrome" --user-data-dir="$work/profile" --no-first-run \
  --pack-extension="$work/$name" --pack-extension-key="$work/key.pem" > "$work/log" 2>&1 || true
if [ "$(head -c 4 "$work/$name.crx" 2>/dev/null)" != "Cr24" ]; then
  echo "Chrome could not create the CRX file:" >&2
  cat "$work/log" >&2
  exit 1
fi
install -m 644 "$work/$name.crx" "$output/$name.crx"
echo "Created $output/$name.crx"
