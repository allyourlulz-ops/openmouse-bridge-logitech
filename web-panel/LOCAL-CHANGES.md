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
- `src/main.tsx` (again) — calls `registerEvisionK708()`, which adds the
  Redragon K708's lighting collection to the shared HID filter list.
- `src/device/device-clients.ts` (again) — `createKeyboardClient` returns
  `EvisionK708KeyboardClient` for the K708, and `isKeyboardClient` knows it.
- `src/features/devices/cards/KeyboardPanel.tsx` — shows the K708 lighting
  panel for the `evision` keyboard family.
- `src/features/devices/workspace-tabs.ts` — the K708 gets the Overview and
  Lighting tabs.
- `src/features/devices/DevicesHome.tsx` — the "Add device" card shows
  `LogitechDiagnosticsLink` (a link to Bridge's Logitech diagnostics while
  Bridge lists no Logitech mouse).

The `evision` family is not added to upstream's family unions (they change
whenever upstream adds a keyboard, so editing them would conflict); the
client casts its tag and the hooks compare it as a string.

## Added files

- `src/features/logitech-bridge/logitech-bridge.ts` and its test
  `logitech-bridge.test.ts` — the client for Bridge's native Logitech HID++
  driver. It also keeps every Logitech receiver Bridge covers out of the HID
  list, so no upstream or generic driver opens one.
- `src/features/logitech-bridge/LogitechDiagnosticsLink.tsx` — the link to
  Bridge's `/v1/logitech/diagnostics`.
- `local/` — the build Bridge embeds: `build.sh`, `vite.config.ts` (upstream's
  build without analytics, service worker, Cloudflare shim, Google Fonts,
  release checks or remote news/manifest fetches), `check-dist.mjs` (fails
  the build if a remote analytics/fonts/GitHub API host is left in),
  `stubs/posthog.ts`, `stubs/register-sw.ts`, `stubs/updates.ts`, and
  `fonts/` (JetBrains Mono, SIL OFL 1.1, `fonts/JetBrainsMono-OFL.txt`).
- `src/features/evision/` — Redragon K708 RGB Pro (EVision 320F:511B cable,
  320F:511C dongle) per-key lighting, written for this build (protocol notes
  and references in `../docs/evision-k708.md`):
  `k708-protocol.ts` (LED map, frame and report encoder), `frame-limiter.ts`
  (latest-wins frame pacing, 10/s on the dongle), `k708-client.ts` (keyboard
  client, lighting only), `register.ts` (HID filters),
  `K708LightingPanel.tsx` (the panel), and the tests
  `k708-protocol.test.ts`, `frame-limiter.test.ts`, `k708-client.test.ts`.
- `LOCAL-CHANGES.md` — this file.
