# OpenMouse Bridge — Logitech build

An **unofficial** build of [OpenMouse Bridge](https://github.com/OpenMouse-Project/OpenMouse-Bridge)
with a native Logitech HID++ driver, built on the HID++ crates from
[OpenLogi](https://github.com/AprilNEA/OpenLogi). It runs on Windows 10/11 x64
and Linux x86_64 (made with Omarchy in mind) and updates itself from this
repository's releases.

> [!WARNING]
> **Unofficial, and untested on real hardware.** This is not a release of the
> OpenMouse project or of OpenLogi, and neither project reviews or supports it.
> The Logitech driver has only been run against simulated HID++ devices; no
> real receiver, mouse or keyboard has touched it yet. Expect rough edges and
> please report what your devices do.

**Download:** [latest release](https://github.com/allyourlulz-ops/openmouse-bridge-logitech/releases/latest)
(`OpenMouseBridge-Logitech-<version>.zip` holds both platforms; start with
`README-LOGITECH.md` inside it, and on Omarchy with
`linux-x64-omarchy/OMARCHY.md`).

## Credit and licences

This repository is almost entirely other people's work:

- **OpenMouse Bridge** by the OpenMouse Project —
  <https://github.com/OpenMouse-Project/OpenMouse-Bridge>, **MIT** licence
  (declared in its [`Cargo.toml`](../Cargo.toml); upstream ships no separate
  licence file). Everything outside the parts listed below is
  upstream Bridge, merged in unchanged every day. Its own README is
  [`README.md`](../README.md).
- **OpenLogi** by AprilNEA — <https://github.com/AprilNEA/OpenLogi>. Three of
  its crates are vendored in [`vendor/openlogi/`](../vendor/openlogi):
  `openlogi-hidpp` (**0BSD**; OpenLogi's fork of `hidpp` by Lukas Schulte
  Pelkum, <https://github.com/lus/logy>), `openlogi-hidpp-derive` and
  `openlogi-device-registry` (**MIT OR Apache-2.0**). Only their `Cargo.toml`
  files are edited, by [`scripts/sync-openlogi.sh`](../scripts/sync-openlogi.sh),
  so they build outside OpenLogi's workspace. Device pictures come from
  OpenLogi's asset mirror at run time, using the lookup of its
  `openlogi-assets` crate (MIT OR Apache-2.0).
- **OpenMouse web panel** by the OpenMouse Project —
  <https://github.com/OpenMouse-Project/openmouse>, **AGPL-3.0-or-later**.
  It is in [`web-panel/`](../web-panel) with its full source published in this
  repository, modified for local use (the changed files are listed in
  [`web-panel/LOCAL-CHANGES.md`](../web-panel/LOCAL-CHANGES.md)), and is built
  into the Bridge binary as the local control panel. The AGPL covers
  `web-panel/` only; Bridge and this build's own code stay **MIT**.
- **GPUI** (Zed Industries) — the Windows backend in
  [`vendor/gpui-pre-windows`](../vendor/gpui-pre-windows) is **Apache-2.0**,
  patched to compile its shaders at run time.

The upstream commits a build was made from are in
[`packaging/logitech/upstreams.env`](../packaging/logitech/upstreams.env) and
in each release's notes.

## What this build adds

- A native Logitech HID++ 1.0/2.0 driver (`src/drivers/logitech*`): Bolt,
  Unifying, Lightspeed and older receivers, wired and Bluetooth devices;
  battery, DPI and polling rate without Node.js. The Node.js helper stays as
  a fallback.
- Device pictures in the tray panel (`src/device_images.rs`).
- A udev rule line for every Logitech hidraw node (Linux).
- Its own update feed: Bridge checks
  `releases/latest/download/latest.json` here, never upstream's, because an
  upstream release would replace this build and drop the Logitech driver.

- Its own copy of the OpenMouse control panel, served by Bridge (see below),
  so it does not depend on control.openmouse.app.

Details: [`packaging/README-LOGITECH.md`](../packaging/README-LOGITECH.md).

## Open the control panel

Click Bridge's tray icon and press **Open OpenMouse**, or
browse to <http://127.0.0.1:17846/> while Bridge is running. The panel is
served by Bridge itself on the loopback address and works offline.
`OPENMOUSE_PANEL_URL=hosted` makes the tray open the hosted panel instead.

## How releases are made

[`.github/workflows/sync-build-release.yml`](workflows/sync-build-release.yml)
runs daily (07:17 UTC) and on demand. It merges upstream OpenMouse Bridge's
`main`, refreshes the OpenLogi crates from OpenLogi's default branch and
merges the OpenMouse web panel into `web-panel/`. If none of them changed since the last release it stops. Otherwise it runs
`cargo test` on Ubuntu, builds Windows (x86_64-pc-windows-msvc) and Linux
(Ubuntu 22.04, for an old glibc floor), packages the zips, and publishes a
release named `<upstream version>-logi.<N>` with a `latest.json`. Only then
does `main` move to the merged state. A merge conflict or a failed test or
build publishes nothing and leaves `main` as it was.

## Updating

Bridge downloads a new release in the background, checks it against the
SHA-256 in `latest.json`, and swaps the files in when it restarts — the same
file swap upstream Bridge uses:

- **Windows:** the folder you unpacked `windows-x64/` into (it must be
  writable by you).
- **Linux / Omarchy:** the install `install-linux.sh` made
  (`~/.local/share/openmouse-bridge` by default), or any unpacked
  `linux-x64-omarchy/` folder you run from.

Anything else (a lone binary without its `native-hid` folder, a non-x86_64
build) gets a **Download** button that opens the release page.
