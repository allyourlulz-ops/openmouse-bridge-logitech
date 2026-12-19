//! Native Logitech driver: HID++ 1.0 and 2.0 over Bridge's own `hidapi`,
//! built on OpenLogi's `openlogi-hidpp` (vendored under `vendor/openlogi/`).
//!
//! It lists every Logitech HID++ endpoint on the bus - wired and Bluetooth
//! devices, and the devices paired to Bolt, Unifying, Lightspeed, Nano and
//! 27 MHz receivers - and reads their battery, DPI and report rate. It sets
//! DPI and report rate only through a feature or register the device
//! confirmed (see `probe`). Logitech's LightForce switch mode and anything
//! else this driver does not cover stays with the Node helper
//! (`native_hid`), which also takes over whenever this driver finds nothing.
//!
//! Set `OPENMOUSE_LOGITECH_NATIVE=0` to turn the driver off and use only the
//! helper, as Bridge did before.

pub(crate) mod probe;
mod receivers;
mod transport;

#[cfg(test)]
mod sim;
#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::Result;
use hidpp::{
    channel::{HidppChannel, RequestSwId, SwIdPolicy},
    nibble::U4,
};

use super::{DetectedMouse, NativeBattery, NativeStatus};
use probe::{DIRECT_FALLBACK_INDEX, DIRECT_INDEX, Found, Kind, Link, ProbeError};
use receivers::ReceiverKind;
use transport::{HidapiChannel, HidppNode};

pub const BRAND: &str = "logitech";
const BRAND_LABEL: &str = "Logitech";
const DISABLE_ENV: &str = "OPENMOUSE_LOGITECH_NATIVE";

/// The software id Bridge's requests carry. Id 1 is the Linux kernel
/// driver's; a distinct id keeps their replies apart on a shared node.
const BRIDGE_SW_ID: u8 = 0x0b;

/// How long a device list stays fresh when the bus has not changed.
const REPROBE_AFTER: Duration = Duration::from_secs(120);

/// Whether the native driver is on.
pub(super) fn enabled() -> bool {
    std::env::var(DISABLE_ENV).map_or(true, |value| {
        !matches!(value.trim(), "0" | "false" | "off" | "no")
    })
}

/// A device the native driver can address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NativeDevice {
    pub device_id: String,
    pub name: String,
    pub node: HidppNode,
    pub index: u8,
    pub receiver: Option<ReceiverKind>,
    pub found: Found,
}

impl NativeDevice {
    fn link(&self) -> Link {
        if self.receiver.is_some() {
            Link::Wireless
        } else {
            Link::Wired
        }
    }

    fn detected(&self) -> DetectedMouse {
        DetectedMouse {
            device_id: self.device_id.clone(),
            name: self.name.clone(),
            vendor_id: self.node.vendor_id,
            product_id: self.node.product_id,
        }
    }
}

struct Inventory {
    signature: Vec<String>,
    probed_at: Instant,
    devices: Vec<NativeDevice>,
}

static INVENTORY: Mutex<Option<Inventory>> = Mutex::new(None);

fn inventory() -> std::sync::MutexGuard<'static, Option<Inventory>> {
    INVENTORY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The stable tail of a node's device ids: its serial, else `vid:pid`.
fn node_tail(node: &HidppNode) -> String {
    if node.serial.is_empty() {
        format!("{:04x}:{:04x}", node.vendor_id, node.product_id)
    } else {
        node.serial.clone()
    }
}

/// Builds the devices one node yields from what its probe found.
pub(crate) fn devices_of(
    node: &HidppNode,
    receiver: Option<ReceiverKind>,
    found: Vec<Found>,
) -> Vec<NativeDevice> {
    found
        .into_iter()
        .map(|found| {
            let tail = match (&receiver, &found.serial) {
                (None, _) => node_tail(node),
                (Some(_), Some(serial)) => serial.clone(),
                (Some(_), None) => format!("{}.{}", node_tail(node), found.index),
            };
            let name = if receiver.is_none() && found.name.is_none() && !node.product.is_empty() {
                node.product.clone()
            } else {
                found.display_name()
            };
            NativeDevice {
                device_id: format!("{BRAND_LABEL}:{tail}"),
                name,
                node: node.clone(),
                index: found.index,
                receiver,
                found,
            }
        })
        .collect()
}

