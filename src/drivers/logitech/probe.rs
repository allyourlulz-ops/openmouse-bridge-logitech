//! The HID++ conversations of the native Logitech driver, over any
//! `HidppChannel`: listing a receiver's paired devices, identifying a device,
//! reading its battery, DPI and report rate, and writing DPI and report rate.
//!
//! Safety rules, kept by every function here:
//!
//! - A write goes out only after the device confirmed the feature (HID++ 2.0
//!   root lookup) or register (HID++ 1.0 read) it targets, and only with a
//!   value the device itself listed as supported where it can list them.
//! - Every write is read back; a mismatch is an error.
//! - Receivers are only read: pairing registers and pings, never the
//!   notification or connection registers.

use std::{future::Future, sync::Arc, time::Duration};

use futures::{FutureExt, pin_mut, select};
use hidpp::{
    channel::HidppChannel,
    device::{Device, DeviceError},
    feature::{
        CreatableFeature,
        adjustable_dpi::AdjustableDpiFeature,
        battery_status::{BatteryStatusFeature, LegacyBatteryStatus},
        battery_voltage::{BatteryVoltageFeature, VoltageChargingStatus},
        device_information::DeviceInformationFeature,
        device_type_and_name::{DeviceType, DeviceTypeAndNameFeature},
        extended_dpi::{DpiDirection, DpiRange, ExtendedDpiFeature, SetDpiParameters},
        extended_report_rate::{
            ConnectionType, ExtendedReportRate, ExtendedReportRateFeature, ExtendedReportRateList,
        },
        report_rate::{ReportRateFeature, ReportRateList},
        unified_battery::{BatteryLevel, BatteryStatus, UnifiedBatteryFeature},
    },
    protocol::{
        ProtocolVersion,
        v10::{ErrorType, Hidpp10Error},
    },
    receiver::{RECEIVER_DEVICE_INDEX, bolt},
    register::battery::{self as battery10, BatteryRegister, StatusLevel},
};

use super::receivers::{Listing, ReceiverKind};

/// The device index of a device on a direct (USB or Bluetooth) link.
pub(crate) const DIRECT_INDEX: u8 = 0xff;
/// Some corded HID++ 1.0 devices answer on index 0 instead.
pub(crate) const DIRECT_FALLBACK_INDEX: u8 = 0x00;

/// Budget for a ping: a receiver answers for a sleeping device at once, so
/// only a device that is not there at all spends it.
pub(crate) const PING_TIMEOUT: Duration = Duration::from_millis(1500);
/// Budget for one ordinary request.
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);

/// The receiver info register and its sub-registers.
const RECEIVER_INFO: u8 = 0xb5;
const UNIFYING_PAIRING: u8 = 0x20;
const UNIFYING_EXTENDED: u8 = 0x30;
const UNIFYING_NAME: u8 = 0x40;
/// The receiver connection register: byte 1 is the paired-device count.
const RECEIVER_CONNECTIONS: u8 = 0x02;

/// HID++ 1.0 sensor-resolution register of legacy gaming mice. Only read,
/// unless `OPENMOUSE_LOGITECH_LEGACY_DPI_WRITE=1` (see [`write_settings`]).
pub(crate) const LEGACY_DPI_REGISTER: u8 = 0x63;
pub(crate) const LEGACY_DPI_WRITE_ENV: &str = "OPENMOUSE_LOGITECH_LEGACY_DPI_WRITE";

/// Runs `work` for at most `limit`.
pub(crate) async fn within<T>(limit: Duration, work: impl Future<Output = T>) -> Option<T> {
    let work = work.fuse();
    let timer = futures_timer::Delay::new(limit).fuse();
    pin_mut!(work, timer);
    select! {
        value = work => Some(value),
        _ = timer => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Mouse,
    Trackball,
    Touchpad,
    Keyboard,
    Numpad,
    Presenter,
    Remote,
    Headset,
    Other,
    Unknown,
}

impl Kind {
    /// The device-type nibble of a receiver pairing record (Unifying, Bolt).
    pub(crate) fn from_pairing_nibble(nibble: u8) -> Self {
        match nibble & 0x0f {
            0x01 => Self::Keyboard,
            0x02 => Self::Mouse,
            0x03 => Self::Numpad,
            0x04 => Self::Presenter,
            0x07 => Self::Remote,
            0x08 => Self::Trackball,
            0x09 => Self::Touchpad,
            0x0d => Self::Headset,
            0x00 => Self::Unknown,
            _ => Self::Other,
        }
    }

    fn from_device_type(kind: DeviceType) -> Self {
        match kind {
            DeviceType::Mouse => Self::Mouse,
            DeviceType::Trackball => Self::Trackball,
            DeviceType::Trackpad => Self::Touchpad,
            DeviceType::Keyboard => Self::Keyboard,
            DeviceType::Numpad => Self::Numpad,
            DeviceType::Presenter => Self::Presenter,
            DeviceType::RemoteControl => Self::Remote,
            DeviceType::Headset => Self::Headset,
            _ => Self::Other,
        }
    }

    /// Whether the device points: a profile's DPI is meant for one of these.
    pub(crate) fn is_pointer(self) -> bool {
        matches!(
            self,
            Self::Mouse | Self::Trackball | Self::Touchpad | Self::Unknown
        )
    }

    fn label(self) -> &'static str {
        match self {
            Self::Mouse => "Mouse",
            Self::Trackball => "Trackball",
            Self::Touchpad => "Touchpad",
            Self::Keyboard => "Keyboard",
            Self::Numpad => "Numpad",
            Self::Presenter => "Presenter",
            Self::Remote => "Remote",
            Self::Headset => "Headset",
            Self::Other | Self::Unknown => "Device",
        }
    }
}

/// The HID++ generation a device speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Generation {
    /// HID++ 1.0: registers (SetPoint-era devices).
    V10,
    /// HID++ 2.0 or later: features.
    V20,
}

