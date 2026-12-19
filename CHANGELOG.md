# Changelog

Each release has an entry here, under a `## <version>` heading that matches
the version in `Cargo.toml` and the release tag. The release workflow
publishes the entry as the release notes and in `latest.json` (what Bridge's
update check shows), and refuses to release a version without one.

## 1.0.5-logi.6

### Fixes

- Logitech mice behind a Nano receiver (for example an M220 on `046d:c534`)
  no longer end up with the panel's own driver as "2.4 GHz receiver" while
  Bridge lists nothing. The panel now leaves every Logitech receiver
  (`046d:c500`-`c5ff`) to Bridge, whether or not Bridge has found a device
  behind it yet, including while Bridge is still probing or busy. Before,
  it only left a receiver alone after Bridge had listed a device on it, and
  Bridge stayed off any receiver the panel held, so neither side got
  anywhere.
- Bridge no longer stops probing every Logitech node because the panel has
  one Logitech product open: only that product is skipped.
- Nano receivers that answer the Unifying pairing register as if every slot
  were empty are now found: when the register lists nobody, or fewer
  devices than the receiver's connection count, the remaining slots are
  pinged.
- The panel's Logitech list request no longer times out on a receiver's
  first probe: the probe runs in the background and the list fills on the
  next poll. **Refresh** (`?refresh=1`) now re-probes instead of reusing a
  list up to two minutes old.

### New

- `GET http://127.0.0.1:17846/v1/logitech/diagnostics` (read-only): every
  Logitech HID interface the OS reports (product id, usage page, usage,
  interface number, a hash of its path), whether Bridge treats it as a
  receiver or a device, whether the panel holds it, and what the last
  detection did and why it found nothing. Linked from the panel's
  "Add device" card while Bridge lists no Logitech mouse. Untested on
  hardware.

## 1.0.5-logi.5

### New

- Per-key RGB lighting for the Redragon K708 RGB Pro (EVision controller,
  USB 320F:511B and its 2.4G dongle 320F:511C) in the control panel: one
  colour for every key, brightness, a per-key colour picker on the 81-key
  layout, and a button to stop live control. Lighting only: nothing is
  written to the keyboard's stored settings, keymap or firmware. Updates are
  held to 10 a second over the dongle. **Untested on hardware.** The screen
  and the knob are not supported; Bluetooth is not supported.

### Changes

- Linux: the udev rule also gives the signed-in user the K708's hidraw nodes
  (cable and dongle). Existing installs pick this up after re-running
  `install-linux.sh` or the panel's **Fix permissions**.

## 1.0.5-logi.4

### New

- The OpenMouse control panel is built into Bridge and served on
  <http://127.0.0.1:17846/>. The tray's **Open OpenMouse** opens it, so the
  panel works offline and no longer depends on control.openmouse.app
  (`OPENMOUSE_PANEL_URL=hosted` opens the hosted panel instead). The local
  panel has no analytics, service worker or release checks.
- The panel lists Logitech devices through Bridge's native
  HID++ driver.

### Changes