/// Opens a node as a HID++ channel carrying Bridge's software id.
fn open_channel(node: &HidppNode) -> Result<Arc<HidppChannel>> {
    let raw = HidapiChannel::open(node)?;
    let mut channel = futures::executor::block_on(HidppChannel::from_raw_channel(raw))?;
    if let Some(id) = RequestSwId::new(U4::from_lo(BRIDGE_SW_ID)) {
        channel.set_sw_id_policy(SwIdPolicy::Fixed(id));
    }
    Ok(Arc::new(channel))
}

/// Everything one node yields. A node that does not answer HID++ yields
/// nothing (a keyboard interface, a device asleep on a direct link).
pub(crate) async fn probe_channel(
    chan: &Arc<HidppChannel>,
    node: &HidppNode,
) -> (Option<ReceiverKind>, Vec<Found>) {
    if let Some(kind) = receivers::receiver_kind(node.vendor_id, node.product_id) {
        return (Some(kind), probe::list_receiver(chan, kind).await);
    }
    for index in [DIRECT_INDEX, DIRECT_FALLBACK_INDEX] {
        if probe::ping(chan, index).await.is_some() {
            return (None, vec![probe::identify(chan, index, None).await]);
        }
    }
    (None, Vec::new())
}

fn probe_node(node: &HidppNode) -> Vec<NativeDevice> {
    let chan = match open_channel(node) {
        Ok(chan) => chan,
        Err(error) => {
            tracing::debug!(%error, node = %node.key, "Could not open a Logitech HID++ node");
            return Vec::new();
        }
    };
    let (receiver, found) = futures::executor::block_on(probe_channel(&chan, node));
    tracing::debug!(
        node = %node.key,
        product_id = format_args!("{:04x}", node.product_id),
        receiver = receiver.map(|kind| kind.family.label()),
        devices = found.len(),
        "Probed a Logitech HID++ node"
    );
    devices_of(node, receiver, found)
}

/// The Logitech devices on the bus. `may_open` says whether Bridge may talk
/// to devices now (it holds device access and no panel session owns them);
/// when it may not, the last list is reused. `None` when the driver is off or
/// the bus could not be enumerated.
pub(super) fn detect(may_open: bool) -> Option<Vec<DetectedMouse>> {
    if !enabled() {
        return None;
    }
    let nodes = match transport::enumerate() {
        Ok(nodes) => nodes,
        Err(error) => {
            tracing::debug!(%error, "Could not enumerate Logitech HID++ nodes");
            return None;
        }
    };
    let mut signature: Vec<String> = nodes.iter().map(|node| node.key.clone()).collect();
    signature.sort();
    let mut cached = inventory();
    if let Some(known) = &*cached
        && known.signature == signature
        && (!may_open || known.probed_at.elapsed() < REPROBE_AFTER)
    {
        return Some(known.devices.iter().map(NativeDevice::detected).collect());
    }
    if !may_open {
        return cached
            .as_ref()
            .map(|known| {
                known
                    .devices
                    .iter()
                    .filter(|device| signature.contains(&device.node.key))
                    .map(NativeDevice::detected)
                    .collect()
            });
    }
    let devices: Vec<NativeDevice> = nodes.iter().flat_map(probe_node).collect();
    let detected = devices.iter().map(NativeDevice::detected).collect();
    remember_image_models(&devices);
    *cached = Some(Inventory {
        signature,
        probed_at: Instant::now(),
        devices,
    });
    Some(detected)
}

/// The product ids of the HID++ nodes the native driver lists devices for,
/// so other discovery sources do not list them a second time.
pub(super) fn covered_products() -> Vec<(u16, u16)> {
    inventory()
        .as_ref()
        .map(|known| {
            let mut products: Vec<(u16, u16)> = known
                .devices
                .iter()
                .map(|device| (device.node.vendor_id, device.node.product_id))
                .collect();
            products.dedup();
            products
        })
        .unwrap_or_default()
}