/// A device paired to a receiver, as the receiver's records describe it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PairingRecord {
    pub slot: u8,
    pub wpid: Option<u16>,
    pub kind: Option<Kind>,
    pub codename: Option<String>,
    pub serial: Option<String>,
}

/// A device Bridge found on a HID++ node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Found {
    pub index: u8,
    pub name: Option<String>,
    pub kind: Kind,
    pub wpid: Option<u16>,
    pub serial: Option<String>,
    /// `None` when the device did not answer (asleep, out of range).
    pub generation: Option<Generation>,
    /// HID++ 2.0 DeviceInformation (0x0003): the product ids of each
    /// transport (zero when unused) and the extended model byte. Together
    /// they key the product picture (`{ext:x}{pid:04x}`, see
    /// `crate::device_images`). Empty when the device does not report them.
    pub model_ids: Vec<u16>,
    pub extended_model_id: Option<u8>,
}

impl Found {
    /// The name to show: the device's own name, else a generic one.
    pub(crate) fn display_name(&self) -> String {
        if let Some(name) = self.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            if name.to_ascii_lowercase().starts_with("logitech")
                || name.to_ascii_lowercase().starts_with("logi ")
            {
                return name.to_owned();
            }
            return format!("Logitech {name}");
        }
        match self.wpid {
            Some(wpid) => format!("Logitech {} ({wpid:04X})", self.kind.label()),
            None => format!("Logitech {}", self.kind.label()),
        }
    }
}

/// How a device is linked to the host, for features that ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Link {
    Wired,
    Wireless,
}

/// The protocol generation of the device at `index`, or `None` when nothing
/// answered there.
pub(crate) async fn ping(chan: &HidppChannel, index: u8) -> Option<Generation> {
    match within(PING_TIMEOUT, hidpp::protocol::determine_version(chan, index)).await {
        Some(Ok(Some(ProtocolVersion::V10))) => Some(Generation::V10),
        Some(Ok(Some(ProtocolVersion::V20 { .. }))) => Some(Generation::V20),
        _ => None,
    }
}

/// Lists the devices paired to a receiver. Reads only.
pub(crate) async fn list_receiver(chan: &Arc<HidppChannel>, kind: ReceiverKind) -> Vec<Found> {
    let records = match kind.listing {
        Listing::Bolt => match bolt_records(chan, kind.slots).await {
            Some(records) => records,
            None => ping_records(chan, kind.slots).await,
        },
        Listing::UnifyingRegisters => match unifying_records(chan, kind.slots).await {
            Some(records) => records,
            None => ping_records(chan, kind.slots).await,
        },
        Listing::Ping => ping_records(chan, kind.slots).await,
    };
    let mut found = Vec::new();
    for record in records {
        found.push(identify(chan, record.slot, Some(record)).await);
    }
    found
}

/// Bolt pairing records, or `None` when the receiver does not answer them.
async fn bolt_records(chan: &Arc<HidppChannel>, slots: u8) -> Option<Vec<PairingRecord>> {
    let receiver = bolt::Receiver::new(Arc::clone(chan)).ok()?;
    let mut records = Vec::new();
    for slot in 1..=slots {
        let info = match within(REQUEST_TIMEOUT, receiver.get_device_pairing_information(slot))
            .await
        {
            Some(Ok(info)) => info,
            // An empty slot answers with a register error.
            Some(Err(hidpp::receiver::ReceiverError::Protocol(Hidpp10Error::RegisterAccess(
                ErrorType::InvalidAddress | ErrorType::InvalidSubId,
            )))) if slot == 1 => return None,
            Some(Err(_)) => continue,
            None => return (!records.is_empty()).then_some(records),
        };
        if info.wpid == 0 {
            continue;
        }
        let codename = within(REQUEST_TIMEOUT, receiver.get_device_codename(slot))
            .await
            .and_then(Result::ok)
            .filter(|name| !name.trim().is_empty());
        let unit = info.unit_id;
        records.push(PairingRecord {
            slot,
            wpid: Some(info.wpid),
            kind: Some(Kind::from_pairing_nibble(u8::from(info.kind))),
            codename,
            serial: serial_text(&unit),
        });
    }
    Some(records)
}

/// A unit id as text, or `None` when it carries nothing.
pub(crate) fn serial_text(bytes: &[u8]) -> Option<String> {
    if bytes.iter().all(|byte| *byte == 0) || bytes.iter().all(|byte| *byte == 0xff) {
        return None;
    }
    Some(bytes.iter().map(|byte| format!("{byte:02X}")).collect())
}

/// Decodes a Unifying pairing record (`0xB5`, sub-register `0x2N`).
/// Layout after the sub-register echo: destination id, report interval,
/// wireless PID (big-endian), two reserved bytes, the device-type nibble.
pub(crate) fn decode_unifying_pairing(slot: u8, data: &[u8; 16]) -> Option<PairingRecord> {
    let wpid = u16::from_be_bytes([data[3], data[4]]);
    if wpid == 0 || wpid == 0xffff {
        return None;
    }
    Some(PairingRecord {
        slot,
        wpid: Some(wpid),
        kind: Some(Kind::from_pairing_nibble(data[7])),
        codename: None,
        serial: None,
    })
}

/// Decodes a Unifying device-name record (`0xB5`, sub-register `0x4N`): a
/// length byte, then that many ASCII bytes.
pub(crate) fn decode_unifying_name(data: &[u8; 16]) -> Option<String> {
    let length = usize::from(data[1]).min(14);
    let name = String::from_utf8_lossy(&data[2..2 + length])
        .trim_matches(char::from(0))
        .trim()
        .to_owned();
    (!name.is_empty()).then_some(name)
}

/// What the Unifying pairing register said about one slot.
#[derive(Clone, Debug, PartialEq, Eq)]
enum SlotAnswer {
    Paired(PairingRecord),
    /// A record with no device in it, or the receiver's "invalid value" for
    /// an empty slot.
    Empty,
    /// No usable answer (another error, or no reply in time).
    Unknown,
}

