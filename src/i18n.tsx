import { Fragment, ReactNode } from "react";
import { ar } from "./locales/ar";
import { de } from "./locales/de";
import { en, Locale, MessageKey } from "./locales/en";
import { es } from "./locales/es";
import { fr } from "./locales/fr";
import { hi } from "./locales/hi";
import { ja } from "./locales/ja";
import { pt } from "./locales/pt";
import { ru } from "./locales/ru";
import { zh } from "./locales/zh";

type Language = { name: string; messages: Locale; rtl?: boolean; /** For dates and numbers. */ tag?: string };

/** Every language calls itself by its own name, so people find theirs in any interface. */
const languages: Record<string, Language> = {
  en: { name: "English", messages: en },
  ar: { name: "العربية", messages: ar, rtl: true, tag: "ar-u-nu-latn" },
  de: { name: "Deutsch", messages: de },
  es: { name: "Español", messages: es },
  fr: { name: "Français", messages: fr },
  hi: { name: "हिन्दी", messages: hi, tag: "hi-u-nu-latn" },
  ja: { name: "日本語", messages: ja },
  pt: { name: "Português (Brasil)", messages: pt, tag: "pt-BR" },
  ru: { name: "Русский", messages: ru },
  zh: { name: "简体中文", messages: zh, tag: "zh-CN" },
};
export const languageChoices = Object.entries(languages).map(([value, { name }]) => ({ value, label: name }));

const systemLanguage = () =>
  navigator.languages.map((tag) => tag.toLowerCase().split("-")[0]).find((code) => code in languages) ?? "en";

let language = languages.en;
let languageCode = "en";
let locale = "en";
let plurals = new Intl.PluralRules(locale);

/** Texts are looked up while rendering, so render the app again after calling this. */
export function setLanguage(setting: string) {
  const code = setting in languages ? setting : systemLanguage();
  language = languages[code];
  languageCode = code;
  locale = language.tag ?? code;
  plurals = new Intl.PluralRules(locale);
  document.documentElement.lang = code;
  document.documentElement.dir = language.rtl ? "rtl" : "ltr";
}
setLanguage("system");

export const isRtl = () => !!language.rtl;
/** The language on screen, also when the setting is "system". */
export const currentLanguage = () => languageCode;
export const currentLocale = () => locale;

/** Keeps names and paths in one piece inside of right-to-left text. */
const isolate = (text: string) => (language.rtl && text ? `\u2068${text}\u2069` : text);
/** For values that always read from left to right, such as "1.5 MB/s". */
const leftToRight = (text: string) => (language.rtl ? `\u2066${text}\u2069` : text);

type Params = Record<string, string | number>;

function find(key: MessageKey, count?: string | number) {
  const message = language.messages[key];
  return typeof message === "string" ? message : (message[plurals.select(Number(count))] ?? message.other);
}

export const number = (value: number, digits?: number) =>
  value.toLocaleString(locale, digits === undefined ? undefined : { minimumFractionDigits: digits, maximumFractionDigits: digits });

export function t(key: MessageKey, params: Params = {}): string {
  return find(key, params.count).replace(/\{(\w+)\}/g, (placeholder, name: string) => {
    const value = params[name];
    if (value === undefined) return placeholder;
    return typeof value === "number" ? number(value) : isolate(value);
  });
}

/** Like `t`, for messages with an element inside, such as a bold name. */
export function rich(key: MessageKey, params: Record<string, ReactNode>, count?: number): ReactNode {
  return find(key, count).split(/\{(\w+)\}/).map((part, index) => (
    <Fragment key={index}>{index % 2 ? (part === "count" && count !== undefined ? number(count) : params[part]) : part}</Fragment>
  ));
}

/** The name of a value from the engine, such as a status. The value itself never changes. */
export const nameOf = (group: "status" | "filter" | "category", value: string) => {
  const key = `${group}.${value}`;
  return key in en ? t(key as MessageKey) : value;
};

export const list = (names: string[]) => new Intl.ListFormat(locale, { type: "conjunction" }).format(names);

export const percentage = (value: number) => leftToRight(`${value}%`);

function size(n: number, digits: [number, number, number] = [1, 1, 2]) {
  const [key, value, places]: [MessageKey, number, number] =
    n < 1024 ? ["unit.b", n, 0]
      : n < 1024 ** 2 ? ["unit.kb", n / 1024, digits[0]]
        : n < 1024 ** 3 ? ["unit.mb", n / 1024 ** 2, digits[1]]
          : ["unit.gb", n / 1024 ** 3, digits[2]];
  return find(key).replace("{value}", number(value, places));
}
const perSecond = (amount: string) => leftToRight(find("unit.perSecond").replace("{size}", amount));

export const bytes = (n = 0) => leftToRight(size(n));
export const wholeMegabytes = (n: number) => leftToRight(find("unit.mb").replace("{value}", number(Math.round(n / 1024 ** 2))).replace(" ", "\u00a0"));
export const speedStr = (bps?: number) =>
  bps ? perSecond(bps < 1024 ** 2 ? find("unit.kb").replace("{value}", number(bps / 1024, 0)) : size(bps, [0, 1, 2])) : "—";
export const speedLimitLabel = (bps: number) =>
  bps ? perSecond(find("unit.mb").replace("{value}", number(bps / 1024 ** 2))) : t("settings.unlimited");

export function formatEta(seconds?: number): string {
  if (!seconds || seconds <= 0) return "";
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  if (hours) return t("time.hours", { hours, minutes });
  if (minutes) return t("time.minutes", { minutes, seconds: Math.round(seconds % 60) });
  return t("time.seconds", { seconds: Math.round(seconds) });
}

export function formatDate(time: number): string {
  if (!time) return "";
  const date = new Date(time);
  return date.toDateString() === new Date().toDateString()
    ? t("time.today", { time: date.toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit" }) })
    : date.toLocaleDateString(locale, { dateStyle: "medium" });
}