/// The picture-lookup model of every native device seen this session, kept
/// apart from the inventory so the status view never waits on a probe.
static IMAGE_MODELS: Mutex<Option<HashMap<String, crate::device_images::DeviceModel>>> =
    Mutex::new(None);

fn remember_image_models(devices: &[NativeDevice]) {
    let mut models = IMAGE_MODELS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let models = models.get_or_insert_with(HashMap::new);
    for device in devices {
        models.insert(device.device_id.clone(), model_of(device));
    }
}

/// What the product-picture lookup needs to know about a native device.
pub(crate) fn image_model(device_id: &str) -> Option<crate::device_images::DeviceModel> {
    IMAGE_MODELS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()?
        .get(device_id)
        .cloned()
}

pub(crate) fn model_of(device: &NativeDevice) -> crate::device_images::DeviceModel {
    use crate::device_images::{DeviceModel, GenericKind};
    let found = &device.found;
    let kind = match found.kind {
        Kind::Keyboard | Kind::Numpad => GenericKind::Keyboard,
        Kind::Headset => GenericKind::Headset,
        Kind::Unknown | Kind::Other => GenericKind::from_name(&device.name),
        _ => GenericKind::Mouse,
    };
    let mut product_ids = found.model_ids.clone();
    product_ids.extend(found.wpid);
    // A direct (USB or Bluetooth) device's own product id; a receiver's
    // would name the receiver.
    if device.receiver.is_none() {
        product_ids.push(device.node.product_id);
    }
    let mut seen = std::collections::HashSet::new();
    product_ids.retain(|id| *id != 0 && seen.insert(*id));
    DeviceModel {
        logitech: true,
        kind,
        extended_model_id: found.extended_model_id,
        product_ids,
        name: found.name.clone().or_else(|| Some(device.name.clone())),
    }
}

/// The product id a Logitech device id carries in a `vid:pid` tail, unless
/// it is a receiver's (that would name the receiver, not the device).
pub(crate) fn product_id_in(device_id: &str) -> Option<u16> {
    let tail = device_id.split_once(':')?.1;
    let (vid, pid) = tail.split_once(':')?;
    let vid = u16::from_str_radix(vid, 16).ok()?;
    let pid = u16::from_str_radix(pid, 16).ok()?;
    (vid == 0x046d && receivers::receiver_kind(vid, pid).is_none()).then_some(pid)
}

/// Whether `device_id` names a device of the native driver's last list.
pub fn is_native_id(device_id: &str) -> bool {
    inventory().as_ref().is_some_and(|known| {
        known
            .devices
            .iter()
            .any(|device| device.device_id == device_id)
    })
}

/// The native device a request for `device_id` means: that device exactly,
/// else the only pointing device with the name `name` or, failing that, the
/// only pointing device. `None` sends the request to the helper.
fn target(device_id: &str, name: Option<&str>) -> Option<NativeDevice> {
    let cached = inventory();
    let devices = &cached.as_ref()?.devices;
    if let Some(device) = devices.iter().find(|device| device.device_id == device_id) {
        return Some(device.clone());
    }
    let pointers: Vec<&NativeDevice> = devices
        .iter()
        .filter(|device| device.found.kind.is_pointer())
        .collect();
    if let Some(name) = name.map(str::trim).filter(|name| !name.is_empty()) {
        let named: Vec<&&NativeDevice> = pointers
            .iter()
            .filter(|device| device.name.eq_ignore_ascii_case(name))
            .collect();
        if named.len() == 1 {
            return Some((*named[0]).clone());
        }
    }
    (pointers.len() == 1).then(|| pointers[0].clone())
}

fn refresh_if_empty() {
    let empty = inventory().as_ref().is_none_or(|known| known.devices.is_empty());
    if empty {
        let _ = detect(true);
    }
}

