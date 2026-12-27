// Puts the browser extensions together in extension/dist/<browser>.
//
//   node scripts/build-extension.mjs [chromium] [firefox] [safari]
//
// extension/chromium is the complete extension. The other folders hold only what differs:
// manifest.patch.json changes entries of the manifest (null removes one), and any other file
// replaces the file of the same name.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "extension");
const browsers = ["chromium", "firefox", "safari"];
const wanted = process.argv.slice(2);
const unknown = wanted.find((browser) => !browsers.includes(browser));
if (unknown) {
  console.error(`Unknown browser "${unknown}". Choose from: ${browsers.join(", ")}`);
  process.exit(1);
}

const readJson = (file) => JSON.parse(fs.readFileSync(file, "utf8"));
const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);

function patch(target, changes) {
  const result = { ...target };
  for (const [key, value] of Object.entries(changes)) {
    if (value === null) delete result[key];
    else result[key] = isObject(value) ? patch(isObject(result[key]) ? result[key] : {}, value) : value;
  }
  return result;
}

const source = path.join(root, "chromium");
for (const browser of wanted.length ? wanted : browsers) {
  const output = path.join(root, "dist", browser);
  fs.rmSync(output, { recursive: true, force: true });
  // Hidden files are leftovers of editors and systems.
  const filter = (file) => !path.basename(file).startsWith(".");
  fs.cpSync(source, output, { recursive: true, filter });
  let manifest = readJson(path.join(source, "manifest.json"));
  if (browser !== "chromium") {
    const own = path.join(root, browser);
    fs.cpSync(own, output, {
      recursive: true,
      filter: (file) => filter(file) && path.basename(file) !== "manifest.patch.json",
    });
    manifest = patch(manifest, readJson(path.join(own, "manifest.patch.json")));
    fs.writeFileSync(path.join(output, "manifest.json"), `${JSON.stringify(manifest, null, 2)}\n`);
  }
  console.log(`${browser} ${manifest.version}: ${path.relative(process.cwd(), output)}`);
}
