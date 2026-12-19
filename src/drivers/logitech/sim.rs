//! A simulated Logitech HID++ bus for the native driver's tests: a receiver
//! with pairing registers and devices behind it, or one direct device. It
//! answers the HID++ 1.0 register reads and HID++ 2.0 feature calls the
//! driver makes, the way the protocol documents them, and records every
//! request that would change a device.
//!
//! No real hardware was available while this driver was written; these
//! simulations are its only test bench.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    error::Error,
    io,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use hidpp::{async_trait, channel::RawHidChannel};

const ERROR_V10: u8 = 0x8f;
const SET_SHORT: u8 = 0x80;
const GET_SHORT: u8 = 0x81;
const SET_LONG: u8 = 0x82;
const GET_LONG: u8 = 0x83;

/// HID++ 1.0 error codes.
pub(crate) const ERR_INVALID_SUB_ID: u8 = 0x01;
pub(crate) const ERR_INVALID_ADDRESS: u8 = 0x02;
pub(crate) const ERR_INVALID_VALUE: u8 = 0x03;
pub(crate) const ERR_UNKNOWN_DEVICE: u8 = 0x08;
pub(crate) const ERR_RESOURCE: u8 = 0x09;

/// HID++ 2.0 error codes.
const ERR20_INVALID_ARGUMENT: u8 = 0x02;
const ERR20_INVALID_FUNCTION: u8 = 0x07;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReceiverRegisters {
    Unifying,
    Bolt,
    /// No pairing registers (early Nano and 27 MHz receivers).
    None,
    /// The pairing register exists but every slot reads as empty ("invalid
    /// value"), whatever is paired: a Nano receiver that keeps no Unifying
    /// pairing records.
    AlwaysEmpty,
    /// Every pairing record reads back as zeros.
    Zeros,
}

#[derive(Clone, Debug)]
pub(crate) struct Pairing {
    pub wpid: u16,
    pub kind: u8,
    pub name: String,
    pub serial: [u8; 4],
}

#[derive(Clone, Debug)]
pub(crate) struct Receiver {
    pub registers: ReceiverRegisters,
    pub slots: BTreeMap<u8, Pairing>,
}

#[derive(Clone, Debug)]
pub(crate) enum Feature {
    /// 0x0003 DeviceInformation: transport product ids and extended model.
    DeviceInfo { model_ids: [u16; 3], extended: u8 },
    /// 0x0005 DeviceTypeAndName.
    NameType,
    /// 0x1004 UnifiedBattery.
    Unified {
        percent: u8,
        level: u8,
        status: u8,
        reports_percent: bool,
    },
    /// 0x1000 BatteryStatus.
    BatteryStatus { level: u8, next: u8, status: u8 },
    /// 0x1001 BatteryVoltage.
    Voltage { millivolts: u16, flags: u8 },
    /// 0x2201 AdjustableDpi.
    AdjustableDpi { dpi: u16, list: Vec<u16> },
    /// 0x2202 ExtendedAdjustableDpi: one sensor, X only, a stepped range.
    ExtendedDpi {
        dpi: u16,
        from: u16,
        to: u16,
        step: u16,
    },
    /// 0x8060 ReportRate.
    ReportRate { ms: u8, list: u8 },
    /// 0x8061 ExtendedAdjustableReportRate.
    ExtendedReportRate { rate: u8, list: u8 },
}

