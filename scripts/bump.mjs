// Sube la version en todos los lugares donde vive (ver "Versions" en CLAUDE.md).
//
//   npm run bump 3.23.0          Ethereon
//   npm run bump etherm 0.23.0   Etherm
//
// Solo escribe si encuentra cada lugar la cantidad justa de veces y todos con la misma version. No
// hace el commit ni el tag.
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const V = String.raw`(\d+\.\d+\.\d+)`;
const lock = (name) => new RegExp(String.raw`(\[\[package\]\]\r?\nname = "${name}"\r?\nversion = ")${V}`, "g");
const cargo = new RegExp(`^(version = ")${V}`, "gm");
const json = new RegExp(`^(  "version": ")${V}`, "gm");

const PLACES = {
  ethereon: [
    ["apps/desktop/package.json", json],
    ["apps/desktop/src-tauri/tauri.conf.json", json],
    ["apps/desktop/src-tauri/Cargo.toml", cargo],
    ["crates/ethereon-core/Cargo.toml", cargo],
    ["Cargo.lock", lock("ethereon")],
    ["Cargo.lock", lock("ethereon-core")],
    ["package-lock.json", new RegExp(String.raw`("name": "@ethereon/desktop",\s*"version": ")${V}`, "g")],
  ],
  etherm: [
    ["apps/etherm/Cargo.toml", cargo],
    ["Cargo.lock", lock("etherm")],
  ],
};

const args = process.argv.slice(2);
const version = args.pop() ?? "";
const app = args.pop() ?? "ethereon";
const fail = (m) => {
  console.error(m);
  process.exit(1);
};
if (!PLACES[app] || args.length || !/^\d+\.\d+\.\d+$/.test(version)) fail("Usage: npm run bump [etherm] X.Y.Z");

const root = fileURLToPath(new URL("..", import.meta.url));
const files = new Map();
const old = new Set();
for (const [path, re] of PLACES[app]) {
  const text = files.get(path) ?? readFileSync(root + path, "utf8");
  const found = [...text.matchAll(re)];
  if (found.length !== 1) fail(`${path}: found the version ${found.length} times, expected 1. Nothing was changed.`);
  old.add(found[0][2]);
  files.set(path, text.replace(re, `$1${version}`));
}
if (old.size !== 1) fail(`The versions do not match (${[...old].join(", ")}). Nothing was changed.`);
const [from] = old;
const n = (v) => v.split(".").map(Number);
const newer = n(version).reduce((r, x, i) => r || x - n(from)[i], 0) > 0;
if (!newer) fail(`${version} is not newer than ${from}. Nothing was changed.`);
for (const [path, text] of files) writeFileSync(root + path, text);
console.log(`${app} ${from} -> ${version} (${files.size} files)`);
