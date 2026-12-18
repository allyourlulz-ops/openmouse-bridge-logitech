# OpenMouse Bridge (Logitech build) on Omarchy

Omarchy is Arch Linux with Hyprland on Wayland and waybar. This folder is a
ready-to-run x86_64 build. It needs no Node.js for Logitech devices.

## 1. Install (recommended)

```sh
cd linux-x64-omarchy
./install-linux.sh --local --no-deps
```

`--local` installs the files in this folder instead of downloading the
latest release of this build (without `--local` the script downloads
`openmouse-bridge-linux-x64-full.zip` from
<https://github.com/allyourlulz-ops/openmouse-bridge-logitech/releases>).
The script:

- copies them to `~/.local/share/openmouse-bridge` and links
  `~/.local/bin/openmouse-bridge`;
- installs the udev rule (asks for sudo once);
- adds an autostart entry and an app-launcher entry.

Drop `--no-deps` if you want the script to install the runtime libraries
with pacman. Bridge's tray is pure D-Bus, so the GTK/AppIndicator packages
in that list are not needed on Omarchy. What it needs at runtime is all in
a stock Omarchy install: `systemd-libs` (libudev), `libxkbcommon`,
`wayland`, `fontconfig`/`freetype2`, `vulkan-icd-loader` and your GPU's
Vulkan driver (`vulkan-radeon`, `vulkan-intel` or `nvidia-utils`), and
`dbus`.

## 2. The udev rule (device access without root)

Bridge talks to the mouse over `/dev/hidraw*`. The installer writes
`/etc/udev/rules.d/69-openmouse-bridge.rules`, which gives the user at the
seat access (`TAG+="uaccess"`) to:

- every hidraw node of a USB device with a mouse interface (any brand);
- every Logitech hidraw node, over USB or Bluetooth
  (`KERNELS=="0003:046D:*|0005:046D:*"`): receivers, Bluetooth mice and
  keyboards, for the native HID++ driver.

To install only the rule by hand:

```sh
./install-linux.sh --local --no-deps --no-autostart --no-launcher
```

or let Bridge's panel do it: it shows a "Fix permissions" button when a
mouse's hidraw node is blocked. After installing the rule, unplug and
replug the receiver (or run
`sudo udevadm trigger --subsystem-match=hidraw --action=change`).

Check: `ls -l /dev/hidraw*` then `getfacl /dev/hidrawN` should list your
user.

## 3. Start it from Hyprland

The installer's autostart entry is an XDG `.desktop` file; Hyprland does not
read those by itself. Add this to `~/.config/hypr/hyprland.conf` (on
Omarchy, `~/.config/hypr/autostart.conf` is sourced for this):

```ini
exec-once = ~/.local/bin/openmouse-bridge
```

Reload with `hyprctl reload`, or start it now from a terminal:

```sh
~/.local/bin/openmouse-bridge &
```

Running it straight from this folder works too: `./openmouse-bridge`.

## 4. The tray icon in waybar

Bridge puts its battery icon in the system tray through the
StatusNotifierItem D-Bus protocol, which waybar's `tray` module shows.
Omarchy's waybar config has the tray module already. If yours does not,
add `"tray"` to one of `modules-left` / `modules-center` /
`modules-right` in `~/.config/waybar/config.jsonc`:

```jsonc
"modules-right": ["tray", "bluetooth", "network", "pulseaudio", "cpu", "battery"],
"tray": { "spacing": 12 }
```

then `omarchy-restart-waybar` (or `killall -SIGUSR2 waybar`). If Bridge was
started before waybar, restart Bridge so it registers with the tray watcher.

Left-click the icon to open the panel; right-click for the menu.

## 5. Logitech devices

Plug in the receiver or connect the Bluetooth mouse; Bridge lists each
device paired to a receiver on its own row, with its battery, and DPI and
polling rate where the device reports them. See `../README-LOGITECH.md` for
what is covered.

The kernel's `hid-logitech-dj` / `hid-logitech-hidpp` drivers stay loaded;
Bridge shares the receiver with them (it uses its own HID++ software id).
Solaar can run at the same time, but two programs changing the same setting
will fight; pick one for DPI.

## Updates

Bridge updates itself from this build's releases: it downloads the new
`openmouse-bridge-linux-x64-full.zip`, checks its SHA-256, and swaps the
files in `~/.local/share/openmouse-bridge` when it restarts (the same
file swap upstream Bridge uses). That folder must be writable by you, which
it is for the default install; a `--system` install in `/opt` is not, and
gets a "Download" button instead. The udev rule and autostart entry are
not touched by an update.

## Troubleshooting

- `RUST_LOG=openmouse_bridge=debug ./openmouse-bridge` prints what the
  Logitech driver finds.
- `OPENMOUSE_LOGITECH_NATIVE=0` turns the native Logitech driver off (the
  Node.js helper then handles Logitech, as upstream Bridge does).
- No window on Hyprland with an NVIDIA GPU: make sure `nvidia-utils`
  (Vulkan) is installed; Bridge's window renders with Vulkan.