/// Unifying pairing records, or `None` when the receiver does not implement
/// the pairing register (some Nano receivers).
///
/// A Nano receiver can answer every pairing read as if the slot were empty
/// (the `0xC534` class bundled with the M220 and MK270 does not keep
/// Unifying pairing records). So when the register lists nobody, or lists
/// fewer devices than the receiver's connection count (register `0x02`), the
/// slots it did not account for are pinged as well.
async fn unifying_records(chan: &HidppChannel, slots: u8) -> Option<Vec<PairingRecord>> {
    let mut answers = Vec::new();
    let mut silent = false;
    for slot in 1..=slots {
        let answer = match unifying_slot(chan, slot).await {
            Ok(answer) => answer,
            Err(SlotFailure::NoRegister) if slot == 1 => return None,
            Err(SlotFailure::NoRegister) => SlotAnswer::Unknown,
            Err(SlotFailure::Silent) if slot == 1 => return None,
            Err(SlotFailure::Silent) => {
                silent = true;
                break;
            }
        };
        answers.push((slot, answer));
    }
    let mut records: Vec<PairingRecord> = answers
        .iter()
        .filter_map(|(_, answer)| match answer {
            SlotAnswer::Paired(record) => Some(record.clone()),
            _ => None,
        })
        .collect();
    let connected = connected_count(chan).await;
    let short_of_count = connected.is_some_and(|count| usize::from(count) > records.len());
    let to_ping: Vec<u8> = (1..=slots)
        .filter(|slot| !records.iter().any(|record| record.slot == *slot))
        .filter(|slot| records.is_empty() || !silent || answers.iter().any(|(a, _)| a == slot))
        .filter(|slot| {
            records.is_empty()
                || short_of_count
                || !answers
                    .iter()
                    .any(|(answered, answer)| answered == slot && *answer == SlotAnswer::Empty)
        })
        .collect();
    for slot in to_ping {
        if ping(chan, slot).await.is_some() {
            records.push(PairingRecord {
                slot,
                ..PairingRecord::default()
            });
        }
    }
    records.sort_by_key(|record| record.slot);
    Some(records)
}

enum SlotFailure {
    /// The receiver has no pairing register at all.
    NoRegister,
    /// Nothing answered in time.
    Silent,
}

async fn unifying_slot(chan: &HidppChannel, slot: u8) -> Result<SlotAnswer, SlotFailure> {
    let sub = UNIFYING_PAIRING + slot - 1;
    let data = match within(
        REQUEST_TIMEOUT,
        chan.read_long_sub_register(RECEIVER_DEVICE_INDEX, RECEIVER_INFO, sub, [0, 0]),
    )
    .await
    {
        Some(Ok(data)) => data,
        Some(Err(Hidpp10Error::RegisterAccess(
            ErrorType::InvalidAddress | ErrorType::InvalidSubId,
        ))) => return Err(SlotFailure::NoRegister),
        Some(Err(Hidpp10Error::RegisterAccess(ErrorType::InvalidValue))) => {
            return Ok(SlotAnswer::Empty);
        }
        Some(Err(_)) => return Ok(SlotAnswer::Unknown),
        None => return Err(SlotFailure::Silent),
    };
    let Some(mut record) = decode_unifying_pairing(slot, &data) else {
        return Ok(SlotAnswer::Empty);
    };
    record.serial = within(
        REQUEST_TIMEOUT,
        chan.read_long_sub_register(
            RECEIVER_DEVICE_INDEX,
            RECEIVER_INFO,
            UNIFYING_EXTENDED + slot - 1,
            [0, 0],
        ),
    )
    .await
    .and_then(Result::ok)
    .and_then(|data| serial_text(&data[1..5]));
    record.codename = within(
        REQUEST_TIMEOUT,
        chan.read_long_sub_register(
            RECEIVER_DEVICE_INDEX,
            RECEIVER_INFO,
            UNIFYING_NAME + slot - 1,
            [0, 0],
        ),
    )
    .await
    .and_then(Result::ok)
    .and_then(|data| decode_unifying_name(&data));
    Ok(SlotAnswer::Paired(record))
}

/// The receiver's count of paired devices (HID++ 1.0 register `0x02`), when
/// it answers.
async fn connected_count(chan: &HidppChannel) -> Option<u8> {
    match within(
        PING_TIMEOUT,
        chan.read_register(RECEIVER_DEVICE_INDEX, RECEIVER_CONNECTIONS, [0, 0, 0]),
    )
    .await
    {
        Some(Ok(data)) => Some(data[1]),
        _ => None,
    }
}

/// Slots that answer a ping. Finds only devices that are awake.
async fn ping_records(chan: &HidppChannel, slots: u8) -> Vec<PairingRecord> {
    let mut records = Vec::new();
    for slot in 1..=slots {
        if ping(chan, slot).await.is_some() {
            records.push(PairingRecord {
                slot,
                ..PairingRecord::default()
            });
        }
    }
    records
}

/// Identifies the device at `index`: its protocol, and for HID++ 2.0 its own
/// name and type. `record` is what the receiver knows of it, if anything.
pub(crate) async fn identify(
    chan: &Arc<HidppChannel>,
    index: u8,
    record: Option<PairingRecord>,
) -> Found {
    let record = record.unwrap_or_default();
    let mut found = Found {
        index,
        name: record.codename.clone(),
        kind: record.kind.unwrap_or(Kind::Unknown),
        wpid: record.wpid,
        serial: record.serial.clone(),
        generation: ping(chan, index).await,
        model_ids: Vec::new(),
        extended_model_id: None,
    };
    if found.generation == Some(Generation::V20)
        && let Some(Ok(mut device)) =
            within(PING_TIMEOUT, Device::new(Arc::clone(chan), index)).await
        && let Some(names) = feature::<DeviceTypeAndNameFeature>(&mut device).await
    {
        if let Some(Ok(name)) = within(REQUEST_TIMEOUT, names.get_whole_device_name()).await {
            let name = name.trim().to_owned();
            if !name.is_empty() {
                found.name = Some(name);
            }
        }
        if let Some(Ok(kind)) = within(REQUEST_TIMEOUT, names.get_device_type()).await {
            found.kind = Kind::from_device_type(kind);
        }
        if let Some(info) = feature::<DeviceInformationFeature>(&mut device).await
            && let Some(Ok(info)) = within(REQUEST_TIMEOUT, info.get_device_info()).await
        {
            found.model_ids = info.model_id.into_iter().filter(|id| *id != 0).collect();
            found.extended_model_id = Some(info.extended_model_id);
        }
    }
    found
}

