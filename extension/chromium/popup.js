const $ = (selector) => document.querySelector(selector);
const REFRESH_MS = 1500;

const readJson = (path) =>
  fetch(chrome.runtime.getURL(path), { cache: "no-store" })
    .then((response) => response.json())
    .catch(() => null);

/** After an update the browser reads this file from disk, but keeps running the old extension. */
const onDisk = await readJson("manifest.json");
const outdated = Boolean(onDisk) && onDisk.version !== chrome.runtime.getManifest().version;

/**
 * In the language of the app, or of the browser until the app was reachable once. Always read
 * from disk: right after an update the running extension does not know the new texts.
 */
const { language: appLanguage } = await chrome.storage.local.get("language");
async function readTexts() {
  const language = appLanguage || chrome.i18n.getUILanguage().split("-")[0];
  const folder = { pt: "pt_BR", zh: "zh_CN" }[language] ?? language;
  const [english, own] = await Promise.all(
    ["en", folder].map((name) => readJson(`_locales/${name}/messages.json`)),
  );
  return { ...english, ...own };
}
const texts = await readTexts();
const message = (key, value = "") =>
  texts[key]?.message.replace("$1", () => value) ?? chrome.i18n.getMessage(key, value);

// The tag names the language the texts are really in, also when the browser uses another one.
const languageTag = message("languageTag");
const isRtl = languageTag.startsWith("ar");
/** Keeps a site or a title in one piece inside of right-to-left text. */
const isolate = (value) => (isRtl ? `\u2068${value}\u2069` : value);
const t = (key, value) => message(key, value === undefined ? undefined : isolate(value));
document.documentElement.lang = languageTag.split("-u-")[0];
document.documentElement.dir = isRtl ? "rtl" : "ltr";
for (const element of document.querySelectorAll("[data-text]"))
  element.textContent = t(element.dataset.text);
for (const element of document.querySelectorAll("[data-label]"))
  element.title = element.ariaLabel = t(element.dataset.label);

const icons = {
  ready: "M12 4v12m-5-5 5 5 5-5M5 20h14",
  sending: "M12 3a9 9 0 1 0 9 9",
  sent: "m5 12 5 5L20 7",
  failed: "M12 4v12m-5-5 5 5 5-5M5 20h14",
};

let tab = null;
let site = "";
let enabled = true;
let offSites = [];
let shownOffSites = null;
let connected; // Undefined until the first check is done.
let reachable; // Whether the page runs our script, also undefined at first.
const videosByFrame = new Map();
const rows = new Map();