fn to_native_status(device: &NativeDevice, status: probe::Status) -> Option<NativeStatus> {
    let reported_name = status.name.clone().or_else(|| Some(device.name.clone()));
    let native = NativeStatus {
        battery: status.battery.map(|battery| NativeBattery {
            percent: battery.percent,
            charging: battery.charging,
            reported_name,
        }),
        dpi: status.dpi.filter(|dpi| *dpi > 0),
        polling_rate_hz: status.polling_rate_hz.filter(|hz| *hz > 0),
        switch_mode: None,
    };
    (native.battery.is_some() || native.dpi.is_some() || native.polling_rate_hz.is_some())
        .then_some(native)
}

/// Reads the device `device_id` names, with device access held. `Ok(None)`
/// when the native driver does not know the device (the helper may), or the
/// device reports neither battery nor settings.
pub(super) fn read_status_held(device_id: &str) -> Result<Option<NativeStatus>> {
    if !enabled() {
        return Ok(None);
    }
    refresh_if_empty();
    let Some(device) = target(device_id, None) else {
        return Ok(None);
    };
    let chan = open_channel(&device.node)?;
    let status = futures::executor::block_on(probe::read_status(&chan, device.index, device.link()));
    match status {
        Ok(status) => Ok(to_native_status(&device, status)),
        Err(ProbeError::Unanswered) => Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            format!("{} did not answer (asleep or out of range)", device.name),
        )
        .into()),
        Err(error) => Err(error.into()),
    }
}

/// The DPI and report rate the device runs now. `Ok(None)` when the native
/// driver does not know it.
pub(super) fn read_settings_held(device_id: &str) -> Result<Option<(Option<u32>, Option<u32>)>> {
    Ok(read_status_held(device_id)?.map(|status| (status.dpi, status.polling_rate_hz)))
}

/// Sets DPI and/or report rate natively, with device access held.
/// `Ok(false)` when the native driver does not know the device or the device
/// lacks the features: the caller then tries the helper.
pub(super) fn apply_settings_held(
    device_id: &str,
    name: Option<&str>,
    dpi: Option<u32>,
    polling_rate_hz: Option<u32>,
) -> Result<bool> {
    if !enabled() || (dpi.is_none() && polling_rate_hz.is_none()) {
        return Ok(false);
    }
    refresh_if_empty();
    let Some(device) = target(device_id, name) else {
        return Ok(false);
    };
    let chan = open_channel(&device.node)?;
    let allow_legacy = std::env::var(probe::LEGACY_DPI_WRITE_ENV).is_ok_and(|value| value == "1");
    match futures::executor::block_on(probe::write_settings(
        &chan,
        device.index,
        device.link(),
        dpi,
        polling_rate_hz,
        allow_legacy,
    )) {
        Ok(applied) => {
            tracing::info!(
                device = %device.name,
                dpi = ?applied.dpi,
                polling_rate_hz = ?applied.polling_rate_hz,
                "Applied settings to a Logitech device natively"
            );
            Ok(true)
        }
        Err(ProbeError::Unsupported(what)) => {
            tracing::info!(device = %device.name, what, "Native Logitech driver cannot apply this; trying the helper");
            Ok(false)
        }
        Err(error) => Err(error.into()),
    }
}

/// The last LightForce switch mode the helper reported per device id, and
/// when it was asked. The helper reads it; the native driver does not.
static SWITCH_MODES: Mutex<Option<HashMap<String, (Instant, Option<String>)>>> = Mutex::new(None);
const SWITCH_MODE_RECHECK: Duration = Duration::from_secs(600);

/// Whether the helper should be asked for `device_id`'s switch mode now:
/// only when the native driver lists exactly one Logitech pointing device
/// (the helper picks a device by brand), and at most every ten minutes
/// unless it reported one before.
pub(super) fn switch_mode_due(device_id: &str) -> bool {
    let single = inventory().as_ref().is_some_and(|known| {
        known
            .devices
            .iter()
            .filter(|device| device.found.kind.is_pointer())
            .count()
            == 1
    });
    if !single {
        return false;
    }
    let modes = SWITCH_MODES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match modes.as_ref().and_then(|modes| modes.get(device_id)) {
        None => true,
        Some((_, Some(_))) => true,
        Some((at, None)) => at.elapsed() >= SWITCH_MODE_RECHECK,
    }
}

