# OpenMouse Bridge — Logitech build (@VERSION@)

An unofficial build of OpenMouse Bridge (upstream v@UPSTREAM_VERSION@, commit
@OPENMOUSE_BRIDGE_SHA@) with a native Logitech HID++ driver folded in, built
on OpenLogi's HID++ crates (commit @OPENLOGI_SHA@). Source and releases:
<https://github.com/allyourlulz-ops/openmouse-bridge-logitech>.

- `windows-x64/` — Windows 10/11 x64. Run `openmouse-bridge.exe`.
- `linux-x64-omarchy/` — Linux x86_64, made for Omarchy (Arch, Hyprland,
  waybar). Start with `linux-x64-omarchy/OMARCHY.md`.

**Untested on real hardware.** No Logitech device was available while this
was built. The driver was tested only against simulated HID++ devices
(receivers and mice answering the protocol as documented). It is
conservative by design (see "Safety" below), but expect rough edges, and
please report what your devices do.

## What was added

- **Native Logitech driver** (`src/drivers/logitech.rs` and
  `src/drivers/logitech/`). It talks HID++ directly over Bridge's own
  `hidapi`, so Logitech devices work without Node.js. It is wired into
  Bridge's device discovery, the battery/status poll that feeds the panel,
  tray icon and low-battery alerts, and profile switching (DPI and polling
  rate per game).
- **OpenLogi's HID++ stack, vendored** under `vendor/openlogi/`:
  `openlogi-hidpp` (HID++ 1.0 registers and 2.0 features, receivers),
  `openlogi-hidpp-derive` and `openlogi-device-registry`, unmodified except
  their `Cargo.toml` (workspace keys resolved). Credits and licences are in
  the README's third-party section.
- **Node helper kept as a fallback.** When the native driver finds nothing,
  or a device lacks the feature for a setting, the bundled `native-hid`
  helper (`@openmouse/protocol`) is tried as before. LightForce switch mode
  (PRO X Superlight 2 family) is still applied and read by the helper,
  so it needs the helper (Windows: bundled; Linux: `pacman -S nodejs`).
- **udev rule** (Linux) grants the seat user access to every Logitech
  hidraw node over USB and Bluetooth, so receivers, Bluetooth mice and
  keyboards are reachable without root.
- **Windows backend patch**: GPUI's Windows shaders are compiled at
  startup by Windows' own `d3dcompiler_47.dll` from source embedded in the
  binary (upstream compiles them at build time with `fxc.exe`, which cannot
  run on the Linux machine this was built on).
