# The browser extension

[Back to the README](../README.md)

The extension finds downloads and videos in your browser and sends them to the AxonDM app. It talks only to the app on your own computer, at `127.0.0.1:17321`.

## Videos

1. **You play a video.** Paused videos and those you scroll past are ignored.
2. **The app checks it.** It tests the stream of the player by asking for one byte of the video, and asks yt-dlp about the page at the same time.
3. **The button appears** if the video can be downloaded, with the resolutions and sizes that really exist. Many sites offer just one. If the stream answers first, resolutions that yt-dlp finds are added a moment later.

The button shows its text for a few seconds, then shrinks to an icon until you point at it. If you hide it, it stays hidden until you reload the page.

If a video cannot be downloaded there is no button, and the menu says why.

### Feeds and unlisted sites

On Facebook, Instagram, TikTok, X, Reddit, and YouTube, the button downloads the video it sits on, also in a home feed. If the player does not reveal which post it belongs to, AxonDM asks you to open the video first.

On sites that yt-dlp does not know, or that refuse it, AxonDM uses the stream of that player.

### Videos that need a sign-in

Posts that only you or your friends can see need **This video needs my browser sign-in** in the download window, where you choose your browser. The app passes that choice to yt-dlp on your computer. The extension itself never reads or sends cookies.

## Files

Clicking a link to a file, or a link or button that the site marks as a download, opens a window in the app, where you can change the name and the folder first. AxonDM takes the name from the browser, then from the server, then from the address.

A button that only says "Download" is left to the site, because it often leads to another page. Downloads that a site starts itself are caught through the browser's list of downloads. Safari has no such list, so only clicked links and videos are captured there. A tiny file may be complete before AxonDM can take it over; it then stays in the browser's download folder. You can also right-click a link or a video and choose **Send media or link to AxonDM**.

Files behind a sign-in cannot be downloaded this way, because AxonDM never copies the cookies of a site. It shows an error instead of saving the sign-in page.

## The menu in the toolbar

It lists every video played on the page, also those in embedded players and those whose button you hid. It shows whether the app is running, and turns capture on or off everywhere or for one site.

## Language

The extension uses the language of the app, and changes with it. Until it has reached the app once, it uses the language of the browser. The name in the browser's own list of extensions always follows the browser.

## Privacy

The extension looks at the addresses and types of media that a page loads. It does not read their contents, your cookies, or authorization headers. Found addresses stay on your computer; they go to the app only when a video that you play is checked or when you download something.

## After an update

Browsers keep running the old extension until it restarts. The menu then says **AxonDM was updated**: choose **Restart extension** and reload your open pages. If you use the ZIP file from a release, first replace the files in its folder with those of the new ZIP file. If you use the source code with Firefox or Safari, run `pnpm extension` first.
