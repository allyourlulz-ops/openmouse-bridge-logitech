# Logitech build — status notes

Repository: https://github.com/allyourlulz-ops/openmouse-bridge-logitech
Upstream commits: `packaging/logitech/upstreams.env` (started from
OpenMouse-Bridge e5945d9 / v1.0.5 and OpenLogi 6b64b20 / v0.9.0).

## Self-updating (1.0.5-logi.3)
- Feed: this repo's `releases/latest/download/latest.json` (src/updater/feed.rs),
  compared with the full version; upstream's feed is never checked.
  Windows portable folders (`InstallKind::WindowsZip`) and Linux installs with
  `native-hid` beside the binary (`InstallKind::LinuxZip`) install the `-full`
  zip through upstream's file-swap helper; everything else is a manual
  download of the release page. Stub completion reads this repo's releases.
- `.github/workflows/sync-build-release.yml`, daily 07:17 UTC + manual:
  sync (scripts/sync-upstreams.sh: merge-tree with the last synced upstream
  commit as base, version/changelog normalised around the merge, upstream
  workflows never taken, one ordinary commit) -> cargo test (ubuntu-latest) +
  Windows MSVC build (windows-latest) + Linux build (ubuntu-22.04) ->
  package.sh (PLATFORM_ZIPS=1) -> release `v<upstream>-logi.<N>` with
  latest.json -> main fast-forwards. Skips when neither upstream moved and the
  current version is released (`force` input overrides).
- OpenLogi refresh: scripts/sync-openlogi.sh + scripts/openlogi_manifest.py
  (reproduces the vendored manifests byte for byte at 6b64b20). OpenLogi's
  default branch is `master`.

## Done
- Vendored `openlogi-hidpp` (0BSD), `openlogi-hidpp-derive`,
  `openlogi-device-registry` (MIT OR Apache-2.0) to `vendor/openlogi/`.
  Only their Cargo.toml changed (workspace keys resolved, lints line removed).
  `openlogi-hid` and `openlogi-device` were not taken: they pull in tokio,
  async-hid, openlogi-core and a large device runtime; Bridge already has hidapi.
- `src/drivers/logitech.rs` + `logitech/{transport,receivers,probe}.rs`:
  native HID++ driver over hidapi (see packaging/README-LOGITECH.md).
- Hooked into `drivers::detect_mice`, `read_status`, `apply_profile`,
  `apply_settings`, and the automation read/write paths. Node helper stays as
  fallback; LightForce switch mode goes through the helper.
- `service::merge_detected_mice` treats native Logitech ids as distinct
  devices (like Bluetooth ids).
- udev rule: + Logitech hidraw over USB and Bluetooth (install-linux.sh and
  src/hid_access.rs kept identical; a test compares them).
- install-linux.sh: `--local` installs the files next to the script.
- Updater: compares the feed with the upstream base version (1.0.5) and never
  auto-installs (an upstream install would drop the Logitech driver).
- vendor/gpui-pre-windows: shaders compiled at run time via D3DCompile from
  embedded HLSL (fxc.exe is not available for cross builds).
- Version 1.0.5-logi.2 (logi.1 + device pictures).
- Device pictures (`src/device_images.rs`, `src/gpui_shell/device_art.rs`):
  OpenLogi's asset index lookup reimplemented (not vendored: openlogi-assets
  pulls ureq/backon/atomic-write-file). `{ext:x}{pid:04x}` from HID++
  DeviceInformation 0x0003 (now read in `probe::identify`), then bare PID
  suffix, then name == displayName. Render fetched with reqwest through
  `remote_image::fetch_bytes` (public-IP check, timeouts, caps), sha256
  checked, cached in `<config dir>/device-images/`; background worker thread;
  panel polls `device_images::generation()` to redraw. Generic SVG icons in
  `assets/device-icons/` (own drawings) served by `BridgeAssets`.
  `OPENMOUSE_DEVICE_IMAGES=0` turns downloads off; `_BASE` overrides mirror.
- README-LOGITECH: receivers without HID++ are not listed (wrong line fixed);
  OpenLogi asset mirror credited.

## Local control panel (1.0.5-logi.4, local commits, not pushed yet)
- `web-panel/`: OpenMouse web panel (OpenMouse-Project/openmouse a569d0a,
  AGPL-3.0-or-later) imported in 808ff8f without `functions/`, `.github/`
  and the six backend tests (admin-token, admin-unban, discord-card,
  security-headers, security-middleware, web-security). Modifications and
  added files: `web-panel/LOCAL-CHANGES.md` (the AGPL notice).
