# Redragon K708 RGB Pro (EVision) — lighting protocol notes

Logitech build of OpenMouse Bridge. The panel's K708 client
(`web-panel/src/features/evision/`) is written from the facts below. No code
was taken from either reference: OpenRGB is GPL-2.0-or-later, and the plugin's
MIT licence does not cover the SignalRGB code it is built on. **Nothing here
has been checked on a real K708 by this project.**

## References

1. Hamza ELAKLY, *Redragon K708 Pro for SignalRGB*,
   <https://github.com/Hamza-ELAKLY/Redragon-K708-signalrgb-plugin>
   (`plugin/Redragon_K708_Pro.js`, read 2026-12-18). Tested by its author on
   a K708AK-RGB-PRO over the cable and the 2.4G dongle. Source of the
   product ids, the interface, the LED slot map, the report layout and the
   dongle's rate limit.
2. OpenRGB, `Controllers/EVisionKeyboardController/EVisionKeyboardController/`
   (`EVisionKeyboardController.{h,cpp}`, `…Detect.cpp`) and
   `EVisionV2KeyboardController/RGBController_EVisionKeyboard.cpp`,
   <https://gitlab.com/CalcProgrammer1/OpenRGB>, read 2026-12-18. Source of
   the checksum rule, the 0xFF1C usage page and the EVision command and
   parameter numbers (used here only to know what to avoid).

## Device

| | VID:PID |
|---|---|
| USB cable | `320F:511B` |
| 2.4G dongle | `320F:511C` |

- Lighting goes to HID interface 1, vendor collection usage page `0xFF1C`,
  usage `0x92`, as output report id `0x04`, 64 bytes including the id.
- Bluetooth: not supported (no HID lighting path known). The screen and the
  knob have no LEDs and are out of scope.

## Live colour frame (command `0x12`) — the only thing the client sends

```
byte 0     0x04            report id
byte 1..2  checksum, LE    16-bit sum of bytes 3..63
byte 3     0x12            live colour data
byte 4     n               colour bytes in this report (24 used here; max 56)
byte 5..6  offset, LE      byte offset of this chunk in the frame
byte 7     0x00
byte 8..   n colour bytes  R,G,B per LED slot; rest of the report zero
```

- A frame is 96 LED slots x 3 bytes = 288 bytes, sent as twelve 24-byte
  reports at offsets 0, 24 … 264, 3 ms apart (the plugin's hardware-tested
  defaults; it notes larger chunks can cause double key presses).
- No begin/end packets and no reply is needed (the plugin sends neither nor
  waits for one).
- Checksum: OpenRGB's rule (sum of bytes 3..63). The plugin's arithmetic
  equals that rule for 56-byte chunks but not for its default 24-byte
  chunks, and those work on hardware, so the firmware most likely does not
  check the sum on `0x12`. The client sends the OpenRGB sum.

### LED slots

Slot = 16 x row + column on the controller. 81 keys, from the plugin's
hardware-checked map:

| Row | Keys → slots |
|---|---|
| 0 | Esc, F1–F12 → 0–12 |
| 1 | ` 1–0 - = Backspace Ins → 16–30 |
| 2 | Tab Q–P [ ] \ Del → 32–46 |
| 3 | Caps A–L ; ' → 48–59, Enter → 61, PgUp → 62 |
| 4 | LShift → 64, Z–/ → 66–75, RShift → 77, Up → 78, **PgDn → 94** |
| 5 | LCtrl 80, Win 81, LAlt 82, Space 85, RAlt 87, Fn 89, RCtrl 90, Left 91, Down 92, Right 93 |

Slots 76 and 86 have no LED (plugin's single-LED test).

### Rate

The dongle takes about 10 frames a second; faster scrambles the colours
(plugin README). The client starts frames at least 100 ms apart on the
dongle (34 ms on the cable), keeps only the newest waiting frame, and
re-sends the last frame once a second while live control is on.

## What writes to the keyboard's stored settings (avoided)

From OpenRGB's EVision controller. These change what the keyboard keeps
(very likely its onboard flash; not confirmed for the K708):

- `0x06` *set parameter*: mode (`0x00`), brightness 0–4 (`0x01`), speed,
  direction, colour, polling rate (`0x0F`).
- `0x11` *write custom colour data*: the onboard "custom" mode's colour
  table, framed by `0x01` begin / `0x02` end.

The client cannot encode any of these: its encoder only builds `0x12`
reports, and every report is checked again before it is sent. So:

- **Brightness** is applied by scaling the colours on the host, not through
  parameter `0x01`.
- **Handing back to the onboard effect**: neither reference has a "release"
  command; selecting an onboard mode means a `0x06` write. The panel's *Stop
  live control* only stops sending. Whether the keyboard then returns to its
  own effect by itself is unknown; its own Fn lighting keys or a replug do.

## Confidence

- High: VID/PIDs, interface/usage page, report id and layout, 24-byte
  chunks, LED slot map (all hardware-tested by the plugin's author).
- Medium: that `0x12` never touches flash (inferred from SignalRGB streaming
  it continuously), that the firmware ignores the checksum on `0x12`, that a
  frame persists between keep-alives.
- Unknown: behaviour when frames stop; any read-back.
