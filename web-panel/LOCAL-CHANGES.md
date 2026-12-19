# Local changes to the OpenMouse web panel

This directory is the OpenMouse web panel by the OpenMouse Project
(<https://github.com/OpenMouse-Project/openmouse>), licensed under the
GNU Affero General Public License v3.0 or later (see [`LICENSE`](LICENSE)).
It is a **modified version**. This file is the notice of those modifications
required by section 5 of the AGPL. The complete corresponding source of the
panel that OpenMouse Bridge (Logitech build) serves on
`http://127.0.0.1:17846/` is this directory, published in
<https://github.com/allyourlulz-ops/openmouse-bridge-logitech>.

Based on upstream commit `OPENMOUSE_WEB_SHA` in
[`../packaging/logitech/upstreams.env`](../packaging/logitech/upstreams.env)
(first imported at `a569d0a`, December 2026). Upstream is merged in
automatically by [`../scripts/sync-web-panel.sh`](../scripts/sync-web-panel.sh).

## Left out

Not taken from upstream (they belong to the hosted site, not the panel):

- `functions/` (the Cloudflare Pages backend) and its six tests:
  `test/admin-token.test.ts`, `test/admin-unban.test.ts`,
  `test/discord-card.test.ts`, `test/security-headers.test.ts`,
  `test/security-middleware.test.ts`, `test/web-security.test.ts`.
- `.github/` (upstream's workflows, templates and assets).

## Changed upstream files

- `src/main.tsx` — registers the Logitech device extension with the Bridge
  HID transport.
- `src/features/bridge/bridge-hid.ts` — adds a device-extension hook
  (`setBridgeDeviceExtension`) so devices Bridge drives natively over its REST
  API are listed next to the HID devices from its socket.
- `src/device/device-clients.ts` — routes those devices to
  `LogitechBridgeClient` (mouse client, no keyboard client, support score,
  "Logitech" brand).
- `src/shared/device-images.ts` — shows Bridge's device pictures for them.

## Added files

- `src/features/logitech-bridge/logitech-bridge.ts` and its test
  `logitech-bridge.test.ts` — the client for Bridge's native Logitech HID++
  driver.
- `local/` — the build Bridge embeds: `build.sh`, `vite.config.ts` (upstream's
  build without analytics, service worker, Cloudflare shim, Google Fonts,
  release checks or remote news/manifest fetches), `check-dist.mjs` (fails
  the build if a remote analytics/fonts/GitHub API host is left in),
  `stubs/posthog.ts`, `stubs/register-sw.ts`, `stubs/updates.ts`, and
  `fonts/` (JetBrains Mono, SIL OFL 1.1, `fonts/JetBrainsMono-OFL.txt`).
- `LOCAL-CHANGES.md` — this file.