- 8f52794 (WIP): `src/local_panel.rs` serves the panel embedded by
  `build.rs` (from `web-panel/dist`, built by `web-panel/local/build.sh`) on
  http://127.0.0.1:17846/; tray "Open OpenMouse" opens it
  (`OPENMOUSE_PANEL_URL` overrides, `hosted` = control.openmouse.app;
  `OPENMOUSE_PANEL_DIR` serves a folder). Bridge REST endpoints for the
  native Logitech driver; `features/logitech-bridge` client in the panel.
- `scripts/sync-web-panel.sh`, called by sync-upstreams.sh after OpenLogi
  (`SKIP_WEB=true` skips): merge-tree of upstream's default branch into
  `web-panel/` with OPENMOUSE_WEB_SHA as base; excluded paths removed from
  base and upstream before the merge; any conflict exits 1. Web SHA goes in
  the sync commit message, the `web_sha` output and the step summary.
  Checked locally: no-op at a569d0a, clean re-merge from 6891b93, conflict
  exit 1 with the tree untouched.
- Docs: licence note (panel AGPL, Bridge MIT) and "Open the control panel"
  in .github/README.md and packaging/README-LOGITECH.md.
- Still to do: push; CI must build the panel (`web-panel/local/build.sh`,
  needs Node) before `cargo build` so the release embeds it; first run of
  the web sync in CI.

## Redragon K708 RGB Pro lighting (1.0.5-logi.5, local commit, not pushed)
- Panel-side EVision client in `web-panel/src/features/evision/` (listed in
  web-panel/LOCAL-CHANGES.md); protocol notes, references and the avoided
  flash-writing commands in `docs/evision-k708.md`. Cable 320F:511B, dongle
  320F:511C, interface 1 / usage page 0xFF1C, report 0x04, live colour
  command 0x12 only, 12 x 24-byte reports per frame.
- Controls: solid colour, host-side brightness (the keyboard's own
  brightness is a stored parameter), per-key picker on the 81-key layout,
  "Stop live control" (no documented hand-back command, so it only stops
  sending). Frames: latest wins, >= 100 ms apart on the dongle, 34 ms on the
  cable, 1 s keep-alive while live. Nothing is sent on connect.
- Hooks: main.tsx, device-clients.ts, KeyboardPanel.tsx, workspace-tabs.ts
  (one or two lines each). Family tag `evision` kept out of upstream's unions.
- Bridge: the HID socket has no vendor allow-list (it lists the vendor ids
  the panel asks for; 0x320F was already asked for by Glorious). The Linux
  udev rule got a line for 320F:511B/511C hidraw (src/hid_access.rs and
  install-linux.sh, test updated).
- Untested on hardware. Unknowns: what the board does when frames stop,
  whether `0x12` ever touches flash (assumed not), checksum tolerance.

