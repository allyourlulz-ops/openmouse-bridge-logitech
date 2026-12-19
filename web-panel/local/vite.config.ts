/**
 * Build of the OpenMouse web panel that OpenMouse Bridge (Logitech build)
 * serves itself on its loopback port. It is upstream's build
 * (../vite.config.ts) with everything remote-only taken out:
 *
 * - no analytics: posthog-js is replaced by a no-op (stubs/posthog.ts) and
 *   VITE_POSTHOG_* are never set;
 * - no service worker (stubs/register-sw.ts) and no Cloudflare Pages shim;
 * - fonts bundled: the Google Fonts links in index.html are replaced by
 *   JetBrains Mono from fonts/ (OFL);
 * - no release checks: Bridge updates itself (stubs/updates.ts), and its
 *   releases link points at this build's repository;
 * - news and the firmware manifest are read from the panel's own copies,
 *   not jsDelivr; the GitHub star count is not fetched;
 * - no canonical/OpenGraph tags pointing at openmouse.app.
 *
 * `check-dist.mjs` fails the build if an analytics, Google Fonts or GitHub
 * API host is still in the output. Bridge serves the result with its own
 * Content-Security-Policy (src/local_panel.rs).
 */
import { defineConfig, mergeConfig, type Plugin, type UserConfig } from "vite";
import { rmSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

import upstream from "../vite.config.ts";

const here = fileURLToPath(new URL(".", import.meta.url));
const root = resolve(here, "..");

/** Upstream files the local build swaps for its own. */
const replacedModules: Record<string, string> = {
  "src/platform/register-sw.ts": resolve(here, "stubs/register-sw.ts"),
  "src/features/bridge/updates.ts": resolve(here, "stubs/updates.ts"),
};

/** Exact source edits, by file. A miss is reported (the dist check still guards). */
const sourceEdits: Array<{ file: string; find: string; replace: string }> = [
  {
    file: "src/features/news/news.ts",
    find: "\"https://cdn.jsdelivr.net/gh/OpenMouse-Project/openmouse@main/public/news.json\"",
    replace: "\"/news.json\"",
  },
  {
    file: "src/device/firmware-updates.ts",
    find: "\"https://cdn.jsdelivr.net/gh/OpenMouse-Project/openmouse@main/public/firmware-manifest.json\"",
    replace: "\"/firmware-manifest.json\"",
  },
  {
    // "Bridge releases" points at this build's releases, not upstream's.
    file: "src/features/bridge/BridgeStatus.tsx",
    find: "\"OpenMouse-Project/OpenMouse-Bridge\"",
    replace: "\"allyourlulz-ops/openmouse-bridge-logitech\"",
  },
  {
    file: "src/shared/social-links.tsx",
    find: "fetch(`https://api.github.com/repos/${GITHUB_REPO}`)",
    replace: "Promise.resolve(null as unknown as Response)",
  },
];

function normalise(id: string): string {
  return id.replace(/\\/g, "/").split("?")[0]!;
}

function localPanel(): Plugin {
  return {
    name: "openmouse-local-panel",
    enforce: "pre",
    async resolveId(source, importer, options) {
      if (source === "posthog-js" || source.startsWith("posthog-js/")) {
        return resolve(here, "stubs/posthog.ts");
      }
      if (!importer || !source.startsWith(".")) return null;
      // The stubs reach the modules they wrap.
      if (normalise(importer).includes("/local/stubs/")) return null;
      const resolved = await this.resolve(source, importer, { ...options, skipSelf: true });
      if (!resolved) return null;
      const id = normalise(resolved.id);
      for (const [file, replacement] of Object.entries(replacedModules)) {
        if (id.endsWith(`/${file}`) || id.endsWith(`/${file.replace(/\.ts$/, "")}`)) return replacement;
      }
      return null;
    },
    transform(code, id) {
      const path = normalise(id);
      let changed = code;
      for (const edit of sourceEdits) {
        if (!path.endsWith(`/${edit.file}`)) continue;
        if (!changed.includes(edit.find)) {
          this.warn(`local build: expected text not found in ${edit.file}; upstream changed it`);
          continue;
        }
        changed = changed.split(edit.find).join(edit.replace);
      }
      return changed === code ? null : { code: changed, map: null };
    },
    closeBundle() {
      // Cloudflare's header file; Bridge sets the headers itself.
      rmSync(resolve(root, "dist/_headers"), { force: true });
    },
    transformIndexHtml: {
      // Before Vite processes the page, so the bundled font CSS is built in.
      order: "pre",
      handler(html) {
      let out = html
        .replace(/\s*<link[^>]+fonts\.(?:googleapis|gstatic)\.com[^>]*>/g, "")
        .replace(/\s*<link rel="manifest"[^>]*>/g, "")
        .replace(/\s*<link rel="canonical"[^>]*>/g, "")
        .replace(/\s*<meta property="og:[^>]*>/g, "")
        .replace(/\s*<meta name="twitter:[^>]*>/g, "");
      out = out.replace(
        "</head>",
        "    <link rel=\"stylesheet\" href=\"/local/fonts/jetbrains-mono.css\" />\n  </head>",
      );
      return out;
      },
    },
  };
}

const base = upstream as UserConfig;
// Upstream's Cloudflare Pages shim and PWA/service-worker plugins are left out.
const plugins = (base.plugins ?? []).flat().filter((plugin) => {
  const name = (plugin as Plugin | null)?.name ?? "";
  return !/sites|pwa|service-worker/i.test(name);
});

export default defineConfig(mergeConfig({ ...base, plugins }, {
  root,
  plugins: [localPanel()],
  define: {
    "import.meta.env.VITE_POSTHOG_KEY": "undefined",
    "import.meta.env.VITE_POSTHOG_HOST": "undefined",
    __OPENMOUSE_LOCAL_PANEL__: "true",
  },
  build: {
    outDir: resolve(root, "dist"),
    emptyOutDir: true,
    sourcemap: false,
  },
}));
