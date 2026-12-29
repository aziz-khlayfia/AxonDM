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
| Chromium browsers | all | extension as `.zip` |
| Firefox | 140 or newer | extension as `.zip` |
| Safari | 18.4 or newer | extension as `.zip` |

## Signing

Everything below is optional. Without a secret, the release simply leaves that signature or file out.

| Secret | Used for |
| --- | --- |
| `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY` | signing the macOS app |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | notarizing the macOS app |

### Browser extensions

Run `scripts/pack-extension.sh` to package `AxonDM-chromium-<version>.zip`, `AxonDM-firefox-<version>.zip`, and `AxonDM-safari-<version>.zip` into `release/`.

### Safari extension

Safari only installs extensions that are inside an app. `scripts/build-safari-app.sh` builds one on a Mac with Xcode. Without a paid Apple developer certificate it is only useful for testing.

### macOS and Windows apps

The macOS build is signed only locally unless the secrets `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, and `APPLE_SIGNING_IDENTITY` exist (and `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` for notarization). Windows installers are not signed. Both systems warn before the first start of such files.