/// The device's implementation of `F` when its root confirms the feature.
async fn feature<F: CreatableFeature>(device: &mut Device) -> Option<Arc<F>> {
    feature_with_version::<F>(device).await.map(|(f, _)| f)
}

async fn feature_with_version<F: CreatableFeature>(device: &mut Device) -> Option<(Arc<F>, u8)> {
    let info = within(REQUEST_TIMEOUT, device.root().get_feature(F::ID))
        .await?
        .ok()??;
    Some((device.add_feature::<F>(info.index), info.version))
}

/// A battery reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Battery {
    pub percent: u8,
    pub charging: bool,
}

/// What a device reports about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Status {
    pub battery: Option<Battery>,
    pub dpi: Option<u32>,
    pub polling_rate_hz: Option<u32>,
    pub name: Option<String>,
}

/// Why a status read or a write could not complete.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ProbeError {
    #[error("the Logitech device did not answer (asleep or out of range)")]
    Unanswered,
    #[error("the Logitech device does not support {0}")]
    Unsupported(&'static str),
    #[error("{0}")]
    Rejected(String),
}

/// The percent shown for a coarse level.
fn level_percent(level: BatteryLevel) -> u8 {
    match level {
        BatteryLevel::Full => 100,
        BatteryLevel::Good => 60,
        BatteryLevel::Low => 20,
        BatteryLevel::Critical => 5,
        _ => 50,
    }
}

fn status_level_percent(level: StatusLevel) -> u8 {
    match level {
        StatusLevel::Full => 100,
        StatusLevel::Good => 60,
        StatusLevel::Low => 20,
        StatusLevel::Critical => 5,
        StatusLevel::Empty => 0,
        _ => 50,
    }
}

/// An estimate of a single-cell lithium battery's charge from its voltage
/// under light load: linear between points of a typical discharge curve.
pub(crate) fn voltage_percent(millivolts: u16) -> u8 {
    const CURVE: [(u16, u8); 8] = [
        (3500, 0),
        (3600, 5),
        (3700, 15),
        (3750, 30),
        (3800, 45),
        (3900, 65),
        (4050, 90),
        (4150, 100),
    ];
    if millivolts <= CURVE[0].0 {
        return 0;
    }
    for pair in CURVE.windows(2) {
        let ((v0, p0), (v1, p1)) = (pair[0], pair[1]);
        if millivolts <= v1 {
            let span = u32::from(v1 - v0);
            let into = u32::from(millivolts - v0);
            let rise = u32::from(p1 - p0);
            return p0 + u8::try_from(into * rise / span).unwrap_or(0);
        }
    }
    100
}

/// Report interval in milliseconds to a rate in Hz.
pub(crate) fn interval_hz(milliseconds: u8) -> Option<u32> {
    (milliseconds > 0).then(|| 1000 / u32::from(milliseconds))
}

pub(crate) fn extended_rate_hz(rate: ExtendedReportRate) -> u32 {
    match rate {
        ExtendedReportRate::Hz125 => 125,
        ExtendedReportRate::Hz250 => 250,
        ExtendedReportRate::Hz500 => 500,
        ExtendedReportRate::Hz1000 => 1000,
        ExtendedReportRate::Hz2000 => 2000,
        ExtendedReportRate::Hz4000 => 4000,
        ExtendedReportRate::Hz8000 => 8000,
        _ => 0,
    }
}

fn extended_rate_for(hz: u32) -> Option<(ExtendedReportRate, ExtendedReportRateList)> {
    Some(match hz {
        125 => (ExtendedReportRate::Hz125, ExtendedReportRateList::HZ_125),
        250 => (ExtendedReportRate::Hz250, ExtendedReportRateList::HZ_250),
        500 => (ExtendedReportRate::Hz500, ExtendedReportRateList::HZ_500),
        1000 => (ExtendedReportRate::Hz1000, ExtendedReportRateList::HZ_1000),
        2000 => (ExtendedReportRate::Hz2000, ExtendedReportRateList::HZ_2000),
        4000 => (ExtendedReportRate::Hz4000, ExtendedReportRateList::HZ_4000),
        8000 => (ExtendedReportRate::Hz8000, ExtendedReportRateList::HZ_8000),
        _ => return None,
    })
}

/// The 0x8060 interval for a rate, when the rate is a whole interval.
fn interval_for(hz: u32) -> Option<(u8, ReportRateList)> {
    if hz == 0 || 1000 % hz != 0 {
        return None;
    }
    let ms = u8::try_from(1000 / hz).ok()?;
    let flag = ReportRateList::from_bits(1u8.checked_shl(u32::from(ms.checked_sub(1)?))?)?;
    Some((ms, flag))
}

/// Decodes the legacy sensor-resolution register: X and Y resolution as
/// little-endian `u16`s. `None` for a value that is not a plausible DPI
/// (another layout, which Bridge then leaves alone).
pub(crate) fn decode_legacy_dpi(data: &[u8; 16]) -> Option<u32> {
    let x = u16::from_le_bytes([data[0], data[1]]);
    let y = u16::from_le_bytes([data[2], data[3]]);
    let plausible = |value: u16| (100..=12_000).contains(&value) && value % 25 == 0;
    (plausible(x) && (y == x || y == 0)).then_some(u32::from(x))
}