pub(super) fn remember_switch_mode(device_id: &str, mode: Option<String>) {
    let mut modes = SWITCH_MODES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    modes
        .get_or_insert_with(HashMap::new)
        .insert(device_id.to_owned(), (Instant::now(), mode));
}

// ---------------------------------------------------------------------------
// The device list the local control panel reads (`/v1/logitech/devices`).

/// What the last live read of a device found, kept so the list can show it
/// without talking to the hardware.
#[derive(Clone, Debug, Default)]
struct Live {
    status: Option<probe::Status>,
    capabilities: Option<probe::Capabilities>,
    online: Option<bool>,
    checked_at: Option<u64>,
}

static LIVE: Mutex<Option<HashMap<String, Live>>> = Mutex::new(None);

fn live() -> std::sync::MutexGuard<'static, Option<HashMap<String, Live>>> {
    LIVE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// A battery reading as the panel API serves it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatteryInfo {
    pub percent: u8,
    pub charging: bool,
}

/// A DPI range the sensor accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DpiRangeInfo {
    pub min: u32,
    pub max: u32,
    /// 0 when the range is a single value.
    pub step: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DpiInfo {
    pub current: Option<u32>,
    /// Stepped ranges (ExtendedAdjustableDpi).
    pub ranges: Vec<DpiRangeInfo>,
    /// Discrete values (AdjustableDpi, or fixed entries of the ranges).
    pub values: Vec<u32>,
    pub min: Option<u32>,
    pub max: Option<u32>,
    /// Whether `PUT .../dpi` can change it.
    pub writable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportRateInfo {
    pub current: Option<u32>,
    pub options: Vec<u32>,
    pub writable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiverInfo {
    pub name: &'static str,
    pub product_id: String,
    /// The pairing slot (device index) behind the receiver.
    pub slot: u8,
}

/// One native Logitech device, as the local control panel lists it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogitechDeviceInfo {
    pub id: String,
    pub name: String,
    /// `mouse`, `trackball`, `touchpad`, `keyboard`, `numpad`, `presenter`,
    /// `remote`, `headset`, `other` or `unknown`.
    pub kind: &'static str,
    /// A pointing device (what DPI and report rate are for).
    pub pointer: bool,
    pub vendor_id: u16,
    /// The product id that names the device itself: its wireless PID behind
    /// a receiver, else its USB or Bluetooth PID.
    pub product_id: u16,
    /// `{extended model id:x}{product id:04x}` when the device reported its
    /// DeviceInformation, else the product id in hex.
    pub model_id: String,
    /// Every product id the device reported, in hex.
    pub product_ids: Vec<String>,
    /// `usb`, `bluetooth` or `receiver`.
    pub connection: &'static str,
    pub receiver: Option<ReceiverInfo>,
    /// `hidpp20`, `hidpp10`, or null when the device did not answer when
    /// it was listed (asleep, out of range).
    pub protocol: Option<&'static str>,
    /// Whether the last read reached it; null before the first.
    pub online: Option<bool>,
    pub battery: Option<BatteryInfo>,
    pub dpi: Option<DpiInfo>,
    pub report_rate: Option<ReportRateInfo>,
    /// Logitech LightForce switch mode, where the helper reported one.
    pub switch_mode: Option<String>,
    /// Same-origin URL of its picture (a product render or a generic icon).
    pub image_url: String,
    /// Seconds since the epoch of the last live read.
    pub checked_at: Option<u64>,
}

fn kind_slug(kind: Kind) -> &'static str {
    match kind {
        Kind::Mouse => "mouse",
        Kind::Trackball => "trackball",
        Kind::Touchpad => "touchpad",
        Kind::Keyboard => "keyboard",
        Kind::Numpad => "numpad",
        Kind::Presenter => "presenter",
        Kind::Remote => "remote",
        Kind::Headset => "headset",
        Kind::Other => "other",
        Kind::Unknown => "unknown",
    }
}

