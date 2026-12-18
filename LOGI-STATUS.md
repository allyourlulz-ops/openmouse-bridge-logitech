# Logitech build — status notes

Working tree: `/workspace/work/omb-logi` (git, local only; never pushed).
Base: OpenMouse-Bridge e5945d9 (v1.0.5). OpenLogi: 6b64b20 (v0.9.0).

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
- Version 1.0.5-logi.1.

## Tests
- Simulated HID++ bus: `src/drivers/logitech/sim.rs`; tests in
  `src/drivers/logitech/tests.rs`, plus transport/receivers unit tests.
- No real hardware was available. Nothing here has touched a real device.

## Build notes
- Toolchain: rustup in /workspace/.rustup, cargo in /workspace/.cargo (stable 1.100.1).
- /tmp is too small (6.3 GB root overlay); target dirs live on /workspace.
- Host link uses lld (`/workspace/work/lld-cc.sh`); bfd ld got OOM-killed.
- env: /workspace/work/env.sh.

## Results
(filled in below as builds finish)