fn encode_legacy_dpi(current: &[u8; 16], dpi: u16) -> [u8; 16] {
    let mut data = *current;
    data[0..2].copy_from_slice(&dpi.to_le_bytes());
    if u16::from_le_bytes([current[2], current[3]]) != 0 {
        data[2..4].copy_from_slice(&dpi.to_le_bytes());
    }
    data
}

/// Reads the battery, DPI and report rate of the device at `index`.
pub(crate) async fn read_status(
    chan: &Arc<HidppChannel>,
    index: u8,
    link: Link,
) -> Result<Status, ProbeError> {
    match ping(chan, index).await {
        None => Err(ProbeError::Unanswered),
        Some(Generation::V10) => Ok(read_status_v10(chan, index).await),
        Some(Generation::V20) => read_status_v20(chan, index, link).await,
    }
}

async fn open_v20(chan: &Arc<HidppChannel>, index: u8) -> Result<Device, ProbeError> {
    match within(PING_TIMEOUT, Device::new(Arc::clone(chan), index)).await {
        Some(Ok(device)) => Ok(device),
        Some(Err(DeviceError::UnsupportedProtocolVersion)) => {
            Err(ProbeError::Unsupported("HID++ 2.0"))
        }
        _ => Err(ProbeError::Unanswered),
    }
}

async fn read_status_v20(
    chan: &Arc<HidppChannel>,
    index: u8,
    link: Link,
) -> Result<Status, ProbeError> {
    let mut device = open_v20(chan, index).await?;
    let mut status = Status {
        battery: battery_v20(&mut device).await,
        ..Status::default()
    };
    status.dpi = dpi_v20(&mut device).await;
    status.polling_rate_hz = rate_v20(&mut device, link).await;
    if let Some(names) = feature::<DeviceTypeAndNameFeature>(&mut device).await
        && let Some(Ok(name)) = within(REQUEST_TIMEOUT, names.get_whole_device_name()).await
    {
        status.name = Some(name.trim().to_owned()).filter(|name| !name.is_empty());
    }
    Ok(status)
}

async fn battery_v20(device: &mut Device) -> Option<Battery> {
    if let Some(unified) = feature::<UnifiedBatteryFeature>(device).await {
        let capabilities = within(REQUEST_TIMEOUT, unified.get_battery_capabilities())
            .await
            .and_then(Result::ok);
        if let Some(Ok(info)) = within(REQUEST_TIMEOUT, unified.get_battery_info()).await {
            let percent = if capabilities.is_some_and(|caps| caps.percentage)
                || info.charging_percentage > 0
            {
                info.charging_percentage.min(100)
            } else {
                level_percent(info.level)
            };
            let charging = matches!(
                info.status,
                BatteryStatus::Charging | BatteryStatus::ChargingNearlyFull | BatteryStatus::ChargingSlow
            );
            let percent = if info.status == BatteryStatus::Full {
                100
            } else {
                percent
            };
            return Some(Battery { percent, charging });
        }
    }
    if let Some(legacy) = feature::<BatteryStatusFeature>(device).await
        && let Some(Ok(info)) = within(REQUEST_TIMEOUT, legacy.get_battery_level_status()).await
    {
        let charging = matches!(
            info.status,
            LegacyBatteryStatus::Recharging
                | LegacyBatteryStatus::AlmostFull
                | LegacyBatteryStatus::SlowRecharge
        );
        let percent = match info.status {
            LegacyBatteryStatus::Full => 100,
            LegacyBatteryStatus::AlmostFull if info.discharge_level == 0 => 90,
            _ if info.discharge_level == 0 && charging => 50,
            _ => info.discharge_level.min(100),
        };
        return Some(Battery { percent, charging });
    }
    if let Some(voltage) = feature::<BatteryVoltageFeature>(device).await
        && let Some(Ok(info)) = within(REQUEST_TIMEOUT, voltage.get_battery_info()).await
    {
        let charging = matches!(
            info.status,
            VoltageChargingStatus::Charging
                | VoltageChargingStatus::ChargingFast
                | VoltageChargingStatus::ChargingSlow
        );
        let percent = if info.status == VoltageChargingStatus::Full {
            100
        } else {
            voltage_percent(info.voltage_mv)
        };
        return Some(Battery { percent, charging });
    }
    None
}

async fn dpi_v20(device: &mut Device) -> Option<u32> {
    if let Some(extended) = feature::<ExtendedDpiFeature>(device).await
        && let Some(Ok(params)) = within(REQUEST_TIMEOUT, extended.get_sensor_dpi_parameters(0)).await
        && params.dpi_x > 0
    {
        return Some(u32::from(params.dpi_x));
    }
    if let Some(adjustable) = feature::<AdjustableDpiFeature>(device).await
        && let Some(Ok(dpi)) = within(REQUEST_TIMEOUT, adjustable.get_sensor_dpi(0)).await
        && dpi > 0
    {
        return Some(u32::from(dpi));
    }
    None
}

fn connection_type(link: Link) -> ConnectionType {
    match link {
        Link::Wired => ConnectionType::Wired,
        Link::Wireless => ConnectionType::GamingWireless,
    }
}

async fn rate_v20(device: &mut Device, link: Link) -> Option<u32> {
    if let Some(extended) = feature::<ExtendedReportRateFeature>(device).await
        && let Some(Ok(rate)) =
            within(REQUEST_TIMEOUT, extended.get_report_rate(connection_type(link))).await
    {
        let hz = extended_rate_hz(rate);
        if hz > 0 {
            return Some(hz);
        }
    }
    if let Some(rate) = feature::<ReportRateFeature>(device).await
        && let Some(Ok(ms)) = within(REQUEST_TIMEOUT, rate.get_report_rate()).await
    {
        return interval_hz(ms);
    }
    None
}

