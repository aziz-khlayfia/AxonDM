<div align="center">

<img src="docs/images/logo.png" width="88" alt="">

# AxonDM

**A fast download manager for files and videos, with capture from your browser.**

Windows · macOS · Linux — Chrome · Edge · Brave · Opera · Firefox · Safari

[Features](#features) · [Get started](#get-started) · [Connect your browser](#connect-your-browser) · [Problems](#solving-problems) · [Development](#development)

<img src="docs/images/app.png" width="860" alt="AxonDM with a list of downloads and the details of one of them">

</div>

## Features

**Downloads**
- Up to 16 connections per download, with the progress of every part
- Pause, resume, and retry, also after a restart, if the server allows it
- A queue, a speed limit, and a folder for each type of file
- Never overwrites a file without asking

**Videos**
- A download button on videos that play in your browser, with the resolutions that really exist
- Supports the sites that [yt-dlp](https://github.com/yt-dlp/yt-dlp) knows, and many others through the video stream itself
- Works in the feeds of Facebook, Instagram, TikTok, X, Reddit, and YouTube
- Installs its helper programs for you, without administrator rights

**Everyday use**
- Starts with the computer if you like, and waits in the system tray
- Light and dark theme
- English, Arabic, Chinese, French, German, Hindi, Japanese, Portuguese, Russian, and Spanish

AxonDM does not bypass copy protection (DRM), and never reads your cookies unless you turn that on for a download.

## Get started

You need [Node.js](https://nodejs.org) 20.19+ or 22.12+, [pnpm](https://pnpm.io), [Rust](https://rustup.rs), and the system packages below.

<details>
<summary><b>Windows and macOS</b></summary>

Follow the Tauri instructions for [Windows](https://v2.tauri.app/start/prerequisites/#windows) or [macOS](https://v2.tauri.app/start/prerequisites/#macos).

</details>

<details>
<summary><b>Fedora, RHEL, CentOS</b></summary>

```sh
sudo dnf install webkit2gtk4.1-devel openssl-devel curl wget2 file glew-devel libX11-devel gtk3-devel libappindicator-gtk3-devel librsvg2-devel zenity
```

</details>

<details>
<summary><b>Ubuntu, Debian, Linux Mint</b></summary>

```sh
sudo apt update
sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file libssl-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev zenity
```

</details>

<details>
<summary><b>Arch Linux, Manjaro</b></summary>

```sh
sudo pacman -S --needed webkit2gtk-4.1 base-devel curl wget file openssl appmenu-gtk-module gtk3 libappindicator-gtk3 librsvg zenity
```

</details>

Then, in the project folder:

```sh
pnpm install        # once
pnpm tauri dev      # run the app
pnpm tauri build    # or create an installer for this computer
```

For videos, AxonDM also needs yt-dlp, FFmpeg, and a JavaScript runtime. Choose **Set up** in the app when it offers to install them.

## Connect your browser

<table>
<tr>
<td width="56%"><img src="docs/images/banner.png" alt="A playing video with the button Download video and a list of resolutions"></td>
<td width="44%"><img src="docs/images/popup.png" alt="The AxonDM menu in the browser with the videos of the page"></td>
</tr>
<tr>
<td align="center">The button on a playing video</td>
<td align="center">The menu in the toolbar</td>
</tr>
</table>

1. Start AxonDM.
2. Load the extension:

   | Browser | Steps |
   | --- | --- |
   | Chrome, Edge, Brave, Opera | Open `chrome://extensions`, turn on **Developer mode**, choose **Load unpacked**, and select `extension/chromium` |
   | Firefox 140+ | Run `pnpm extension`, open `about:debugging#/runtime/this-firefox`, choose **Load Temporary Add-on**, and select `extension/dist/firefox/manifest.json`. Firefox removes it when it closes |
   | Safari 18.4+ | Run `pnpm extension`, turn on **Show features for web developers** in the Advanced settings, choose **Add Temporary Extension** in the Developer settings, and select `extension/dist/safari` |

3. Allow the extension on the sites you want. In Chrome this is under **Details → Site access**.
4. Click the AxonDM icon in the toolbar. It should say **Connected to the app**.
5. Reload the pages that were already open.

Now play a video and use the button on it, or click any download link. The extension uses the language you chose in the app.

More about it: [The browser extension](docs/browser-extension.md)

## Solving problems

| Problem | What helps |
| --- | --- |
| The menu says **AxonDM is not running** | Start the app. **Start with the computer** in the settings keeps it ready |
| The menu says **AxonDM was updated** | Choose **Restart extension**, then reload your open pages |
| No button appears on a video | Let it play for a moment, then open the menu in the toolbar. It says why |
| A video needs you to be signed in | Turn on **This video needs my browser sign-in** in the download window and choose your browser |
| There is not enough space, or paused downloads are gone after a restart | Choose a folder on a disk in **Settings → Folders → Download parts**. On many Linux systems the default one is in memory |
| **Start with the computer** cannot be turned on | It needs the installed app, not `pnpm tauri dev` |

## Development

| Command | What it does |
| --- | --- |
| `pnpm tauri dev` | Runs the app and reloads it after changes |
| `pnpm dev` | Runs only the interface, for layout work. Downloads need the app |
| `pnpm extension` | Builds the extension for each browser in `extension/dist/` |
| `pnpm check:locales` | Checks the translations of the app and the extension |
| `cargo test --locked` in `src-tauri/` | Tests the download engine |

```text
src/                  Interface: React and TypeScript
  components/         Screens and controls
  locales/            Texts in every language
src-tauri/src/        App and download engine: Rust
extension/chromium/   Browser extension, shared by all browsers
extension/firefox/    Only what differs in Firefox
extension/safari/     Only what differs in Safari
scripts/              Build and check scripts
docs/                 The documents below
```

**To add a language,** copy `src/locales/en.ts` and `extension/chromium/_locales/en/messages.json`, translate both, add the language to the list in `src/i18n.tsx`, and run `pnpm check:locales`.

## Documentation

- [The browser extension](docs/browser-extension.md): what it captures, and what it never reads
- [How downloads work](docs/how-it-works.md): parts, resuming, videos, helper programs, and the source files
- [Releases](docs/releases.md): installers, signing, and the secrets they need
- [Contributor rules](agent.md): for people and AI agents who change the code
