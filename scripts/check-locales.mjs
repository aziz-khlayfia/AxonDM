// Compares every language of the app and the extension with the English texts: same keys, same
// {placeholders}, and all the plural forms its grammar needs. Run with `pnpm check:locales`.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const folder = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "src", "locales");
const load = async (code) => (await import(path.join(folder, `${code}.ts`)))[code];
const placeholders = (text) => [...new Set(text.match(/\{\w+\}/g) ?? [])].sort().join();
const forms = (message) => (typeof message === "string" ? { other: message } : message);

const english = await load("en");
const problems = [];
for (const file of fs.readdirSync(folder).sort()) {
  const code = path.basename(file, ".ts");
  const messages = await load(code);
  const report = (key, problem) => problems.push(`${code} ${key}: ${problem}`);
  for (const key of Object.keys(messages)) if (!(key in english)) report(key, "is not a message");
  for (const [key, original] of Object.entries(english)) {
    const message = messages[key];
    if (!message) {
      report(key, "is missing");
      continue;
    }
    if (typeof message !== typeof original) {
      report(key, "must have plural forms exactly where English has them");
      continue;
    }
    if (typeof message !== "string") {
      const needed = new Intl.PluralRules(code).resolvedOptions().pluralCategories;
      const missing = needed.filter((form) => !message[form]);
      if (missing.length) report(key, `needs the plural form ${missing.join(", ")}`);
    }
    const expected = placeholders(forms(original).other);
    for (const [form, text] of Object.entries(forms(message))) {
      // "One file" may leave out the number.
      const found = placeholders(text);
      const relaxed = expected.split(",").filter((name) => name !== "{count}").join();
      if (!text.trim()) report(key, `${form} is empty`);
      if (found !== expected && !(form !== "other" && found === relaxed))
        report(key, `${form} has ${found || "no placeholders"} instead of ${expected || "none"}`);
    }
  }
}

// The extension uses the format of the browsers, whose placeholders are $1, $2, and so on.
const chromium = path.join(folder, "..", "..", "extension", "chromium");
const extensionLocales = path.join(chromium, "_locales");
const loadExtension = (code) => JSON.parse(fs.readFileSync(path.join(extensionLocales, code, "messages.json"), "utf8"));
const values = (text) => (text?.match(/\$\d/g) ?? []).sort().join();
const extensionEnglish = loadExtension("en");
const scripts = ["content.js", "popup.js", "popup.html", "worker.js", "manifest.json"]
  .map((file) => fs.readFileSync(path.join(chromium, file), "utf8")).join("\n");
for (const key of Object.keys(extensionEnglish))
  if (!scripts.includes(`"${key}"`) && !scripts.includes(`__MSG_${key}__`)) problems.push(`extension ${key}: is not used`);
const used = [...scripts.matchAll(/(?:\bt\(|getMessage\(|\bmessage\(|data-(?:text|label)=|\btexts\.)"?(\w+)"?/g)].map((match) => match[1]);
for (const key of new Set(used))
  if (!(key in extensionEnglish) && !["element", "key", "newValue"].includes(key)) problems.push(`extension ${key}: does not exist`);
const extensionCodes = fs.readdirSync(extensionLocales);
for (const code of extensionCodes) {
  const messages = loadExtension(code);
  for (const key of new Set([...Object.keys(extensionEnglish), ...Object.keys(messages)]))
    if (!messages[key]?.message?.trim()) problems.push(`extension ${code} ${key}: is missing`);
    else if (!extensionEnglish[key]) problems.push(`extension ${code} ${key}: is not a message`);
    else if (values(messages[key].message) !== values(extensionEnglish[key].message)) problems.push(`extension ${code} ${key}: has other placeholders`);
}
const languageOf = (code) => code.split("_")[0];
const appLanguages = fs.readdirSync(folder).map((file) => path.basename(file, ".ts")).sort().join();
if (extensionCodes.map(languageOf).sort().join() !== appLanguages) problems.push("The app and the extension have different languages");

if (problems.length) {
  console.error(problems.join("\n"));
  process.exit(1);
}
console.log(`${fs.readdirSync(folder).length} languages, ${Object.keys(english).length} messages each, and ${Object.keys(extensionEnglish).length} in the extension`);