- The panel (`web-panel/`) follows upstream OpenMouse
  (<https://github.com/OpenMouse-Project/openmouse>) automatically, like
  Bridge and OpenLogi. It is AGPL-3.0-or-later with its source in this
  repository; the changes made to it are listed in
  `web-panel/LOCAL-CHANGES.md`. Bridge stays MIT.

## 1.0.5-logi.3

### New

- Updates come from this build's own releases
  (<https://github.com/allyourlulz-ops/openmouse-bridge-logitech/releases>),
  which merge upstream OpenMouse Bridge and refresh OpenLogi's HID++ crates
  automatically. They install the way upstream's do: downloaded in the
  background, checked against the SHA-256 in `latest.json`, and swapped in on
  restart (Windows portable folder and Linux `install-linux.sh` installs).
- `install-linux.sh` without `--local` downloads this build's Linux package.

### Changes

- Bridge no longer checks upstream's update feed: an upstream release would
  replace this build and remove the Logitech driver.

### Upstream

- Merged upstream OpenMouse Bridge `main` at
  [`ff4cdad`](https://github.com/OpenMouse-Project/OpenMouse-Bridge/commit/ff4cdadc78f5da89d712632e521fbc8ddecbc82c)
  (1 new upstream commit(s) since `e5945d9`).

## 1.0.5-logi.2

### New

- The tray panel shows each device's product picture: Logitech's own render,
  found through OpenLogi's asset mirror and downloaded in the background,
  checked against its SHA-256 and cached for offline use. Devices without one,
  and other brands, get a generic mouse, keyboard, receiver or headset icon.
  `OPENMOUSE_DEVICE_IMAGES=0` turns the downloads off.

### Fixes

- The Logitech README no longer says receivers without HID++ stay listed;
  they are not listed.

## 1.0.5-logi.1

### New

- Native Logitech driver (HID++ 1.0 and 2.0) built on OpenLogi's HID++ crates:
  Bolt, Unifying, Lightspeed, Nano and 27 MHz receivers, wired and Bluetooth
  devices; battery, DPI and polling rate without Node.js.
- Each device paired to a Logitech receiver is listed on its own.
- The udev rule reaches every Logitech hidraw node over USB and Bluetooth.
- `install-linux.sh --local` installs an unpacked build.

### Changes

- Updates are offered but not installed automatically in this build, since an
  upstream release would replace the Logitech driver.

## 1.0.5

### New

- Read bluetooth mice through bluez.
- Show dpi of mice without a battery.
- Logitech macros and focus-only game profiles.

### Fixes

- Run the side-button listener while a control panel is open.
- Read the Pulsar 4K Wireless Receiver natively.
- Open only the config collection of Lamzu's CompX receivers.
- Wrap the BlueZ battery reading in Some.
- Exact-length feature I/O and persistent handle retry for 0x1d57 Beken devices on Windows.
- Stop the battery search once its budget runs out.
- Keep hyprland panel open on hover.

## 1.0.4

### Fixes

- Keep the tray battery updating after the mouse sleeps.
- List devices the registry does not claim by vendor id.

## 1.0.3

### New

- Detect VIA keyboards through keyboard-protocol's registry.
- Welcome screen, better tray placement and installer prompts.

## 1.0.2

### New

- Pick devices and drivers with OpenMouse's own registry.

### Fixes

- Bridge reads the Keychron battery itself, before OpenMouse connects.
- Game profiles apply to every mouse Bridge can drive, not only Zaunkoenig.

## 1.0.1

### New

- Route Scyrox to its own client and open only its config collection.

### Fixes

- Never offer FIDO security keys over the HID WebSocket.
- Line up a mouse's name with its reading on Home.
- Linux: Don't open the panel with its close button highlighted.
- Trust the Vite dev origins only in debug builds.
- Bound what PUT /v1/battery can make Bridge hold.
- Linux: Give hidraw to the installing account, not everyone, without logind.
- Clicking the tray icon again hides the panel.
- Read the Tt eSPORTS Iris config reports.
- Linux: Use system notifications on Wayland instead of the XWayland overlay.
- Images from a URL can no longer reach your local network through older IPv6 ranges.
- Release builds never load the HID helper from the build machine's checkout path.
- Show the battery right away when the mouse shows up just after Bridge starts.
- Bridge still starts when it can't save the downloaded game list.

## 1.0.0

- A new Bridge, rebuilt from the ground up: a tray panel in OpenMouse's dark
  style with Home, Settings and a Bridge info page.
- The tray icon shows your mouse's battery, as a glyph or a percentage, in
  colours that follow the charge, with a tooltip that includes the time left.
- Bridge remembers your mice and finds them as soon as they are plugged in.
  Home lists one row per mouse rather than its receiver or dongle, and shows
  a mouse that does not answer while its receiver is plugged in as Asleep.
- Low-battery and game-profile alerts appear on an on-screen overlay with a
  chime, and Settings can send a test notification.
- Reads the Attack Shark R5 Ultra's battery directly.
- Updates install from inside the app: Bridge downloads them in the
  background and applies them when you choose Restart to update. Automatic
  updates are on by default.
- What's new: the release notes are built into Bridge. After an update Home
  offers them once, the update card shows the incoming version's notes, and
  Bridge info lists every release.
- Real installers: a per-user Windows installer, a macOS app in a
  DMG, and an AppImage on Linux.
- Linux: a tray icon on KDE Plasma and other desktops with StatusNotifierItem
  support, and the panel opens in the corner beside it.
- Linux: when mice cannot be opened because a udev rule is missing, the panel
  offers a Fix permissions button that installs it. The rule covers every USB
  mouse and receiver, whatever the brand, and only the signed-in user gets
  access.
- Linux: the control panel reconnects faster to mice paired through a
  Logitech receiver.
- Linux: on KDE Plasma's Wayland session, Bridge sees which window has focus,
  so focused-app profiles switch for native Wayland apps too.
- Linux: games running through Proton or Wine are recognised, so their game
  profiles switch on.
- macOS: Bridge no longer freezes the cursor while it talks to a mouse.
