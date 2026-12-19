// Fails when the local panel build still carries something remote-only:
// an analytics or Google Fonts host, a GitHub API call, or a service worker.
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";

const dist = process.argv[2] ?? new URL("../dist", import.meta.url).pathname;
const forbidden = [
  /posthog\.com/,
  /posthog-js/,
  /fonts\.googleapis\.com/,
  /fonts\.gstatic\.com/,
  /api\.github\.com/,
];
const problems = [];
let files = 0;
function walk(dir) {
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) {
      walk(path);
      continue;
    }
    files += 1;
    if (!/\.(html|js|css|json|webmanifest)$/.test(name)) continue;
    const text = readFileSync(path, "utf8");
    for (const pattern of forbidden) {
      if (pattern.test(text)) problems.push(`${relative(dist, path)}: ${pattern}`);
    }
  }
}
walk(dist);
for (const required of ["index.html", "theme-init.js"]) {
  try {
    statSync(join(dist, required));
  } catch {
    problems.push(`missing ${required}`);
  }
}
for (const unwanted of ["sw.js", "server/index.js", "_headers"]) {
  try {
    statSync(join(dist, unwanted));
    problems.push(`unexpected ${unwanted}`);
  } catch {
    // absent, as it should be
  }
}
const index = readFileSync(join(dist, "index.html"), "utf8");
if (!/jetbrains-mono[^"]*\.css|\/assets\/[^"]+\.css/.test(index)) problems.push("index.html links no bundled stylesheet");
if (problems.length > 0) {
  console.error(`local panel check failed:\n  ${problems.join("\n  ")}`);
  process.exit(1);
}
console.log(`local panel check passed: ${files} files in ${dist}`);