## Nano receiver fix (1.0.5-logi.6, 2026-12-18)
- Report (Windows 10, logi.5): M220 on its Nano receiver showed in the panel
  as "2.4 GHz receiver" (upstream's own Logitech WebHID driver) and the panel
  then switched to another device; `/v1/logitech/devices` returned
  `devices: [], coveredProducts: []`.
- Root cause: a deadlock between panel and Bridge. The panel hid only the
  receivers Bridge had already listed devices on (`coveredProducts` came from
  detected devices), so with nothing detected it opened the receiver itself;
  `detect_logitech_for_panel` then set `may_open = false` whenever the panel
  held *any* 046d node, so Bridge never probed and never listed anything.
  The panel's 4 s list timeout made it worse: a first receiver probe can take
  longer, the panel's catch path handed the receiver to its own drivers, and
  from then on Bridge was locked out.
- Fixes: `coveredProducts` = detected nodes + every receiver PID in
  OpenLogi's registry and the legacy table, plus `coveredRanges`
  (046d:c500-c5ff, what `receiver_kind` treats as a receiver); the panel
  filters both before any driver (upstream or generic) sees the list, keeps
  the last coverage (or that range) when the list fails (except 404 = old
  Bridge), and withdraws a node it handed out earlier. Bridge skips only the
  products the panel holds (`detect_with`); the panel list runs detection on
  a background thread and waits at most 2.5 s; `refresh=1` forces a reprobe.
- Windows enumeration checked against fake device lists (tests in
  transport.rs: c534 MI_00 keyboard + MI_01 Col01-Col05, upper-case paths,
  two receivers of one model, short-only c52f, reversed order): pairing and
  node selection were already right; no Windows-specific bug found in code.
- Nano c534 (registry: Unifying protocol, no slot count -> 6 slots): if it
  answers every 0xB5/0x2N read as empty ("invalid value" or zeros), the old
  code returned an empty list with no ping fallback. Now pings slots when
  the register lists nobody or fewer than register 0x02's count. Sim tests
  (`ReceiverRegisters::AlwaysEmpty` / `Zeros`, M220 on slot 1 or 2).
- 27 MHz / legacy table: entries reviewed; unchanged. Everything in c5xx
  not named is still the read-only ping listing.
- `GET /v1/logitech/diagnostics` (src/api.rs -> drivers::logitech_diagnostics
  -> logitech::diagnostics): enumeration only, paths as 12-hex SHA-256
  prefixes. Panel link: `LogitechDiagnosticsLink` in the Add-device card
  (DevicesHome.tsx, two lines).
- Still unverified on the reporter's hardware; ask for the diagnostics JSON
  if the M220 is still missing.

## First automated release (2026-12-18)
- Run https://github.com/allyourlulz-ops/openmouse-bridge-logitech/actions/runs/50362992607
  succeeded on the first attempt: merged upstream ff4cdad (1 commit after
  e5945d9: keyboard protocol v1.24.0), OpenLogi unchanged at 6b64b20.
- Release v1.0.5-logi.3 (main a816309): combined zip 120,706,027 bytes,
  4325 files, both binaries; windows -full zip 51,187,013 bytes (2156
  entries), linux -full zip 68,821,441 bytes (2160 entries); latest.json.
- CI tests (ubuntu-latest): 434 passed, 6 ignored. Linux binary needs
  GLIBC_2.35 at most (built on 22.04). Windows MSVC exe 31,705,600 bytes.

## Packaging (local cross builds; CI uses the workflow)
```
packaging/logitech/package.sh \
  /workspace/work/target-cross/x86_64-pc-windows-gnu/release/openmouse-bridge.exe \
  /workspace/work/target-cross/x86_64-unknown-linux-gnu/release/openmouse-bridge \
  /workspace/work/nh/native-hid /workspace/work/nh/node-win.zip /workspace/work/nh/node-linux.tar.xz
```
Cross builds: `. /workspace/work/env-win.sh` / `env-linux.sh`, proxy vars
unset, `cargo build --release --offline --target <triple>`; one cargo per
target dir at a time.

## Tests
- Simulated HID++ bus: `src/drivers/logitech/sim.rs`; tests in
  `src/drivers/logitech/tests.rs`, plus transport/receivers unit tests.
- No real hardware was available. Nothing here has touched a real device.

## Build notes
- Toolchain: rustup in /workspace/.rustup, cargo in /workspace/.cargo (stable 1.100.1).
- /tmp is too small (6.3 GB root overlay); target dirs live on /workspace.
- Host link uses lld (`/workspace/work/lld-cc.sh`); bfd ld got OOM-killed.
- env: /workspace/work/env.sh.

## Results (2026-12-18, 1.0.5-logi.2, commit after a4cb4c2)
- Host tests (`cargo test --offline`, proxy vars unset, aarch64 host):
  428 passed, 0 failed, 6 ignored (lib 362 + 5 ignored, bin 55 + 1 ignored,
  integration 11, doc 0). Was 405 before device pictures (+23 new).
- Windows x86_64-pc-windows-gnu: OK (incremental rebuild 5m33s).
  `file`: PE32+ executable for MS Windows 5.02 (GUI), x86-64.
- Linux x86_64-unknown-linux-gnu: OK (full -j1 build 53m, then incremental
  5m33s). `file`: ELF 64-bit LSB pie executable, x86-64, dynamically linked.
- Package: `dist/OpenMouseBridge-Logitech-1.0.5-logi.2.zip`, 129,784,917
  bytes, sha256 c9ee30c4aa9be680928efbdd59455cf902cf02edce3e9321bad5688b2f0a4412
  (`.sha256` beside it verifies). 4305 files; both binaries plus bundled
  Node 24.18.1 helper for each platform. No Logitech images in the zip.
- Only build warning: unused dependency `epaint_default_fonts` (pre-existing).
- Not done: no run on real hardware, Windows or Omarchy; device-picture
  lookup tested against a fixture index only (live mirror not contacted).
