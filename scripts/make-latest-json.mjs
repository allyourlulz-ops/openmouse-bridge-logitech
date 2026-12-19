// Writes latest.json and notes.md for a Logitech-build release.
//
//   node scripts/make-latest-json.mjs <version> <repo> <assets-dir> <out-dir>
//
// latest.json has exactly the shape src/updater/feed.rs reads (and upstream's
// .github/scripts/make-release-files.mjs writes): version, notes, pub_date
// and, per platform key, the asset's URL, SHA-256 and size. The Logitech
// build publishes its flat `-full` zips under the Windows and Linux keys
// (feed::InstallKind::WindowsZip / LinuxZip) and nothing for macOS.
//
// notes.md is the version's CHANGELOG.md entry plus the upstream commits it
// was built from (packaging/logitech/upstreams.env).

import { createHash } from "node:crypto";
import { readFileSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const PLATFORM_ASSETS = {
  "windows-x86_64": "openmouse-bridge-windows-x64-full.zip",
  "linux-x86_64": "openmouse-bridge-linux-x64-full.zip",
};

export function checkVersion(version) {
  if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?-logi\.\d+$/.test(version)) {
    throw new Error(`${version} is not a Logitech-build version like 1.0.5-logi.3`);
  }
  return version;
}

/** The body of `## <version>` in a changelog, as upstream's script reads it. */
export function changelogEntry(changelog, version) {
  const lines = changelog.split(/\r?\n/);
  const heading = new RegExp(`^## \\[?${version.replace(/[.+-]/g, "\\$&")}\\]?(\\s|$)`);
  const start = lines.findIndex((line) => heading.test(line));
  if (start < 0) throw new Error(`CHANGELOG.md has no entry for ${version}`);
  const rest = lines.slice(start + 1);
  const end = rest.findIndex((line) => line.startsWith("## "));
  const body = (end < 0 ? rest : rest.slice(0, end)).join("\n").trim();
  if (!body) throw new Error(`CHANGELOG.md's entry for ${version} is empty`);
  return body;
}

export function readUpstreams(text) {
  const values = {};
  for (const line of text.split(/\r?\n/)) {
    const match = /^([A-Z_]+)=(.*)$/.exec(line.trim());
    if (match) values[match[1]] = match[2];
  }
  return values;
}

export function buildLatest({ version, repo, assetsDir, notes, now = new Date() }) {
  checkVersion(version);
  const tag = `v${version}`;
  const platforms = {};
  for (const [key, name] of Object.entries(PLATFORM_ASSETS)) {
    const file = path.join(assetsDir, name);
    let bytes;
    try {
      bytes = readFileSync(file);
    } catch {
      throw new Error(`the release is missing ${name}, which latest.json needs for ${key}`);
    }
    platforms[key] = {
      url: `https://github.com/${repo}/releases/download/${tag}/${name}`,
      sha256: createHash("sha256").update(bytes).digest("hex"),
      size: statSync(file).size,
    };
  }
  return { version, notes, pub_date: now.toISOString(), platforms };
}

function main() {
  const [version, repo, assetsDir, outDir] = process.argv.slice(2);
  if (!version || !repo || !assetsDir || !outDir) {
    console.error("usage: make-latest-json.mjs <version> <repo> <assets-dir> <out-dir>");
    process.exit(2);
  }
  const notes = changelogEntry(readFileSync("CHANGELOG.md", "utf8"), version);
  const upstreams = readUpstreams(readFileSync("packaging/logitech/upstreams.env", "utf8"));
  for (const key of ["OPENMOUSE_BRIDGE_SHA", "OPENLOGI_SHA", "OPENMOUSE_WEB_SHA"]) {
    if (!/^[0-9a-f]{40}$/.test(upstreams[key] ?? "")) throw new Error(`upstreams.env has no ${key}`);
  }
  const latest = buildLatest({ version, repo, assetsDir, notes });
  const footer = [
    "",
    "---",
    "",
    "Built from:",
    "",
    `- OpenMouse Bridge: [\`${upstreams.OPENMOUSE_BRIDGE_SHA}\`](https://github.com/${upstreams.OPENMOUSE_BRIDGE_REPO}/commit/${upstreams.OPENMOUSE_BRIDGE_SHA})`,
    `- OpenLogi: [\`${upstreams.OPENLOGI_SHA}\`](https://github.com/${upstreams.OPENLOGI_REPO}/commit/${upstreams.OPENLOGI_SHA})`,
    `- OpenMouse web panel: [\`${upstreams.OPENMOUSE_WEB_SHA}\`](https://github.com/${upstreams.OPENMOUSE_WEB_REPO}/commit/${upstreams.OPENMOUSE_WEB_SHA})`,
    "",
    "The control panel Bridge serves at http://127.0.0.1:17846/ is the OpenMouse web panel",
    "(`web-panel/`, AGPL-3.0-or-later; its source is in this repository). Bridge itself is MIT.",
    "",
    "Unofficial and untested on real hardware. `OpenMouseBridge-Logitech-*.zip` has both",
    "platforms; the `-full` zips are what the in-app updater installs.",
    "",
  ].join("\n");
  writeFileSync(path.join(outDir, "latest.json"), `${JSON.stringify(latest, null, 2)}\n`);
  writeFileSync(path.join(outDir, "notes.md"), `${notes}\n${footer}`);
  console.log(`wrote latest.json and notes.md for ${version}`);
}

if (process.argv[1] && fileURLToPath(import.meta.url) === path.resolve(process.argv[1])) {
  try {
    main();
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
}