/// Bluetooth Logitech devices use `0xBxxx` product ids.
fn connection_of(device: &NativeDevice) -> &'static str {
    if device.receiver.is_some() {
        "receiver"
    } else if (0xb000..=0xbfff).contains(&device.node.product_id) {
        "bluetooth"
    } else {
        "usb"
    }
}

/// The path the picture of `device_id` is served under.
pub fn image_path(device_id: &str) -> String {
    format!("/v1/logitech/devices/{}/image", percent_encode(device_id))
}

/// Percent-encodes everything outside the URL-safe set (ids carry `:`).
pub fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn dpi_info(status: Option<&probe::Status>, caps: Option<&probe::Capabilities>) -> Option<DpiInfo> {
    let current = status.and_then(|status| status.dpi).filter(|dpi| *dpi > 0);
    let ranges: Vec<DpiRangeInfo> = caps
        .map(|caps| {
            caps.dpi_ranges
                .iter()
                .map(|span| DpiRangeInfo {
                    min: span.min,
                    max: span.max,
                    step: span.step,
                })
                .collect()
        })
        .unwrap_or_default();
    let values = caps.map(|caps| caps.dpi_values.clone()).unwrap_or_default();
    if current.is_none() && ranges.is_empty() && values.is_empty() {
        return None;
    }
    let lows = ranges.iter().map(|range| range.min).chain(values.iter().copied());
    let highs = ranges.iter().map(|range| range.max).chain(values.iter().copied());
    Some(DpiInfo {
        current,
        min: lows.min(),
        max: highs.max(),
        writable: caps.is_some_and(|caps| caps.dpi_writable),
        ranges,
        values,
    })
}

fn rate_info(status: Option<&probe::Status>, caps: Option<&probe::Capabilities>) -> Option<ReportRateInfo> {
    let current = status.and_then(|status| status.polling_rate_hz).filter(|hz| *hz > 0);
    let options = caps.map(|caps| caps.report_rates.clone()).unwrap_or_default();
    if current.is_none() && options.is_empty() {
        return None;
    }
    Some(ReportRateInfo {
        current,
        writable: caps.is_some_and(|caps| caps.report_rate_writable),
        options,
    })
}

fn info_of(device: &NativeDevice, live: Option<&Live>) -> LogitechDeviceInfo {
    let model = model_of(device);
    let product_id = device
        .found
        .wpid
        .filter(|_| device.receiver.is_some())
        .unwrap_or(device.node.product_id);
    let model_id = match (model.extended_model_id, model.product_ids.first()) {
        (Some(extended), Some(pid)) => format!("{extended:x}{pid:04x}"),
        _ => format!("{product_id:04x}"),
    };
    let status = live.and_then(|live| live.status.as_ref());
    let caps = live.and_then(|live| live.capabilities.as_ref());
    let name = status
        .and_then(|status| status.name.clone())
        .filter(|name| !name.trim().is_empty())
        .map(|name| {
            probe::Found {
                name: Some(name),
                ..device.found.clone()
            }
            .display_name()
        })
        .unwrap_or_else(|| device.name.clone());
    let switch_mode = SWITCH_MODES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        .and_then(|modes| modes.get(&device.device_id))
        .and_then(|(_, mode)| mode.clone());
    LogitechDeviceInfo {
        id: device.device_id.clone(),
        name,
        kind: kind_slug(device.found.kind),
        pointer: device.found.kind.is_pointer(),
        vendor_id: device.node.vendor_id,
        product_id,
        model_id,
        product_ids: model.product_ids.iter().map(|id| format!("{id:04x}")).collect(),
        connection: connection_of(device),
        receiver: device.receiver.map(|kind| ReceiverInfo {
            name: kind.family.label(),
            product_id: format!("{:04x}", device.node.product_id),
            slot: device.index,
        }),
        protocol: device.found.generation.map(|generation| match generation {
            probe::Generation::V20 => "hidpp20",
            probe::Generation::V10 => "hidpp10",
        }),
        online: live.and_then(|live| live.online),
        battery: status
            .and_then(|status| status.battery)
            .map(|battery| BatteryInfo {
                percent: battery.percent,
                charging: battery.charging,
            }),
        dpi: dpi_info(status, caps),
        report_rate: rate_info(status, caps),
        switch_mode,
        image_url: image_path(&device.device_id),
        checked_at: live.and_then(|live| live.checked_at),
    }
}