impl Feature {
    fn id(&self) -> u16 {
        match self {
            Self::DeviceInfo { .. } => 0x0003,
            Self::NameType => 0x0005,
            Self::Unified { .. } => 0x1004,
            Self::BatteryStatus { .. } => 0x1000,
            Self::Voltage { .. } => 0x1001,
            Self::AdjustableDpi { .. } => 0x2201,
            Self::ExtendedDpi { .. } => 0x2202,
            Self::ReportRate { .. } => 0x8060,
            Self::ExtendedReportRate { .. } => 0x8061,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Device {
    /// A HID++ 1.0 device: short and long registers.
    V10 {
        registers: HashMap<u8, [u8; 3]>,
        long_registers: HashMap<u8, [u8; 16]>,
    },
    /// A HID++ 2.0 device: features at indices 1.. in this order.
    V20 {
        name: String,
        device_type: u8,
        features: Vec<Feature>,
    },
}

#[derive(Debug, Default)]
pub(crate) struct Bus {
    pub receiver: Option<Receiver>,
    /// Devices that answer, by device index. A paired slot missing here is
    /// asleep.
    pub devices: BTreeMap<u8, Device>,
    /// Every request that would change a device, as `(index, what)`.
    pub writes: Vec<(u8, String)>,
    /// Every report written to the bus.
    pub requests: usize,
}

/// The raw channel the driver talks to in tests.
pub(crate) struct SimChannel {
    pub bus: Arc<Mutex<Bus>>,
    product_id: u16,
    replies: Mutex<VecDeque<Vec<u8>>>,
}

impl SimChannel {
    pub(crate) fn new(product_id: u16, bus: Bus) -> (Self, Arc<Mutex<Bus>>) {
        let bus = Arc::new(Mutex::new(bus));
        (
            Self {
                bus: Arc::clone(&bus),
                product_id,
                replies: Mutex::new(VecDeque::new()),
            },
            bus,
        )
    }
}

fn short(index: u8, sub: u8, rest: [u8; 4]) -> Vec<u8> {
    vec![0x10, index, sub, rest[0], rest[1], rest[2], rest[3]]
}

fn long(index: u8, sub: u8, address: u8, data: &[u8]) -> Vec<u8> {
    let mut report = vec![0x11, index, sub, address];
    let mut body = [0u8; 16];
    body[..data.len().min(16)].copy_from_slice(&data[..data.len().min(16)]);
    report.extend_from_slice(&body);
    report
}

fn error10(index: u8, sub: u8, address: u8, code: u8) -> Vec<u8> {
    short(index, ERROR_V10, [sub, address, code, 0])
}

fn error20(index: u8, feature_index: u8, function: u8, code: u8) -> Vec<u8> {
    long(index, 0xff, feature_index, &[function, code])
}

impl Bus {
    fn handle(&mut self, report: &[u8]) -> Option<Vec<u8>> {
        if report.len() < 7 || !matches!(report[0], 0x10 | 0x11) {
            return None;
        }
        self.requests += 1;
        let index = report[1];
        let sub = report[2];
        if (SET_SHORT..=GET_LONG).contains(&sub) {
            return self.register(index, sub, report[3], &report[4..]);
        }
        self.feature(index, report)
    }

    fn register(&mut self, index: u8, sub: u8, address: u8, params: &[u8]) -> Option<Vec<u8>> {
        if index == 0xff
            && let Some(receiver) = &self.receiver
        {
            if sub == SET_SHORT || sub == SET_LONG {
                self.writes
                    .push((index, format!("receiver register {address:#04x}")));
            }
            return Some(receiver_register(receiver, sub, address, params));
        }
        match self.devices.get_mut(&index) {
            Some(Device::V10 {
                registers,
                long_registers,
            }) => Some(match sub {
                GET_SHORT => match registers.get(&address) {
                    Some(value) => short(index, sub, [address, value[0], value[1], value[2]]),
                    None => error10(index, sub, address, ERR_INVALID_ADDRESS),
                },
                SET_SHORT => {
                    if let Some(value) = registers.get_mut(&address) {
                        value.copy_from_slice(&params[..3]);
                        self.writes.push((index, format!("register {address:#04x}")));
                        short(index, sub, [address, 0, 0, 0])
                    } else {
                        error10(index, sub, address, ERR_INVALID_ADDRESS)
                    }
                }
                GET_LONG => match long_registers.get(&address) {
                    Some(value) => long(index, sub, address, value),
                    None => error10(index, sub, address, ERR_INVALID_ADDRESS),
                },
                _ => {
                    if let Some(value) = long_registers.get_mut(&address) {
                        value.copy_from_slice(&params[..16]);
                        self.writes
                            .push((index, format!("long register {address:#04x}")));
                        short(index, sub, [address, 0, 0, 0])
                    } else {
                        error10(index, sub, address, ERR_INVALID_ADDRESS)
                    }
                }
            }),
            Some(Device::V20 { .. }) => Some(error10(index, sub, address, ERR_INVALID_SUB_ID)),
            None => self.absent(index, sub, address),
        }
    }

    /// What answers for a device index nothing answers on.
    fn absent(&self, index: u8, sub: u8, address: u8) -> Option<Vec<u8>> {
        let receiver = self.receiver.as_ref()?;
        let code = if receiver.slots.contains_key(&index) {
            ERR_RESOURCE
        } else {
            ERR_UNKNOWN_DEVICE
        };
        Some(error10(index, sub, address, code))
    }

    fn feature(&mut self, index: u8, report: &[u8]) -> Option<Vec<u8>> {
        let feature_index = report[2];
        let function_sw = report[3];
        let function = function_sw >> 4;
        let params: Vec<u8> = report[4..].to_vec();
        let Some(device) = self.devices.get_mut(&index) else {
            return self.absent(index, feature_index, function_sw);
        };
        let Device::V20 {
            name,
            device_type,
            features,
        } = device
        else {
            return Some(error10(index, feature_index, function_sw, ERR_INVALID_SUB_ID));
        };
        let reply = |data: &[u8]| long(index, feature_index, function_sw, data);
        if feature_index == 0 {
            return Some(match function {
                0 => {
                    let id = u16::from_be_bytes([params[0], params[1]]);
                    let found = if id == 0 {
                        Some(0)
                    } else {
                        features
                            .iter()
                            .position(|feature| feature.id() == id)
                            .map(|position| position + 1)
                    };
                    match found {
                        Some(position) => reply(&[u8::try_from(position).unwrap(), 0, 0]),
                        None => reply(&[0, 0, 0]),
                    }
                }
                1 => reply(&[4, 5, params[2]]),
                _ => error20(index, feature_index, function_sw, ERR20_INVALID_FUNCTION),
            });
        }
        let Some(feature) = features.get_mut(usize::from(feature_index) - 1) else {
            return Some(error20(index, feature_index, function_sw, 0x06));
        };
        let mut write: Option<String> = None;
        let response = match (feature, function) {
            (
                Feature::DeviceInfo {
                    model_ids,
                    extended,
                },
                0,
            ) => {
                let mut data = [0u8; 16];
                data[0] = 1;
                data[6] = 0x07;
                for (slot, id) in model_ids.iter().enumerate() {
                    data[7 + slot * 2..9 + slot * 2].copy_from_slice(&id.to_be_bytes());
                }
                data[13] = *extended;
                reply(&data)
            }
            (Feature::NameType, 0) => reply(&[u8::try_from(name.len()).unwrap()]),
            (Feature::NameType, 1) => {
                let start = usize::from(params[0]).min(name.len());
                reply(&name.as_bytes()[start..])
            }
            (Feature::NameType, 2) => reply(&[*device_type]),
            (
                Feature::Unified {
                    reports_percent, ..
                },
                0,
            ) => reply(&[0x0f, if *reports_percent { 0x03 } else { 0x01 }]),
            (
                Feature::Unified {
                    percent,
                    level,
                    status,
                    ..
                },
                1,
            ) => reply(&[*percent, *level, *status, 0, 0, 0]),
            (Feature::BatteryStatus { level, next, status }, 0) => reply(&[*level, *next, *status]),
            (Feature::BatteryStatus { .. }, 1) => reply(&[4, 0x04]),
            (Feature::Voltage { millivolts, flags }, 0) => {
                let [hi, lo] = millivolts.to_be_bytes();
                reply(&[hi, lo, *flags])
            }
            (Feature::AdjustableDpi { .. }, 0) => reply(&[1]),
            (Feature::AdjustableDpi { list, .. }, 1) => {
                let mut data = vec![params[0]];
                for value in list.iter() {
                    data.extend_from_slice(&value.to_be_bytes());
                }
                reply(&data)
            }
            (Feature::AdjustableDpi { dpi, .. }, 2) => {
                let [hi, lo] = dpi.to_be_bytes();
                reply(&[params[0], hi, lo, hi, lo])
            }
            (Feature::AdjustableDpi { dpi, list }, 3) => {
                let wanted = u16::from_be_bytes([params[1], params[2]]);
                write = Some(format!("0x2201 dpi {wanted}"));
                if list.contains(&wanted) {
                    *dpi = wanted;
                    reply(&params[..3])
                } else {
                    error20(index, feature_index, function_sw, ERR20_INVALID_ARGUMENT)
                }
            }
            (Feature::ExtendedDpi { .. }, 0) => reply(&[1]),
            (Feature::ExtendedDpi { .. }, 1) => reply(&[params[0], 5, 0x00]),
            (Feature::ExtendedDpi { from, to, step, .. }, 2) => {
                let mut data = vec![params[0], params[1], params[2]];
                data.extend_from_slice(&from.to_be_bytes());
                data.extend_from_slice(&(0xe000 | *step).to_be_bytes());
                data.extend_from_slice(&to.to_be_bytes());
                data.extend_from_slice(&[0, 0]);
                reply(&data)
            }
            (Feature::ExtendedDpi { dpi, .. }, 5) => {
                let [hi, lo] = dpi.to_be_bytes();
                reply(&[params[0], hi, lo, 0x03, 0x20, 0, 0, 0, 0, 0])
            }
            (Feature::ExtendedDpi { dpi, from, to, .. }, 6) => {
                let wanted = u16::from_be_bytes([params[1], params[2]]);
                write = Some(format!("0x2202 dpi {wanted}"));
                if (*from..=*to).contains(&wanted) {
                    *dpi = wanted;
                    reply(&params[..6])
                } else {
                    error20(index, feature_index, function_sw, ERR20_INVALID_ARGUMENT)
                }
            }
            (Feature::ReportRate { list, .. }, 0) => reply(&[*list]),
            (Feature::ReportRate { ms, .. }, 1) => reply(&[*ms]),
            (Feature::ReportRate { ms, list }, 2) => {
                write = Some(format!("0x8060 interval {}", params[0]));
                let flag = 1u8.checked_shl(u32::from(params[0].saturating_sub(1))).unwrap_or(0);
                if params[0] > 0 && *list & flag != 0 {
                    *ms = params[0];
                    reply(&[])
                } else {
                    error20(index, feature_index, function_sw, ERR20_INVALID_ARGUMENT)
                }
            }
            (Feature::ExtendedReportRate { list, .. }, 0 | 1) => reply(&[0, *list]),
            (Feature::ExtendedReportRate { rate, .. }, 2) => reply(&[*rate]),
            (Feature::ExtendedReportRate { rate, list }, 3) => {
                write = Some(format!("0x8061 rate {}", params[0]));
                if *list & (1 << params[0]) != 0 {
                    *rate = params[0];
                    reply(&[])
                } else {
                    error20(index, feature_index, function_sw, ERR20_INVALID_ARGUMENT)
                }
            }
            _ => error20(index, feature_index, function_sw, ERR20_INVALID_FUNCTION),
        };
        if let Some(write) = write {
            self.writes.push((index, write));
        }
        Some(response)
    }
}

fn receiver_register(receiver: &Receiver, sub: u8, address: u8, params: &[u8]) -> Vec<u8> {
    const INDEX: u8 = 0xff;
    if sub == SET_SHORT || sub == SET_LONG {
        // The driver must never write a receiver register.
        return error10(INDEX, sub, address, ERR_INVALID_ADDRESS);
    }
    match (sub, address) {
        (GET_SHORT, 0x02) => short(
            INDEX,
            sub,
            [
                address,
                0,
                u8::try_from(receiver.slots.len()).unwrap(),
                0,
            ],
        ),
        (GET_LONG, 0xb5) => {
            let register = params[0];
            let data = match receiver.registers {
                ReceiverRegisters::None | ReceiverRegisters::AlwaysEmpty => None,
                ReceiverRegisters::Zeros => Some(vec![register]),
                ReceiverRegisters::Unifying => unifying_record(receiver, register),
                ReceiverRegisters::Bolt => bolt_record(receiver, register, params[1]),
            };
            match (data, receiver.registers) {
                (Some(data), _) => long(INDEX, sub, address, &data),
                (None, ReceiverRegisters::None) => {
                    error10(INDEX, sub, address, ERR_INVALID_ADDRESS)
                }
                (None, _) => error10(INDEX, sub, address, ERR_INVALID_VALUE),
            }
        }
        _ => error10(INDEX, sub, address, ERR_INVALID_ADDRESS),
    }
}

fn unifying_record(receiver: &Receiver, register: u8) -> Option<Vec<u8>> {
    let base = register & 0xf0;
    let slot = (register & 0x0f) + 1;
    let pairing = receiver.slots.get(&slot)?;
    let [wpid_hi, wpid_lo] = pairing.wpid.to_be_bytes();
    Some(match base {
        0x20 => vec![register, 0x50 + slot, 8, wpid_hi, wpid_lo, 0, 0, pairing.kind],
        0x30 => {
            let mut data = vec![register];
            data.extend_from_slice(&pairing.serial);
            data
        }
        0x40 => {
            let mut data = vec![register, u8::try_from(pairing.name.len()).unwrap()];
            data.extend_from_slice(pairing.name.as_bytes());
            data
        }
        _ => return None,
    })
}

fn bolt_record(receiver: &Receiver, register: u8, chunk: u8) -> Option<Vec<u8>> {
    let base = register & 0xf0;
    let slot = register & 0x0f;
    let pairing = receiver.slots.get(&slot)?;
    let [wpid_lo, wpid_hi] = pairing.wpid.to_le_bytes();
    Some(match base {
        0x50 => {
            let mut data = vec![register, pairing.kind, wpid_lo, wpid_hi];
            data.extend_from_slice(&pairing.serial);
            data
        }
        // The codename in chunks: 13 bytes after the length, then 14 more.
        0x60 if chunk == 2 => {
            let mut data = vec![register, 0x02];
            data.extend(pairing.name.as_bytes().iter().skip(13).take(14));
            data
        }
        0x60 => {
            let mut data = vec![register, 0x01, u8::try_from(pairing.name.len()).unwrap()];
            data.extend(pairing.name.as_bytes().iter().take(13));
            data
        }
        _ => return None,
    })
}

fn boxed(error: io::Error) -> Box<dyn Error + Send + Sync> {
    Box::new(error)
}

#[async_trait]
impl RawHidChannel for SimChannel {
    fn vendor_id(&self) -> u16 {
        0x046d
    }

    fn product_id(&self) -> u16 {
        self.product_id
    }

    async fn write_report(&self, src: &[u8]) -> Result<usize, Box<dyn Error + Sync + Send>> {
        let reply = self.bus.lock().unwrap().handle(src);
        if let Some(reply) = reply {
            self.replies.lock().unwrap().push_back(reply);
        }
        Ok(src.len())
    }

    async fn read_report(&self, buf: &mut [u8]) -> Result<usize, Box<dyn Error + Sync + Send>> {
        let deadline = Instant::now() + Duration::from_millis(20);
        loop {
            if let Some(reply) = self.replies.lock().unwrap().pop_front() {
                let length = reply.len().min(buf.len());
                buf[..length].copy_from_slice(&reply[..length]);
                return Ok(length);
            }
            if Instant::now() >= deadline {
                return Err(boxed(io::Error::new(io::ErrorKind::TimedOut, "idle")));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn supports_short_long_hidpp(&self) -> Option<(bool, bool)> {
        Some((true, true))
    }

    async fn get_report_descriptor(
        &self,
        _buf: &mut [u8],
    ) -> Result<usize, Box<dyn Error + Sync + Send>> {
        Err(boxed(io::Error::new(io::ErrorKind::Unsupported, "sim")))
    }
}