const cleanSite = (value) =>
  value
    .trim()
    .toLowerCase()
    .replace(/^[a-z]+:\/\//, "")
    .replace(/^www\./, "")
    .split(/[/:?#]/)[0];
/** The entry that turns this site off; it may be a parent domain. */
const offEntry = () =>
  offSites.find((entry) => site === entry || site.endsWith(`.${entry}`));

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

/** The single most useful thing to say when there are no videos to show. */
function currentMessage() {
  if (outdated)
    return [t("updatedTitle"), t("updatedText"), t("restart"), () => chrome.runtime.reload()];
  if (!enabled)
    return [t("offTitle"), t("offText"), t("turnOn"), () => setEnabled(true)];
  if (connected === false)
    return [t("notRunning"), t("missingText"), t("checkAgain"), refresh];
  if (!site)
    return [t("nothingTitle"), t("nothingText")];
  if (offEntry())
    return [t("siteOffTitle", site), t("siteOffText"), t("turnOnHere"), () => setSite(true)];
  if (reachable === false)
    return [t("reloadTitle"), t("reloadText"), t("reload"), reload];
  if (connected === undefined || reachable === undefined || videosByFrame.size === 0)
    return [t("looking"), ""];
  return [t("noVideosTitle"), t("noVideosText")];
}

/** The popup refreshes often; touching unchanged parts would lose focus and repeat announcements. */
function setText(element, text) {
  if (element.textContent !== text) element.textContent = text;
}

function render() {
  $("#power").checked = enabled;
  $("#status").dataset.state =
    connected === undefined ? "checking" : connected ? "connected" : "missing";
  setText(
    $("#status"),
    connected === undefined ? t("checkingApp") : connected ? t("connected") : t("appMissing"),
  );

  const usable = !outdated && enabled && connected && site && !offEntry() && reachable !== false;
  const videos = usable
    ? [...videosByFrame].flatMap(([frameId, list]) => list.map((video) => ({ ...video, frameId })))
    : [];
  // The video being watched is the one people look for.
  videos.sort((a, b) => Number(b.playing) - Number(a.playing));
  renderVideos(videos);

  $("#found").hidden = !videos.length;
  $("#message").hidden = Boolean(videos.length);
  const [title, text, action, run] = currentMessage();
  $("#message h2").textContent = title;
  $("#message p").textContent = text;
  $("#message button").hidden = !action;
  $("#message button").textContent = action ?? "";
  $("#message button").onclick = run ?? null;

  $("#site").hidden = !site || !enabled;
  const name = document.createElement("b");
  name.textContent = isolate(site);
  const [before, after] = message("captureOn", "\n").split("\n");
  if ($("#site-label").textContent !== before + name.textContent + after)
    $("#site-label").replaceChildren(before, name, after);
  $("#site-switch").checked = !offEntry();
  $("#off-count").textContent = offSites.length.toLocaleString(languageTag);
  if (shownOffSites !== offSites) renderOffSites();
}

function renderOffSites() {
  shownOffSites = offSites;
  $("#off-sites").replaceChildren(
    ...offSites.map((entry) => {
      const item = document.createElement("li");
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = t("turnOn");
      button.setAttribute("aria-label", t("turnOnSite", entry));
      button.onclick = () => saveOffSites(offSites.filter((other) => other !== entry));
      item.append(entry, button);
      return item;
    }),
  );
}

/** Rows are kept between refreshes, so focus and button states survive. */
function renderVideos(videos) {
  const keys = new Set(videos.map((video) => `${video.frameId}:${video.id}`));
  for (const [key, row] of rows)
    if (!keys.has(key)) {
      row.remove();
      rows.delete(key);
    }
  for (const video of videos) {
    const key = `${video.frameId}:${video.id}`;
    let row = rows.get(key);
    if (!row) {
      row = $("#video").content.firstElementChild.cloneNode(true);
      rows.set(key, row);
      $("#videos").append(row);
      row.querySelector("button").onclick = () => download(row, video);
      row.querySelector("img").onerror = (event) => (event.target.hidden = true);
      setRow(row, "ready");
    }
    // An embedded player only knows the title of its own frame.
    const title = (video.frameId ? tab.title : video.title) || t("videoOn", site);
    row.querySelector("b").textContent = title;
    row.querySelector("button").setAttribute("aria-label", t("downloadName", title));
    row.querySelector("time").textContent = formatDuration(video.duration);
    const image = row.querySelector("img");
    if (isPicture(video.thumbnail) && image.src !== video.thumbnail) {
      image.src = video.thumbnail;
      image.hidden = false;
    }
    row.dataset.detail = {
      available: (video.qualities || []).slice(0, 4).join(", "),
      "sign-in": t("signIn"),
      unavailable: t("unavailable"),
      protected: t("protected"),
      unsure: t("unsure"),
    }[video.state] ?? t("checking");
    const usable = ["available", "sign-in", "unsure"].includes(video.state);
    if (!usable) setRow(row, "blocked");
    else if (["ready", "blocked"].includes(row.dataset.state)) setRow(row, "ready");
  }
}

function setRow(row, state, text = row.dataset.detail ?? "") {
  row.dataset.state = state;
  setText(row.querySelector("small"), text);
  row.querySelector("button path").setAttribute("d", icons[state] ?? icons.ready);
}

const isPicture = (value) =>
  typeof value === "string" && /^(?:https:|data:image\/jpeg;base64,)/.test(value);

function formatDuration(seconds) {
  if (!(seconds > 0)) return "";
  const pad = (value) => String(Math.floor(value)).padStart(2, "0");
  const minutes = Math.floor(seconds / 60);
  return minutes < 60
    ? `${minutes}:${pad(seconds % 60)}`
    : `${Math.floor(minutes / 60)}:${pad(minutes % 60)}:${pad(seconds % 60)}`;
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

async function download(row, { id, frameId }) {
  if (row.dataset.state === "sending") return;
  setRow(row, "sending", t("sending"));
  const problem = await chrome.tabs
    .sendMessage(tab.id, { type: "axondm:send-video", id }, { frameId })
    .catch(() => t("reloadFirst"));
  if (problem) setRow(row, "failed", problem);
  else setRow(row, "sent", t("sentRow"));
}

async function setEnabled(value) {
  enabled = value;
  await chrome.storage.local.set({ enabled });
  refresh();
}

async function saveOffSites(next) {
  offSites = next;
  await chrome.storage.local.set({ excludedDomains: offSites });
  refresh();
}

const setSite = (on) =>
  saveOffSites(on ? offSites.filter((entry) => entry !== offEntry()) : [...offSites, site]);

function reload() {
  chrome.tabs.reload(tab.id);
  window.close();
}

async function refresh() {
  render();
  const [health, answer] = await Promise.all([
    chrome.runtime.sendMessage({ type: "axondm:bridge-status" }).catch(() => null),
    // Every frame reports its videos in a message of its own.
    site ? chrome.tabs.sendMessage(tab.id, { type: "axondm:list-videos" }).catch(() => false) : false,
  ]);
  // Somebody chose another language in the app.
  if (health?.language && health.language !== appLanguage) return location.reload();
  connected = health?.connected === true;
  reachable = answer === true;
  render();
}

chrome.runtime.onMessage.addListener((message, sender) => {
  if (message?.type !== "axondm:videos" || sender.tab?.id !== tab?.id) return;
  videosByFrame.set(sender.frameId, Array.isArray(message.videos) ? message.videos : []);
  render();
});

$("#power").onchange = (event) => setEnabled(event.target.checked);
$("#site-switch").onchange = (event) => setSite(event.target.checked);
$("#add-site").onsubmit = (event) => {
  event.preventDefault();
  const input = event.target.querySelector("input");
  const entry = cleanSite(input.value);
  if (entry && !offSites.includes(entry)) saveOffSites([...offSites, entry]);
  input.value = "";
};

const [stored, [active]] = await Promise.all([
  chrome.storage.local.get({ enabled: true, excludedDomains: [] }),
  chrome.tabs.query({ active: true, currentWindow: true }),
]);
enabled = stored.enabled !== false;
offSites = Array.isArray(stored.excludedDomains) ? stored.excludedDomains : [];
tab = active ?? null;
if (/^https?:/.test(tab?.url ?? "")) site = cleanSite(new URL(tab.url).hostname);
await refresh();
setInterval(refresh, REFRESH_MS);
