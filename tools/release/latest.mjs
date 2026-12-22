// Writes latest.json, the file that tells every HarborTerm about a new version.
//
//   node tools/release/latest.mjs FOLDER TAG
//
// FOLDER has the packages for the updates, each with its signature next to it.

import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const [folder, tag] = process.argv.slice(2);
const read = (file) => JSON.parse(readFileSync(join("apps/desktop", file), "utf8"));
const { version } = read("package.json");
if (tag !== `v${version}`) throw new Error(`The tag is ${tag}, but the app has version ${version}.`);
if (!read("src-tauri/tauri.conf.json").plugins.updater.pubkey) {
  throw new Error("Without the public key in tauri.conf.json, this version could never update itself.");
}

const files = readdirSync(folder);
const endings = { "windows-x86_64": "-setup.exe", "darwin-aarch64": ".app.tar.gz" };
const platforms = {};
for (const [platform, ending] of Object.entries(endings)) {
  const found = files.filter((file) => file.endsWith(ending));
  if (found.length !== 1) throw new Error(`There are ${found.length} files with ${ending}.`);
  platforms[platform] = {
    signature: readFileSync(join(folder, `${found[0]}.sig`), "utf8"),
    url: `https://github.com/PseudoPort/HarborTerm/releases/download/${tag}/${found[0]}`,
  };
}
writeFileSync(join(folder, "latest.json"), JSON.stringify({ version, platforms }, null, 2));