async fn read_status_v10(chan: &HidppChannel, index: u8) -> Status {
    let mut status = Status::default();
    if let Some(Ok(reading)) =
        within(REQUEST_TIMEOUT, battery10::read_charge(chan, index)).await
    {
        status.battery = Some(Battery {
            percent: reading.percentage.min(100),
            charging: reading.charging != battery10::ChargingState::Discharging,
        });
    } else if let Some(Ok(reading)) =
        within(REQUEST_TIMEOUT, battery10::read_status(chan, index)).await
    {
        let charging = reading.charging != battery10::ChargingState::Discharging;
        status.battery = Some(Battery {
            percent: match (reading.level, reading.charging) {
                (_, battery10::ChargingState::Full) => 100,
                (Some(level), _) => status_level_percent(level),
                (None, _) => 50,
            },
            charging,
        });
    }
    if let Some(Ok(data)) = within(
        REQUEST_TIMEOUT,
        chan.read_long_register(index, LEGACY_DPI_REGISTER, [0; 3]),
    )
    .await
    {
        status.dpi = decode_legacy_dpi(&data);
    }
    status
}

/// What a write changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Applied {
    pub dpi: Option<u32>,
    pub polling_rate_hz: Option<u32>,
}

/// Sets the DPI and/or report rate of the device at `index`, each only through
/// a feature or register the device confirmed, then reads each back.
pub(crate) async fn write_settings(
    chan: &Arc<HidppChannel>,
    index: u8,
    link: Link,
    dpi: Option<u32>,
    polling_rate_hz: Option<u32>,
    allow_legacy_dpi_write: bool,
) -> Result<Applied, ProbeError> {
    match ping(chan, index).await {
        None => Err(ProbeError::Unanswered),
        Some(Generation::V10) => {
            if polling_rate_hz.is_some() {
                return Err(ProbeError::Unsupported(
                    "report-rate changes over HID++ 1.0",
                ));
            }
            let mut applied = Applied::default();
            if let Some(dpi) = dpi {
                applied.dpi = Some(write_dpi_v10(chan, index, dpi, allow_legacy_dpi_write).await?);
            }
            Ok(applied)
        }
        Some(Generation::V20) => {
            let mut device = open_v20(chan, index).await?;
            // Confirm everything that was asked for before writing anything.
            let dpi_target = match dpi {
                Some(dpi) => Some(plan_dpi_v20(&mut device, dpi).await?),
                None => None,
            };
            let rate_target = match polling_rate_hz {
                Some(hz) => Some(plan_rate_v20(&mut device, hz).await?),
                None => None,
            };
            let mut applied = Applied::default();
            if let Some(plan) = dpi_target {
                applied.dpi = Some(apply_dpi_v20(plan).await?);
            }
            if let Some(plan) = rate_target {
                applied.polling_rate_hz = Some(apply_rate_v20(plan, link).await?);
            }
            Ok(applied)
        }
    }
}

fn rejected(what: &str, error: impl std::fmt::Display) -> ProbeError {
    ProbeError::Rejected(format!("{what}: {error}"))
}

enum DpiPlan {
    Extended {
        feature: Arc<ExtendedDpiFeature>,
        params: SetDpiParameters,
        dpi: u16,
    },
    Adjustable {
        feature: Arc<AdjustableDpiFeature>,
        dpi: u16,
    },
}

async fn plan_dpi_v20(device: &mut Device, dpi: u32) -> Result<DpiPlan, ProbeError> {
    let value = u16::try_from(dpi)
        .ok()
        .filter(|value| *value > 0)
        .ok_or_else(|| ProbeError::Rejected(format!("{dpi} DPI is out of range")))?;
    if let Some(extended) = feature::<ExtendedDpiFeature>(device).await {
        let capabilities = within(REQUEST_TIMEOUT, extended.get_sensor_capabilities(0))
            .await
            .ok_or(ProbeError::Unanswered)?
            .map_err(|error| rejected("reading the sensor capabilities", error))?;
        let current = within(REQUEST_TIMEOUT, extended.get_sensor_dpi_parameters(0))
            .await
            .ok_or(ProbeError::Unanswered)?
            .map_err(|error| rejected("reading the sensor DPI", error))?;
        let ranges = within(
            REQUEST_TIMEOUT,
            extended.get_sensor_dpi_ranges(0, DpiDirection::X),
        )
        .await
        .ok_or(ProbeError::Unanswered)?
        .map_err(|error| rejected("reading the supported DPI ranges", error))?;
        if !dpi_ranges_allow(&ranges, value) {
            return Err(ProbeError::Rejected(format!(
                "{dpi} DPI is not one this sensor supports"
            )));
        }
        let params = SetDpiParameters::for_sensor(
            capabilities.capabilities,
            value,
            value,
            current.lod,
        );
        return Ok(DpiPlan::Extended {
            feature: extended,
            params,
            dpi: value,
        });
    }
    if let Some(adjustable) = feature::<AdjustableDpiFeature>(device).await {
        let list = within(REQUEST_TIMEOUT, adjustable.get_sensor_dpi_list(0))
            .await
            .ok_or(ProbeError::Unanswered)?
            .map_err(|error| rejected("reading the supported DPI values", error))?;
        if !list.contains(&value) {
            return Err(ProbeError::Rejected(format!(
                "{dpi} DPI is not one this sensor supports"
            )));
        }
        return Ok(DpiPlan::Adjustable {
            feature: adjustable,
            dpi: value,
        });
    }
    Err(ProbeError::Unsupported("DPI changes"))
}

/// Whether `value` is one of the DPI values `ranges` describe.
pub(crate) fn dpi_ranges_allow(ranges: &[DpiRange], value: u16) -> bool {
    ranges.iter().any(|range| match *range {
        DpiRange::Fixed(fixed) => fixed == value,
        DpiRange::Stepped { from, to, step } => {
            (from..=to).contains(&value) && (value == to || step == 0 || (value - from) % step == 0)
        }
    })
}

