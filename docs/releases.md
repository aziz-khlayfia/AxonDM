# Releases

[Back to the README](../README.md)

## Making a release

Every push to `main` that changes more than the documentation builds a **draft** release through [`release.yml`](../.github/workflows/release.yml); you can also start it by hand on the **Actions** page. Check the draft on GitHub, then publish it yourself. Another push renews the draft of the same version. A published version is never changed: raise `version` in `src-tauri/tauri.conf.json` to release again.

## Files in a release

| System | Processors | Files |
| --- | --- | --- |
| Windows 10 and 11 | x64, ARM64, 32-bit | `-setup.exe`, `.msi` |
| macOS 11 or newer | Apple Silicon, Intel | `.dmg` |
| Linux with glibc 2.35 or newer | x64, ARM64 | `.deb`, `.rpm`, `.AppImage` |
| Chromium browsers | all | extension as `.zip`, and as `.crx` with a signing key |
| Firefox | 140 or newer | extension as `.zip`, and as `.xpi` signed by Mozilla with API keys |
| Safari | 18.4 or newer | extension as `.zip`, and inside an unsigned macOS app |

## Signing

Everything below is optional. Without a secret, the release simply leaves that signature or file out.

| Secret | Used for |
| --- | --- |
| `EXTENSION_KEY` | the `.crx` file for Chromium browsers |
| `AMO_JWT_ISSUER`, `AMO_JWT_SECRET` | the signed `.xpi` file for Firefox |
| `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY` | signing the macOS app |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | notarizing the macOS app |

### Chromium extension

The `.crx` file needs a private key that always stays the same, because the key decides the ID of the extension. Create it once, keep a safe copy outside the repository, and store it as a secret:

```sh
openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out axondm-extension.pem
gh secret set EXTENSION_KEY < axondm-extension.pem
```

To pack the extension on your computer, run `EXTENSION_KEY="$(cat axondm-extension.pem)" scripts/pack-extension.sh`. Chrome and Edge on Windows and macOS refuse `.crx` files from outside their stores, so people there unpack the `.zip` and use **Load unpacked**, or install from a store once it is published there.

### Firefox extension

Firefox only installs extensions that Mozilla signed. Create API keys at [addons.mozilla.org](https://addons.mozilla.org/developers/addon/api/key/) and store them as the secrets `AMO_JWT_ISSUER` and `AMO_JWT_SECRET`; each release then uploads the Firefox extension to Mozilla for signing, without listing it in the store. Mozilla signs each version once, so raise the version of the extension with every change.

### Safari extension

Safari only installs extensions that are inside an app. `scripts/build-safari-app.sh` builds one on a Mac with Xcode. Without a paid Apple developer certificate it is only useful for testing.

### macOS and Windows apps

The macOS build is signed only locally unless the secrets `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, and `APPLE_SIGNING_IDENTITY` exist (and `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` for notarization). Windows installers are not signed. Both systems warn before the first start of such files.