/// Every device of the last inventory, with what the last live reads found.
/// No hardware is touched.
pub(crate) fn infos() -> Vec<LogitechDeviceInfo> {
    let cached = inventory();
    let Some(known) = cached.as_ref() else {
        return Vec::new();
    };
    let live = live();
    known
        .devices
        .iter()
        .map(|device| info_of(device, live.as_ref().and_then(|live| live.get(&device.device_id))))
        .collect()
}

/// The inventory entry for exactly `device_id` (no name or single-device
/// fallback: the panel always names the device it means).
fn exact(device_id: &str) -> Option<NativeDevice> {
    inventory()
        .as_ref()?
        .devices
        .iter()
        .find(|device| device.device_id == device_id)
        .cloned()
}

/// The product of the HID++ node `device_id` is reached through.
pub(crate) fn node_product(device_id: &str) -> Option<(u16, u16)> {
    exact(device_id).map(|device| (device.node.vendor_id, device.node.product_id))
}

fn remember_live(device_id: &str, update: impl FnOnce(&mut Live)) {
    let mut live = live();
    let entry = live
        .get_or_insert_with(HashMap::new)
        .entry(device_id.to_owned())
        .or_default();
    update(entry);
}

/// Reads `device_id` live - battery, DPI, report rate and, once, what they
/// can be set to - with device access held. `Ok(None)` for an id the native
/// driver does not list.
pub(crate) fn describe_held(device_id: &str) -> Result<Option<LogitechDeviceInfo>> {
    if !enabled() {
        return Ok(None);
    }
    refresh_if_empty();
    let Some(device) = exact(device_id) else {
        return Ok(None);
    };
    let chan = open_channel(&device.node)?;
    let status = futures::executor::block_on(probe::read_status(&chan, device.index, device.link()));
    let status = match status {
        Ok(status) => status,
        Err(ProbeError::Unanswered) => {
            remember_live(device_id, |live| {
                live.online = Some(false);
                live.checked_at = Some(unix_now());
            });
            let live = live();
            return Ok(Some(info_of(&device, live.as_ref().and_then(|live| live.get(device_id)))));
        }
        Err(error) => return Err(error.into()),
    };
    let needs_caps = live()
        .as_ref()
        .and_then(|live| live.get(device_id))
        .is_none_or(|live| live.capabilities.is_none());
    let capabilities = if needs_caps {
        let allow_legacy = std::env::var(probe::LEGACY_DPI_WRITE_ENV).is_ok_and(|value| value == "1");
        futures::executor::block_on(probe::read_capabilities(&chan, device.index, allow_legacy)).ok()
    } else {
        None
    };
    remember_live(device_id, |live| {
        live.status = Some(status);
        if capabilities.is_some() {
            live.capabilities = capabilities;
        }
        live.online = Some(true);
        live.checked_at = Some(unix_now());
    });
    let live = live();
    Ok(Some(info_of(&device, live.as_ref().and_then(|live| live.get(device_id)))))
}