async fn apply_dpi_v20(plan: DpiPlan) -> Result<u32, ProbeError> {
    match plan {
        DpiPlan::Extended {
            feature,
            params,
            dpi,
        } => {
            within(
                REQUEST_TIMEOUT,
                feature.set_sensor_dpi_parameters(0, params),
            )
            .await
            .ok_or(ProbeError::Unanswered)?
            .map_err(|error| rejected("setting the DPI", error))?;
            let readback = within(REQUEST_TIMEOUT, feature.get_sensor_dpi_parameters(0))
                .await
                .ok_or(ProbeError::Unanswered)?
                .map_err(|error| rejected("reading the DPI back", error))?;
            confirm("DPI", u32::from(dpi), u32::from(readback.dpi_x))
        }
        DpiPlan::Adjustable { feature, dpi } => {
            within(REQUEST_TIMEOUT, feature.set_sensor_dpi(0, dpi))
                .await
                .ok_or(ProbeError::Unanswered)?
                .map_err(|error| rejected("setting the DPI", error))?;
            let readback = within(REQUEST_TIMEOUT, feature.get_sensor_dpi(0))
                .await
                .ok_or(ProbeError::Unanswered)?
                .map_err(|error| rejected("reading the DPI back", error))?;
            confirm("DPI", u32::from(dpi), u32::from(readback))
        }
    }
}

fn confirm(what: &str, wanted: u32, readback: u32) -> Result<u32, ProbeError> {
    if wanted == readback {
        Ok(wanted)
    } else {
        Err(ProbeError::Rejected(format!(
            "the device kept {readback} instead of {wanted} ({what})"
        )))
    }
}

enum RatePlan {
    Extended {
        feature: Arc<ExtendedReportRateFeature>,
        rate: ExtendedReportRate,
        hz: u32,
    },
    Interval {
        feature: Arc<ReportRateFeature>,
        ms: u8,
        hz: u32,
    },
}

async fn plan_rate_v20(device: &mut Device, hz: u32) -> Result<RatePlan, ProbeError> {
    if let Some(extended) = feature::<ExtendedReportRateFeature>(device).await {
        let supported = within(REQUEST_TIMEOUT, extended.get_actual_report_rate_list())
            .await
            .ok_or(ProbeError::Unanswered)?
            .map_err(|error| rejected("reading the supported report rates", error))?;
        let Some((rate, flag)) = extended_rate_for(hz).filter(|(_, flag)| supported.contains(*flag))
        else {
            return Err(ProbeError::Rejected(format!(
                "{hz} Hz is not a report rate this connection supports"
            )));
        };
        let _ = flag;
        return Ok(RatePlan::Extended {
            feature: extended,
            rate,
            hz,
        });
    }
    if let Some(interval) = feature::<ReportRateFeature>(device).await {
        let supported = within(REQUEST_TIMEOUT, interval.get_report_rate_list())
            .await
            .ok_or(ProbeError::Unanswered)?
            .map_err(|error| rejected("reading the supported report rates", error))?;
        let Some((ms, _)) = interval_for(hz).filter(|(_, flag)| supported.contains(*flag)) else {
            return Err(ProbeError::Rejected(format!(
                "{hz} Hz is not a report rate this device supports"
            )));
        };
        return Ok(RatePlan::Interval {
            feature: interval,
            ms,
            hz,
        });
    }
    Err(ProbeError::Unsupported("report-rate changes"))
}

async fn apply_rate_v20(plan: RatePlan, link: Link) -> Result<u32, ProbeError> {
    match plan {
        RatePlan::Extended { feature, rate, hz } => {
            within(REQUEST_TIMEOUT, feature.set_report_rate(rate))
                .await
                .ok_or(ProbeError::Unanswered)?
                .map_err(|error| rejected("setting the report rate", error))?;
            let readback = within(REQUEST_TIMEOUT, feature.get_report_rate(connection_type(link)))
                .await
                .ok_or(ProbeError::Unanswered)?
                .map_err(|error| rejected("reading the report rate back", error))?;
            confirm("report rate", hz, extended_rate_hz(readback))
        }
        RatePlan::Interval { feature, ms, hz } => {
            within(REQUEST_TIMEOUT, feature.set_report_rate(ms))
                .await
                .ok_or(ProbeError::Unanswered)?
                .map_err(|error| rejected("setting the report rate", error))?;
            let readback = within(REQUEST_TIMEOUT, feature.get_report_rate())
                .await
                .ok_or(ProbeError::Unanswered)?
                .map_err(|error| rejected("reading the report rate back", error))?;
            confirm("report rate", hz, interval_hz(readback).unwrap_or(0))
        }
    }
}

/// Writes the legacy sensor-resolution register, only when the user opted in
/// and the register is present with a layout Bridge recognises. Restores the
/// old value if the readback disagrees.
async fn write_dpi_v10(
    chan: &HidppChannel,
    index: u8,
    dpi: u32,
    allowed: bool,
) -> Result<u32, ProbeError> {
    let current = match within(
        REQUEST_TIMEOUT,
        chan.read_long_register(index, LEGACY_DPI_REGISTER, [0; 3]),
    )
    .await
    {
        None => return Err(ProbeError::Unanswered),
        Some(Err(_)) => return Err(ProbeError::Unsupported("DPI changes over HID++ 1.0")),
        Some(Ok(data)) => data,
    };
    if decode_legacy_dpi(&current).is_none() {
        return Err(ProbeError::Unsupported(
            "DPI changes on this HID++ 1.0 sensor layout",
        ));
    }
    if !allowed {
        return Err(ProbeError::Unsupported(
            "DPI changes over HID++ 1.0 unless OPENMOUSE_LOGITECH_LEGACY_DPI_WRITE=1",
        ));
    }
    let value = u16::try_from(dpi)
        .ok()
        .filter(|value| (100..=12_000).contains(value) && value % 25 == 0)
        .ok_or_else(|| ProbeError::Rejected(format!("{dpi} DPI is out of range")))?;
    within(
        REQUEST_TIMEOUT,
        chan.write_long_register(index, LEGACY_DPI_REGISTER, encode_legacy_dpi(&current, value)),
    )
    .await
    .ok_or(ProbeError::Unanswered)?
    .map_err(|error| rejected("setting the DPI", error))?;
    let readback = within(
        REQUEST_TIMEOUT,
        chan.read_long_register(index, LEGACY_DPI_REGISTER, [0; 3]),
    )
    .await
    .ok_or(ProbeError::Unanswered)?
    .map_err(|error| rejected("reading the DPI back", error))?;
    let kept = decode_legacy_dpi(&readback).unwrap_or(0);
    if kept != u32::from(value) {
        let _ = within(
            REQUEST_TIMEOUT,
            chan.write_long_register(index, LEGACY_DPI_REGISTER, current),
        )
        .await;
    }
    confirm("DPI", u32::from(value), kept)
}