- **Updates**: the version is `@VERSION@` (`<upstream>-logi.<N>`). Bridge
  checks this build's own releases
  (<https://github.com/allyourlulz-ops/openmouse-bridge-logitech/releases>),
  never upstream's: an upstream release would replace this build and drop
  the Logitech driver. A daily job merges upstream OpenMouse Bridge and
  refreshes the OpenLogi crates, runs the tests, and publishes a new
  release only when something changed and everything passed. Updates
  install the way upstream's do: downloaded, checked against the SHA-256
  in `latest.json`, and swapped in when Bridge restarts (the Windows
  folder you unpacked, or the Linux install `install-linux.sh` made; it
  must be writable by you). Any other install gets a "Download" button that
  opens the release page.

- **Product pictures** in the tray panel. Each device row shows the
  device's product render, the same picture Logitech Options+ and OpenLogi
  show, or a generic mouse, keyboard, receiver or headset icon when there
  is none (see below).

## Device pictures

The renders are **Logitech's own product images**. None are shipped in
this package: Bridge downloads them at run time from **OpenLogi's asset
mirror** (<https://assets.openlogi.org>, run by the OpenLogi project),
using the same lookup as OpenLogi's `openlogi-assets` crate
(MIT OR Apache-2.0), reimplemented in `src/device_images.rs`:

1. `index.json` from the mirror lists each product with the model ids it
   answers to and its files, each with a SHA-256.
2. A device is matched by `{extended model id}{product id}` from HID++
   DeviceInformation (`0x0003`), else by its bare product id (receiver
   wireless PID, USB or Bluetooth PID), else by its name against the
   product's display name.
3. The product's front render (`front_core.png`, else `front.png`) is
   downloaded, checked against the index's SHA-256, and kept in
   `device-images/` next to Bridge's config file (Windows:
   `%APPDATA%\OpenMouse\OpenMouse Bridge\config\device-images`, Linux:
   `~/.config/openmousebridge/device-images`). The index is refreshed
   weekly; offline, the cached index and renders are used.

Downloads run on a background thread with the same limits as Bridge's
other image downloads (public addresses only, 10 s per request, 30 s in
all, 8 MB index and 4 MB render caps); a failure is retried after 30
minutes and never shows an error. Most legacy devices have no render and
keep the generic icon, as do other brands' mice, so the panel looks the
same throughout. The generic icons were drawn for this build.

- `OPENMOUSE_DEVICE_IMAGES=0` turns downloads off (pictures already
  downloaded are still shown).
- `OPENMOUSE_DEVICE_IMAGES_BASE=<url>` uses another mirror with the same
  layout.

## Devices and protocols covered

| Connection | How it is found | Protocol |
|---|---|---|
| Logi Bolt receiver (C548) | Bolt pairing registers: wireless PID, type, unit serial, codename | HID++ 2.0 devices |
| Unifying receiver (C52B, C532) | Unifying pairing registers (`0xB5` 2N/3N/4N): WPID, type, serial, name | HID++ 2.0 and 1.0 devices |
| Lightspeed receivers (C539, C53A, C53D, C53F, C541, C545, C547, C54D) | Unifying-style pairing registers, ping fallback | HID++ 2.0 |
| Nano receivers (C51A, C51B, C521, C525, C526, C529, C52E, C52F, C531, C534, C537, C53E) | Unifying-style registers when present, else a ping of slots 1–6 | HID++ 1.0 and 2.0 |
| 27 MHz cordless receivers (C50E, C512, C513, C517) | ping of slots 1–4 | HID++ 1.0 where the receiver exposes it |
| Any other Logitech `C5xx` receiver | ping of slots 1–6, read-only | either |
| Wired USB mice/keyboards (G series, MX wired) | HID++ ping at device index 0xFF (then 0x00) | either |
| Bluetooth (classic and Low Energy) | HID++ collection `FF00/0002` or `FF43/0202` | HID++ 2.0 |

Each device paired to a receiver gets its own row in Bridge, named by the
device itself (HID++ 2.0 `0x0005`) or by the receiver's pairing record.

**Battery** — HID++ 2.0: Unified Battery `0x1004` (percentage or level),
Battery Status `0x1000`, Battery Voltage `0x1001` (voltage mapped to a
percentage). HID++ 1.0: register `0x0D` (percentage) and `0x07` (level),
with charging state.

**DPI** — HID++ 2.0: Extended Adjustable DPI `0x2202` (checked against the
sensor's DPI ranges) and Adjustable DPI `0x2201` (checked against its DPI
list). HID++ 1.0: the sensor-resolution register `0x63` is *read* when it
holds a plausible value; writing it is off unless you set
`OPENMOUSE_LOGITECH_LEGACY_DPI_WRITE=1` (experimental; the old value is
restored if the mouse does not keep the new one).

**Polling rate** — Extended Report Rate `0x8061` (125 Hz–8 kHz, checked
against the rates the current connection lists) and Report Rate `0x8060`
(1–8 ms intervals, checked against the device's list).

## Legacy coverage and its limits

- SetPoint / "Mouse and Keyboard Settings"-era devices (HID++ 1.0) behind
  Unifying and Nano receivers: listed, named, battery read from registers
  `0x0D`/`0x07`. DPI is read-only by default (above). Polling rate cannot be
  changed over HID++ 1.0 here.
- Receivers without pairing registers (early Nano, 27 MHz) are listed by
  pinging each slot, which is read-only but finds only devices that are
  awake. A sleeping mouse appears once it is moved.
- 27 MHz receivers: many of them expose no HID++ interface at all; those
  are not listed. Bridge shows no row for a receiver without HID++ and
  nothing behind it.
- Devices whose receiver or interface has no HID++ collection (some very
  old cordless sets, non-HID++ webcams, headsets on other protocols) are
  not reachable by this driver.
- Name lookups for asleep HID++ 1.0 devices rely on the receiver's
  records; on a receiver without them the row reads "Logitech Device".

## Safety

- A write goes out only after the device confirmed the feature (HID++ 2.0
  root lookup) or register (HID++ 1.0 read), and only with a value the
  device listed as supported. Every write is read back; a mismatch is
  reported as an error.
- Receivers are only read: pairing records and pings. The driver never
  writes receiver registers (no pairing, unpairing, or notification
  changes).
- Devices the driver does not recognise are handled read-only, and
  settings it cannot apply natively go to the Node helper.
- Bridge uses its own HID++ software id (0xB), so it does not take replies
  meant for the Linux kernel driver or other tools.
- `OPENMOUSE_LOGITECH_NATIVE=0` turns the native driver off entirely.
- **The OpenMouse control panel, built in.** Bridge serves its own copy of
  the OpenMouse web panel, so it works without control.openmouse.app.

## Open the control panel

Click Bridge's tray icon and press **Open OpenMouse**, or
browse to <http://127.0.0.1:17846/> while Bridge is running. Set
`OPENMOUSE_PANEL_URL=hosted` to have the tray open the hosted panel instead.

## When a Logitech device does not show up

Open <http://127.0.0.1:17846/v1/logitech/diagnostics> (also linked from the
panel's **Add device** card). It lists every Logitech HID interface the
system reports, what Bridge makes of each, whether the panel has it open,
and why the last detection found nothing. It opens no device, and shows
device paths only as short hashes, so it is safe to paste into a bug report.

## Third-party credits

- OpenMouse web panel (<https://github.com/OpenMouse-Project/openmouse>,
  **AGPL-3.0-or-later**): the control panel built into the binary. It is
  modified; its complete source and the list of changes
  (`web-panel/LOCAL-CHANGES.md`) are published in
  <https://github.com/allyourlulz-ops/openmouse-bridge-logitech> under
  `web-panel/`. The AGPL applies to the panel only; OpenMouse Bridge and
  this build's own code stay **MIT**.

- OpenLogi (<https://github.com/AprilNEA/OpenLogi>, MIT OR
  Apache-2.0; `openlogi-hidpp` 0BSD): the vendored HID++ crates and the
  device-picture lookup this build reimplements. Licences are in
  `THIRD-PARTY-LICENSES/`.
- OpenLogi asset mirror (<https://assets.openlogi.org>): serves the product
  renders at run time. The renders are Logitech's product images and remain
  Logitech's; they are not part of this package or its licence.

## Known gaps

- Not run on real hardware, nor on Windows or Omarchy themselves: both
  binaries were cross-compiled on Linux (aarch64) and only checked to build
  and link. The Windows build is not code-signed, so SmartScreen will warn.
- LightForce switch mode is read and written by the Node helper only, and
  is read only when exactly one Logitech pointing device is listed.
- Device pictures: matching was tested against a fixture index only, not
  the live mirror or real devices; a device the index keys differently
  shows the generic icon.
- No onboard-profile editing, button remapping, lighting, SmartShift or
  other OpenLogi features: Bridge's profiles hold DPI and polling rate.
- HID++ 1.0 report rate and legacy DPI writes (see above).
- The hosted upstream panel (openmouse.app) still drives Logitech devices
  over WebHID when it is open; Bridge steps aside for the products a panel
  session holds. The built-in panel leaves every Logitech receiver to
  Bridge.
