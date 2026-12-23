// Puts OpenConnect for the Mac app into target/openconnect/bin, with every
// library that it needs, so that the app runs on a Mac without Homebrew. The
// licenses go into target/openconnect/licenses. build-macos.sh runs it.
//
// OpenConnect itself comes from build-macos.sh, and the other libraries from
// `brew install openconnect`. They get new places to look for each other, and
// a new signature because that changes the files.
//
// Homebrew has other files for each version of macOS, and the app then needs
// that version too. target/openconnect/macos.json tells it to Tauri.

import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import { basename, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const here = fileURLToPath(new URL(".", import.meta.url));
const root = join(here, "../..");
const out = join(root, "target/openconnect");
const bin = join(out, "bin");
const licenses = join(out, "licenses");
/** Without an Apple account, "-" signs for no one in particular. */
const identity = process.env.APPLE_SIGNING_IDENTITY ?? "-";

const run = (tool, ...args) => execFileSync(tool, args, { encoding: "utf8" });
const brew = run("brew", "--prefix").trim();
const cellar = fs.realpathSync(join(brew, "Cellar"));

/** The libraries that a file loads. The first line is the file itself. */
function needs(file) {
  const lines = run("otool", "-L", file).trim().split("\n").slice(1);
  return lines.map((line) => line.trim().split(" (")[0]);
}

/** Apple's own libraries are on every Mac. */
const isApple = (path) => path.startsWith("/usr/lib/") || path.startsWith("/System/");

function newerThan(version, other) {
  return version.localeCompare(other, "en", { numeric: true }) > 0;
}

// Both folders hold nothing but the last result of this script.
for (const folder of [bin, licenses]) {
  fs.rmSync(folder, { recursive: true, force: true });
  fs.mkdirSync(folder, { recursive: true });
}

const built = join(out, "macos");
const queue = [join(built, "libopenconnect.5.dylib")];
const packages = new Map();
const done = new Set();
let oldest = "11.0"; // the first one for these processors
while (queue.length > 0) {
  const source = queue.shift();
  const name = basename(source);
  if (done.has(name)) continue;
  done.add(name);

  const real = fs.realpathSync(source);
  if (!real.startsWith(built)) {
    const [formula, version] = relative(cellar, real).split("/");
    if (formula === ".." || !version) throw new Error(`${source} does not come from Homebrew`);
    packages.set(formula, join(cellar, formula, version));
  }

  const file = join(bin, name);
  fs.copyFileSync(real, file);
  fs.chmodSync(file, 0o755);
  const minimum = run("otool", "-l", file).match(/minos (\S+)/)?.[1];
  if (!minimum) throw new Error(`${name} does not say which macOS it needs`);
  if (newerThan(minimum, oldest)) oldest = minimum;
  const changes = ["-id", `@rpath/${name}`];
  for (const path of needs(file)) {
    if (isApple(path) || basename(path) === name) continue;
    if (!path.startsWith("/")) throw new Error(`${name} needs ${path}, which has no fixed place`);
    changes.push("-change", path, `@loader_path/${basename(path)}`);
    queue.push(path);
  }
  execFileSync("install_name_tool", [...changes, file], { stdio: ["ignore", "inherit", "pipe"] });
  execFileSync("codesign", ["--force", "--sign", identity, file], { stdio: "pipe" });
}

// The licenses allow this as long as people get the texts and the sources.
const sources = [...packages].sort().map(([formula, folder]) => {
  const texts = fs.readdirSync(folder).filter((name) => /^(COPYING|LICEN[CS]E|AUTHORS)/i.test(name));
  if (texts.length === 0) throw new Error(`${formula} has no license text`);
  fs.mkdirSync(join(licenses, formula));
  for (const name of texts) fs.copyFileSync(join(folder, name), join(licenses, formula, name));
  const { packages } = JSON.parse(fs.readFileSync(join(folder, "sbom.spdx.json"), "utf8"));
  const parts = packages.filter(({ SPDXID }) => /-src$|^SPDXRef-Patch-/.test(SPDXID));
  if (parts.length === 0) throw new Error(`${formula} does not say where its source is`);
  return [formula, ...parts.map((part) => `  ${part.downloadLocation}`)].join("\n");
});
const tree = join(out, "source/openconnect-9.21");
const patches = fs.readdirSync(here).filter((name) => name.endsWith(".patch"));
fs.mkdirSync(join(licenses, "openconnect"));
const texts = ["COPYING.LGPL", "AUTHORS"].map((name) => join(tree, name));
for (const file of [...texts, ...patches.map((name) => join(here, name))]) {
  fs.copyFileSync(file, join(licenses, "openconnect", basename(file)));
}
sources.push(
  "openconnect, with the patches in its folder here\n" +
    "  https://www.infradead.org/openconnect/download/openconnect-9.21.tar.gz",
);
fs.writeFileSync(
  join(licenses, "SOURCES.txt"),
  "HarborTerm uses these libraries as separate files, and you may replace them. " +
    `Their licenses are in\nthe folders next to this file. Their sources are here:\n\n${sources.join("\n\n")}\n`,
);

const config = { bundle: { macOS: { minimumSystemVersion: oldest } } };
fs.writeFileSync(join(out, "macos.json"), `${JSON.stringify(config, null, 2)}\n`);

for (const name of [...done].sort()) console.log(name);
console.log(`Needs macOS ${oldest} or newer.`);
