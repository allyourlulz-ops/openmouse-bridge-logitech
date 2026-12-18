import assert from "node:assert/strict";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";

import { PLATFORM_ASSETS, buildLatest, changelogEntry, checkVersion, readUpstreams } from "./make-latest-json.mjs";

test("latest.json has the feed shape, with the -full zips under the two keys", () => {
  const dir = mkdtempSync(path.join(tmpdir(), "logi-latest-"));
  writeFileSync(path.join(dir, PLATFORM_ASSETS["windows-x86_64"]), "win");
  writeFileSync(path.join(dir, PLATFORM_ASSETS["linux-x86_64"]), "linux!");
  const latest = buildLatest({
    version: "1.0.5-logi.3",
    repo: "allyourlulz-ops/openmouse-bridge-logitech",
    assetsDir: dir,
    notes: "- n",
    now: new Date("2026-12-18T00:00:00Z"),
  });
  assert.deepEqual(Object.keys(latest), ["version", "notes", "pub_date", "platforms"]);
  assert.deepEqual(Object.keys(latest.platforms).sort(), ["linux-x86_64", "windows-x86_64"]);
  assert.equal(
    latest.platforms["windows-x86_64"].url,
    "https://github.com/allyourlulz-ops/openmouse-bridge-logitech/releases/download/v1.0.5-logi.3/openmouse-bridge-windows-x64-full.zip",
  );
  assert.equal(latest.platforms["linux-x86_64"].size, 6);
  assert.match(latest.platforms["linux-x86_64"].sha256, /^[0-9a-f]{64}$/);
});

test("only Logitech-build versions are released", () => {
  assert.equal(checkVersion("1.0.5-logi.3"), "1.0.5-logi.3");
  assert.equal(checkVersion("1.1.0-beta.2-logi.7"), "1.1.0-beta.2-logi.7");
  assert.throws(() => checkVersion("1.0.5"));
  assert.throws(() => checkVersion("v1.0.5-logi.3"));
});

test("notes come from the changelog entry", () => {
  const log = "# Changelog\n\n## 1.0.5-logi.3\n\n- a\n\n## 1.0.5-logi.2\n\n- b\n";
  assert.equal(changelogEntry(log, "1.0.5-logi.3"), "- a");
  assert.throws(() => changelogEntry(log, "1.0.5-logi.4"));
});

test("upstreams.env is read as KEY=value lines", () => {
  assert.deepEqual(readUpstreams("# c\nOPENLOGI_SHA=abc\nOPENMOUSE_BRIDGE_SHA=def\n"), {
    OPENLOGI_SHA: "abc",
    OPENMOUSE_BRIDGE_SHA: "def",
  });
});