/// Why a panel write could not be made.
#[derive(Debug, thiserror::Error)]
pub enum SetError {
    #[error("no Logitech device {0} is listed")]
    UnknownDevice(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    Rejected(String),
    #[error("the Logitech device did not answer (asleep or out of range)")]
    Unanswered,
}

/// Sets the DPI and/or report rate of exactly `device_id`, through the
/// driver's checked write path (feature confirmed, value one the device
/// lists, read back), with device access held.
pub(crate) fn set_held(
    device_id: &str,
    dpi: Option<u32>,
    polling_rate_hz: Option<u32>,
) -> std::result::Result<LogitechDeviceInfo, anyhow::Error> {
    refresh_if_empty();
    let device = exact(device_id).ok_or_else(|| SetError::UnknownDevice(device_id.to_owned()))?;
    let chan = open_channel(&device.node)?;
    let allow_legacy = std::env::var(probe::LEGACY_DPI_WRITE_ENV).is_ok_and(|value| value == "1");
    let applied = futures::executor::block_on(probe::write_settings(
        &chan,
        device.index,
        device.link(),
        dpi,
        polling_rate_hz,
        allow_legacy,
    ))
    .map_err(|error| match error {
        ProbeError::Unanswered => SetError::Unanswered,
        ProbeError::Unsupported(what) => {
            SetError::Unsupported(format!("{} does not support {what}", device.name))
        }
        ProbeError::Rejected(message) => SetError::Rejected(message),
    })?;
    tracing::info!(
        device = %device.name,
        dpi = ?applied.dpi,
        polling_rate_hz = ?applied.polling_rate_hz,
        "Applied settings to a Logitech device from the control panel"
    );
    remember_live(device_id, |live| {
        let status = live.status.get_or_insert_with(probe::Status::default);
        if applied.dpi.is_some() {
            status.dpi = applied.dpi;
        }
        if applied.polling_rate_hz.is_some() {
            status.polling_rate_hz = applied.polling_rate_hz;
        }
        live.online = Some(true);
        live.checked_at = Some(unix_now());
    });
    let live = live();
    Ok(info_of(&device, live.as_ref().and_then(|live| live.get(device_id))))
}

/// The picture-lookup model of `device_id`, for the picture endpoint.
pub(crate) fn listed_model(device_id: &str) -> Option<crate::device_images::DeviceModel> {
    exact(device_id).map(|device| model_of(&device))
}

#[cfg(test)]
pub(crate) fn set_live_for_test(
    device_id: &str,
    status: probe::Status,
    capabilities: Option<probe::Capabilities>,
) {
    remember_live(device_id, |live| {
        live.status = Some(status);
        live.capabilities = capabilities;
        live.online = Some(true);
        live.checked_at = Some(1);
    });
}

/// Installs a canned inventory for API tests: an MX Master 3 behind a
/// Unifying receiver (`Logitech:12345678`) and a corded G502
/// (`Logitech:046d:c08b`). Returns their ids.
#[cfg(test)]
pub(crate) fn test_device() -> (String, String) {
    use std::ffi::CString;
    let node = |product_id: u16, product: &str| transport::HidppNode {
        key: format!("/dev/hidraw-{product_id:04x}"),
        path: CString::new(format!("/dev/hidraw-{product_id:04x}")).unwrap(),
        short_path: None,
        vendor_id: 0x046d,
        product_id,
        serial: String::new(),
        product: product.into(),
        supports_short: true,
        supports_long: true,
    };
    let receiver = receivers::receiver_kind(0x046d, 0xc52b);
    let mut devices = devices_of(
        &node(0xc52b, "USB Receiver"),
        receiver,
        vec![Found {
            index: 1,
            name: Some("MX Master 3".into()),
            kind: Kind::Mouse,
            wpid: Some(0x4082),
            serial: Some("12345678".into()),
            generation: Some(probe::Generation::V20),
            model_ids: vec![0xb023, 0x4082],
            extended_model_id: Some(0),
        }],
    );
    devices.extend(devices_of(
        &node(0xc08b, "G502 HERO Gaming Mouse"),
        None,
        vec![Found {
            index: DIRECT_INDEX,
            name: None,
            kind: Kind::Mouse,
            wpid: None,
            serial: None,
            generation: Some(probe::Generation::V20),
            model_ids: Vec::new(),
            extended_model_id: None,
        }],
    ));
    let ids = (devices[0].device_id.clone(), devices[1].device_id.clone());
    set_inventory_for_test(devices);
    ids
}

#[cfg(test)]
pub(crate) fn set_inventory_for_test(devices: Vec<NativeDevice>) {
    *inventory() = Some(Inventory {
        signature: Vec::new(),
        probed_at: Instant::now(),
        devices,
    });
}