/// A stepped DPI range the sensor accepts (`step` 0 for a single value).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DpiSpan {
    pub min: u32,
    pub max: u32,
    pub step: u32,
}

/// What the device itself says it can be set to. Every list comes from the
/// device (a feature it confirmed); nothing here is guessed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Capabilities {
    /// ExtendedAdjustableDpi (0x2202) ranges.
    pub dpi_ranges: Vec<DpiSpan>,
    /// AdjustableDpi (0x2201) values, or the fixed values among 0x2202's.
    pub dpi_values: Vec<u32>,
    /// Whether a DPI write would go through (the same checks `write_settings`
    /// makes before writing).
    pub dpi_writable: bool,
    /// Report rates the current connection supports, in Hz.
    pub report_rates: Vec<u32>,
    pub report_rate_writable: bool,
}

/// The report rates an ExtendedAdjustableReportRate list names.
pub(crate) fn extended_list_hz(list: ExtendedReportRateList) -> Vec<u32> {
    [125, 250, 500, 1000, 2000, 4000, 8000]
        .into_iter()
        .filter(|hz| extended_rate_for(*hz).is_some_and(|(_, flag)| list.contains(flag)))
        .collect()
}

/// The report rates a ReportRate (0x8060) interval list names, fastest last.
pub(crate) fn interval_list_hz(list: ReportRateList) -> Vec<u32> {
    let mut rates: Vec<u32> = (1u8..=8)
        .filter(|ms| list.bits() & (1 << (ms - 1)) != 0)
        .filter(|ms| 1000 % u32::from(*ms) == 0)
        .filter_map(interval_hz)
        .collect();
    rates.sort_unstable();
    rates
}

/// Reads what DPI and report rate the device at `index` accepts, through the
/// same features `write_settings` writes with. Read-only.
pub(crate) async fn read_capabilities(
    chan: &Arc<HidppChannel>,
    index: u8,
    allow_legacy_dpi_write: bool,
) -> Result<Capabilities, ProbeError> {
    match ping(chan, index).await {
        None => Err(ProbeError::Unanswered),
        Some(Generation::V10) => {
            let mut caps = Capabilities::default();
            if allow_legacy_dpi_write
                && let Some(Ok(data)) = within(
                    REQUEST_TIMEOUT,
                    chan.read_long_register(index, LEGACY_DPI_REGISTER, [0; 3]),
                )
                .await
                && decode_legacy_dpi(&data).is_some()
            {
                caps.dpi_ranges.push(DpiSpan {
                    min: 100,
                    max: 12_000,
                    step: 25,
                });
                caps.dpi_writable = true;
            }
            Ok(caps)
        }
        Some(Generation::V20) => {
            let mut device = open_v20(chan, index).await?;
            let mut caps = Capabilities::default();
            if let Some(extended) = feature::<ExtendedDpiFeature>(&mut device).await {
                if let Some(Ok(ranges)) = within(
                    REQUEST_TIMEOUT,
                    extended.get_sensor_dpi_ranges(0, DpiDirection::X),
                )
                .await
                {
                    for range in ranges {
                        match range {
                            DpiRange::Fixed(value) => caps.dpi_values.push(u32::from(value)),
                            DpiRange::Stepped { from, to, step } => caps.dpi_ranges.push(DpiSpan {
                                min: u32::from(from),
                                max: u32::from(to),
                                step: u32::from(step),
                            }),
                        }
                    }
                    caps.dpi_writable = !caps.dpi_ranges.is_empty() || !caps.dpi_values.is_empty();
                }
            } else if let Some(adjustable) = feature::<AdjustableDpiFeature>(&mut device).await
                && let Some(Ok(list)) = within(REQUEST_TIMEOUT, adjustable.get_sensor_dpi_list(0)).await
            {
                caps.dpi_values = list.into_iter().filter(|v| *v > 0).map(u32::from).collect();
                caps.dpi_writable = !caps.dpi_values.is_empty();
            }
            caps.dpi_values.sort_unstable();
            caps.dpi_values.dedup();
            if let Some(extended) = feature::<ExtendedReportRateFeature>(&mut device).await {
                if let Some(Ok(list)) =
                    within(REQUEST_TIMEOUT, extended.get_actual_report_rate_list()).await
                {
                    caps.report_rates = extended_list_hz(list);
                }
            } else if let Some(interval) = feature::<ReportRateFeature>(&mut device).await
                && let Some(Ok(list)) = within(REQUEST_TIMEOUT, interval.get_report_rate_list()).await
            {
                caps.report_rates = interval_list_hz(list);
            }
            caps.report_rate_writable = !caps.report_rates.is_empty();
            Ok(caps)
        }
    }
}

/// Whether a HID++ 1.0 battery register is present, for the status path to
/// tell "no battery" from "not answering".
#[allow(dead_code)]
pub(crate) async fn has_battery_register(chan: &HidppChannel, index: u8) -> bool {
    for register in [BatteryRegister::Charge, BatteryRegister::Status] {
        if let Some(Ok(true)) = within(REQUEST_TIMEOUT, register.is_implemented(chan, index)).await
        {
            return true;
        }
    }
    false
}
