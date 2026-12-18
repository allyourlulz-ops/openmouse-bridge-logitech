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

mod probe;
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

#[cfg(test)]
pub(crate) fn set_inventory_for_test(devices: Vec<NativeDevice>) {
    *inventory() = Some(Inventory {
        signature: Vec::new(),
        probed_at: Instant::now(),
        devices,
    });
}
