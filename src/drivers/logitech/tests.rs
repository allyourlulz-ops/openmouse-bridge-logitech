//! The native Logitech driver against simulated HID++ buses (see `sim`).
//! No real hardware was available: these are the driver's only bench.

use std::{
    collections::{BTreeMap, HashMap},
    ffi::CString,
    sync::{Arc, Mutex},
};

use hidpp::{
    channel::{HidppChannel, RequestSwId, SwIdPolicy},
    nibble::U4,
};

use super::{
    BRIDGE_SW_ID, devices_of, probe,
    probe::{Battery, Generation, Kind, Link, ProbeError},
    probe_channel, receivers,
    sim::{Bus, Device, Feature, Pairing, Receiver, ReceiverRegisters, SimChannel},
    transport::HidppNode,
};

fn channel(product_id: u16, bus: Bus) -> (Arc<HidppChannel>, Arc<Mutex<Bus>>) {
    let (raw, bus) = SimChannel::new(product_id, bus);
    let mut chan = futures::executor::block_on(HidppChannel::from_raw_channel(raw)).unwrap();
    chan.set_sw_id_policy(SwIdPolicy::Fixed(
        RequestSwId::new(U4::from_lo(BRIDGE_SW_ID)).unwrap(),
    ));
    (Arc::new(chan), bus)
}

fn node(product_id: u16, serial: &str) -> HidppNode {
    HidppNode {
        key: format!("/dev/hidraw-{product_id:04x}"),
        path: CString::new(format!("/dev/hidraw-{product_id:04x}")).unwrap(),
        short_path: None,
        vendor_id: 0x046d,
        product_id,
        serial: serial.into(),
        product: "USB Receiver".into(),
        supports_short: true,
        supports_long: true,
    }
}

fn run<T>(future: impl std::future::Future<Output = T>) -> T {
    futures::executor::block_on(future)
}

/// An MX Master-style HID++ 2.0 mouse: unified battery, extended DPI and
/// extended report rate.
fn modern_mouse() -> Device {
    Device::V20 {
        name: "MX Master 3S".into(),
        device_type: 3,
        features: vec![
            Feature::NameType,
            Feature::Unified {
                percent: 85,
                level: 4,
                status: 0,
                reports_percent: true,
            },
            Feature::ExtendedDpi {
                dpi: 1000,
                from: 200,
                to: 8000,
                step: 50,
            },
            Feature::ExtendedReportRate {
                rate: 3,
                list: 0b0000_1111,
            },
        ],
    }
}

/// A SetPoint-era HID++ 1.0 mouse (an MX Revolution or M705 type): battery
/// in register 0x0D, and a legacy sensor-resolution register.
fn legacy_mouse() -> Device {
    let mut long_registers = HashMap::new();
    let mut resolution = [0u8; 16];
    resolution[0..2].copy_from_slice(&800u16.to_le_bytes());
    resolution[2..4].copy_from_slice(&800u16.to_le_bytes());
    long_registers.insert(probe::LEGACY_DPI_REGISTER, resolution);
    Device::V10 {
        registers: HashMap::from([(0x0d, [60, 0, 0x30])]),
        long_registers,
    }
}

fn unifying_bus() -> Bus {
    Bus {
        receiver: Some(Receiver {
            registers: ReceiverRegisters::Unifying,
            slots: BTreeMap::from([
                (
                    1,
                    Pairing {
                        wpid: 0x4082,
                        kind: 0x02,
                        name: "MX Master 3".into(),
                        serial: [0x12, 0x34, 0x56, 0x78],
                    },
                ),
                (
                    2,
                    Pairing {
                        wpid: 0x101a,
                        kind: 0x02,
                        name: "M705".into(),
                        serial: [0xab, 0xcd, 0xef, 0x01],
                    },
                ),
                (
                    3,
                    Pairing {
                        wpid: 0x2011,
                        kind: 0x01,
                        name: "K520".into(),
                        serial: [0, 0, 0, 0],
                    },
                ),
            ]),
        }),
        // Slot 3's keyboard is asleep.
        devices: BTreeMap::from([(1, modern_mouse()), (2, legacy_mouse())]),
        ..Bus::default()
    }
}

#[test]
fn unifying_receiver_lists_every_paired_device_with_names_read_only() {
    let (chan, bus) = channel(0xc52b, unifying_bus());
    let kind = receivers::receiver_kind(0x046d, 0xc52b).unwrap();
    let found = run(probe::list_receiver(&chan, kind));
    assert_eq!(found.len(), 3, "{found:#?}");

    assert_eq!(found[0].index, 1);
    assert_eq!(found[0].generation, Some(Generation::V20));
    assert_eq!(found[0].name.as_deref(), Some("MX Master 3S"));
    assert_eq!(found[0].kind, Kind::Mouse);
    assert_eq!(found[0].wpid, Some(0x4082));
    assert_eq!(found[0].serial.as_deref(), Some("12345678"));

    assert_eq!(found[1].generation, Some(Generation::V10));
    assert_eq!(found[1].name.as_deref(), Some("M705"));
    assert_eq!(found[1].display_name(), "Logitech M705");

    // Asleep: listed from the receiver's records, not answering.
    assert_eq!(found[2].generation, None);
    assert_eq!(found[2].kind, Kind::Keyboard);
    assert_eq!(found[2].name.as_deref(), Some("K520"));
    assert_eq!(found[2].serial, None);

    assert!(bus.lock().unwrap().writes.is_empty(), "listing wrote");

    let devices = devices_of(&node(0xc52b, "ABCD0001"), Some(kind), found);
    let ids: Vec<&str> = devices.iter().map(|d| d.device_id.as_str()).collect();
    assert_eq!(
        ids,
        ["Logitech:12345678", "Logitech:ABCDEF01", "Logitech:ABCD0001.3"]
    );
    assert_eq!(devices[0].name, "Logitech MX Master 3S");
    assert!(devices.iter().all(|d| d.link() == Link::Wireless));
}

#[test]
fn hidpp20_unified_battery_dpi_and_report_rate_are_read() {
    let (chan, _) = channel(0xc52b, unifying_bus());
    let status = run(probe::read_status(&chan, 1, Link::Wireless)).unwrap();
    assert_eq!(
        status.battery,
        Some(Battery {
            percent: 85,
            charging: false
        })
    );
    assert_eq!(status.dpi, Some(1000));
    assert_eq!(status.polling_rate_hz, Some(1000));
    assert_eq!(status.name.as_deref(), Some("MX Master 3S"));
}

#[test]
fn hidpp10_battery_and_legacy_dpi_register_are_read() {
    let (chan, bus) = channel(0xc52b, unifying_bus());
    let status = run(probe::read_status(&chan, 2, Link::Wireless)).unwrap();
    assert_eq!(
        status.battery,
        Some(Battery {
            percent: 60,
            charging: false
        })
    );
    assert_eq!(status.dpi, Some(800));
    assert_eq!(status.polling_rate_hz, None);
    assert!(bus.lock().unwrap().writes.is_empty());
}

#[test]
fn hidpp10_status_register_maps_levels_and_charging() {
    let mut bus = Bus {
        receiver: Some(Receiver {
            registers: ReceiverRegisters::None,
            slots: BTreeMap::new(),
        }),
        ..Bus::default()
    };
    bus.devices.insert(
        1,
        Device::V10 {
            // Register 0x07: level Good (5), recharging (0x21 mask).
            registers: HashMap::from([(0x07, [5, 0x21, 0])]),
            long_registers: HashMap::new(),
        },
    );
    let (chan, _) = channel(0xc50e, bus);
    let status = run(probe::read_status(&chan, 1, Link::Wireless)).unwrap();
    assert_eq!(
        status.battery,
        Some(Battery {
            percent: 60,
            charging: true
        })
    );
    assert_eq!(status.dpi, None);
}

#[test]
fn asleep_devices_read_as_unanswered() {
    let (chan, _) = channel(0xc52b, unifying_bus());
    assert!(matches!(
        run(probe::read_status(&chan, 3, Link::Wireless)),
        Err(ProbeError::Unanswered)
    ));
}

#[test]
fn legacy_receiver_without_pairing_registers_is_listed_by_ping() {
    // A 27 MHz receiver (MX1000 era): no 0xB5 register, one HID++ 1.0 mouse.
    let bus = Bus {
        receiver: Some(Receiver {
            registers: ReceiverRegisters::None,
            slots: BTreeMap::new(),
        }),
        devices: BTreeMap::from([(1, legacy_mouse())]),
        ..Bus::default()
    };
    let (chan, bus) = channel(0xc50e, bus);
    let kind = receivers::receiver_kind(0x046d, 0xc50e).unwrap();
    let found = run(probe::list_receiver(&chan, kind));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].index, 1);
    assert_eq!(found[0].generation, Some(Generation::V10));
    let devices = devices_of(&node(0xc50e, ""), Some(kind), found);
    assert_eq!(devices[0].device_id, "Logitech:046d:c50e.1");
    assert_eq!(devices[0].name, "Logitech Device");
    assert!(bus.lock().unwrap().writes.is_empty());
}

#[test]
fn nano_receiver_falls_back_to_ping_when_registers_are_missing() {
    let bus = Bus {
        receiver: Some(Receiver {
            registers: ReceiverRegisters::None,
            slots: BTreeMap::new(),
        }),
        devices: BTreeMap::from([(2, modern_mouse())]),
        ..Bus::default()
    };
    let (chan, _) = channel(0xc52f, bus);
    let kind = receivers::receiver_kind(0x046d, 0xc52f).unwrap();
    assert_eq!(kind.listing, receivers::Listing::UnifyingRegisters);
    let found = run(probe::list_receiver(&chan, kind));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].index, 2);
    assert_eq!(found[0].name.as_deref(), Some("MX Master 3S"));
}

/// An M220 Silent-style HID++ 2.0 mouse with no adjustable DPI.
fn m220() -> Device {
    Device::V20 {
        name: "M220 Silent".into(),
        device_type: 3,
        features: vec![
            Feature::NameType,
            Feature::BatteryStatus {
                level: 50,
                next: 20,
                status: 0,
            },
        ],
    }
}

fn nano_bus(registers: ReceiverRegisters, slot: u8) -> Bus {
    Bus {
        receiver: Some(Receiver {
            registers,
            slots: BTreeMap::from([(
                slot,
                Pairing {
                    wpid: 0x4089,
                    kind: 0x02,
                    name: "M220".into(),
                    serial: [0x11, 0x22, 0x33, 0x44],
                },
            )]),
        }),
        devices: BTreeMap::from([(slot, m220())]),
        ..Bus::default()
    }
}

#[test]
fn nano_c534_lists_its_mouse_when_pairing_reads_come_back_empty() {
    // c534 is in OpenLogi's registry as Unifying protocol with no slot
    // count; it answers the pairing register, but as if every slot were
    // empty. Before 1.0.5-logi.6 that listed nothing at all.
    for registers in [ReceiverRegisters::AlwaysEmpty, ReceiverRegisters::Zeros] {
        for slot in [1, 2] {
            let (chan, bus) = channel(0xc534, nano_bus(registers, slot));
            let kind = receivers::receiver_kind(0x046d, 0xc534).unwrap();
            assert_eq!(kind.slots, 6);
            let found = run(probe::list_receiver(&chan, kind));
            assert_eq!(found.len(), 1, "{registers:?} slot {slot}: {found:#?}");
            assert_eq!(found[0].index, slot);
            assert_eq!(found[0].generation, Some(Generation::V20));
            assert_eq!(found[0].name.as_deref(), Some("M220 Silent"));
            assert_eq!(found[0].kind, Kind::Mouse);
            assert!(bus.lock().unwrap().writes.is_empty(), "listing wrote");
            let devices = devices_of(&node(0xc534, ""), Some(kind), found);
            assert_eq!(devices[0].device_id, format!("Logitech:046d:c534.{slot}"));
        }
    }
}

#[test]
fn unifying_receiver_with_two_pairings_lists_both() {
    let mut bus = unifying_bus();
    if let Some(receiver) = bus.receiver.as_mut() {
        receiver.slots.remove(&3);
    }
    let (chan, _) = channel(0xc52b, bus);
    let kind = receivers::receiver_kind(0x046d, 0xc52b).unwrap();
    let found = run(probe::list_receiver(&chan, kind));
    assert_eq!(found.iter().map(|f| f.index).collect::<Vec<_>>(), [1, 2]);
}

#[test]
fn bolt_receiver_lists_pairings_and_codenames() {
    let bus = Bus {
        receiver: Some(Receiver {
            registers: ReceiverRegisters::Bolt,
            slots: BTreeMap::from([(
                1,
                Pairing {
                    wpid: 0xb034,
                    kind: 0x02,
                    name: "MX Anywhere 3S".into(),
                    serial: [0x0a, 0x0b, 0x0c, 0x0d],
                },
            )]),
        }),
        devices: BTreeMap::new(),
        ..Bus::default()
    };
    let (chan, bus) = channel(0xc548, bus);
    let kind = receivers::receiver_kind(0x046d, 0xc548).unwrap();
    let found = run(probe::list_receiver(&chan, kind));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].wpid, Some(0xb034));
    assert_eq!(found[0].name.as_deref(), Some("MX Anywhere 3S"));
    assert_eq!(found[0].serial.as_deref(), Some("0A0B0C0D"));
    assert_eq!(found[0].generation, None, "asleep");
    assert!(bus.lock().unwrap().writes.is_empty());
}

/// A wired HID++ 2.0 gaming mouse with the older battery, DPI and
/// report-rate features (0x1000, 0x2201, 0x8060).
fn wired_mouse(features: Vec<Feature>) -> Bus {
    Bus {
        receiver: None,
        devices: BTreeMap::from([(
            0xff,
            Device::V20 {
                name: "G703".into(),
                device_type: 3,
                features,
            },
        )]),
        ..Bus::default()
    }
}

fn older_features() -> Vec<Feature> {
    vec![
        Feature::NameType,
        Feature::BatteryStatus {
            level: 50,
            next: 30,
            status: 1,
        },
        Feature::AdjustableDpi {
            dpi: 800,
            list: vec![400, 800, 1600, 3200],
        },
        Feature::ReportRate {
            ms: 2,
            list: 0b1000_0011,
        },
    ]
}

#[test]
fn direct_device_is_found_and_reads_legacy_battery_feature() {
    let (chan, _) = channel(0xc08b, wired_mouse(older_features()));
    let (receiver, found) = run(probe_channel(&chan, &node(0xc08b, "")));
    assert!(receiver.is_none());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].index, 0xff);
    let status = run(probe::read_status(&chan, 0xff, Link::Wired)).unwrap();
    assert_eq!(
        status.battery,
        Some(Battery {
            percent: 50,
            charging: true
        })
    );
    assert_eq!(status.dpi, Some(800));
    assert_eq!(status.polling_rate_hz, Some(500));
}

#[test]
fn dpi_and_rate_writes_are_confirmed_and_read_back() {
    let (chan, bus) = channel(0xc08b, wired_mouse(older_features()));
    let applied = run(probe::write_settings(
        &chan,
        0xff,
        Link::Wired,
        Some(1600),
        Some(1000),
        false,
    ))
    .unwrap();
    assert_eq!(applied.dpi, Some(1600));
    assert_eq!(applied.polling_rate_hz, Some(1000));
    let writes = bus.lock().unwrap().writes.clone();
    assert_eq!(
        writes,
        [
            (0xff, "0x2201 dpi 1600".to_owned()),
            (0xff, "0x8060 interval 1".to_owned())
        ]
    );
}

#[test]
fn unsupported_values_are_refused_before_anything_is_written() {
    let (chan, bus) = channel(0xc08b, wired_mouse(older_features()));
    // 1234 DPI is not in the sensor's list; 300 Hz is no whole interval.
    assert!(matches!(
        run(probe::write_settings(&chan, 0xff, Link::Wired, Some(1234), None, false)),
        Err(ProbeError::Rejected(_))
    ));
    assert!(matches!(
        run(probe::write_settings(&chan, 0xff, Link::Wired, None, Some(300), false)),
        Err(ProbeError::Rejected(_))
    ));
    // 250 Hz (4 ms) is a whole interval the device did not list.
    assert!(matches!(
        run(probe::write_settings(&chan, 0xff, Link::Wired, None, Some(250), false)),
        Err(ProbeError::Rejected(_))
    ));
    // A DPI that is fine paired with a rate that is not: nothing goes out.
    assert!(matches!(
        run(probe::write_settings(&chan, 0xff, Link::Wired, Some(1600), Some(300), false)),
        Err(ProbeError::Rejected(_))
    ));
    assert!(bus.lock().unwrap().writes.is_empty());
}

#[test]
fn extended_features_write_through_0x2202_and_0x8061() {
    let (chan, bus) = channel(0xc52b, unifying_bus());
    let applied = run(probe::write_settings(
        &chan,
        1,
        Link::Wireless,
        Some(1650),
        Some(500),
        false,
    ))
    .unwrap();
    assert_eq!(applied.dpi, Some(1650));
    assert_eq!(applied.polling_rate_hz, Some(500));
    // 1675 is inside the range but off its 50-DPI step; 2000 Hz is not listed.
    assert!(run(probe::write_settings(&chan, 1, Link::Wireless, Some(1675), None, false)).is_err());
    assert!(run(probe::write_settings(&chan, 1, Link::Wireless, None, Some(2000), false)).is_err());
    let writes = bus.lock().unwrap().writes.clone();
    assert_eq!(
        writes,
        [
            (1, "0x2202 dpi 1650".to_owned()),
            (1, "0x8061 rate 2".to_owned())
        ]
    );
}

#[test]
fn unknown_devices_stay_read_only() {
    // A HID++ 2.0 device with none of the setting features (a keyboard).
    let (chan, bus) = channel(
        0xc33f,
        wired_mouse(vec![Feature::NameType, Feature::Voltage {
            millivolts: 3900,
            flags: 0,
        }]),
    );
    let status = run(probe::read_status(&chan, 0xff, Link::Wired)).unwrap();
    assert_eq!(
        status.battery,
        Some(Battery {
            percent: 65,
            charging: false
        })
    );
    assert!(matches!(
        run(probe::write_settings(&chan, 0xff, Link::Wired, Some(800), Some(1000), false)),
        Err(ProbeError::Unsupported(_))
    ));
    assert!(bus.lock().unwrap().writes.is_empty());
}

#[test]
fn legacy_dpi_register_is_written_only_when_opted_in() {
    let (chan, bus) = channel(0xc52b, unifying_bus());
    assert!(matches!(
        run(probe::write_settings(&chan, 2, Link::Wireless, Some(1200), None, false)),
        Err(ProbeError::Unsupported(_))
    ));
    assert!(matches!(
        run(probe::write_settings(&chan, 2, Link::Wireless, None, Some(500), true)),
        Err(ProbeError::Unsupported(_))
    ));
    assert!(bus.lock().unwrap().writes.is_empty());
    let applied = run(probe::write_settings(
        &chan,
        2,
        Link::Wireless,
        Some(1200),
        None,
        true,
    ))
    .unwrap();
    assert_eq!(applied.dpi, Some(1200));
    assert_eq!(
        bus.lock().unwrap().writes,
        [(2, format!("long register {:#04x}", probe::LEGACY_DPI_REGISTER))]
    );
}

#[test]
fn voltage_maps_to_a_monotonic_percentage() {
    assert_eq!(probe::voltage_percent(3400), 0);
    assert_eq!(probe::voltage_percent(3500), 0);
    assert_eq!(probe::voltage_percent(3900), 65);
    assert_eq!(probe::voltage_percent(4200), 100);
    let mut last = 0;
    for mv in (3400..4300).step_by(10) {
        let percent = probe::voltage_percent(mv);
        assert!(percent >= last, "{mv} mV");
        last = percent;
    }
}

#[test]
fn report_rate_and_register_decoders() {
    assert_eq!(probe::interval_hz(1), Some(1000));
    assert_eq!(probe::interval_hz(8), Some(125));
    assert_eq!(probe::interval_hz(0), None);
    let mut data = [0u8; 16];
    data[0..2].copy_from_slice(&1600u16.to_le_bytes());
    assert_eq!(probe::decode_legacy_dpi(&data), Some(1600));
    data[2..4].copy_from_slice(&800u16.to_le_bytes());
    assert_eq!(probe::decode_legacy_dpi(&data), None, "unequal axes");
    assert_eq!(probe::decode_legacy_dpi(&[0x80; 16]), None);

    let mut record = [0u8; 16];
    record[..8].copy_from_slice(&[0x20, 0x51, 8, 0x40, 0x82, 0, 0, 0x02]);
    let pairing = probe::decode_unifying_pairing(1, &record).unwrap();
    assert_eq!(pairing.wpid, Some(0x4082));
    assert_eq!(pairing.kind, Some(Kind::Mouse));
    assert_eq!(probe::decode_unifying_pairing(1, &[0x20; 16]).map(|p| p.wpid), Some(Some(0x2020)));
    assert_eq!(probe::decode_unifying_pairing(1, &[0; 16]), None);

    let mut name = [0u8; 16];
    name[..6].copy_from_slice(&[0x40, 4, b'M', b'7', b'0', b'5']);
    assert_eq!(probe::decode_unifying_name(&name).as_deref(), Some("M705"));
    assert_eq!(probe::serial_text(&[0, 0, 0, 0]), None);
    assert_eq!(probe::serial_text(&[0xde, 0xad, 0xbe, 0xef]).as_deref(), Some("DEADBEEF"));
}

#[test]
fn targets_resolve_by_id_name_or_the_only_pointing_device() {
    let _serial = crate::drivers::TEST_NATIVE
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let (chan, _) = channel(0xc52b, unifying_bus());
    let kind = receivers::receiver_kind(0x046d, 0xc52b).unwrap();
    let found = run(probe::list_receiver(&chan, kind));
    super::set_inventory_for_test(devices_of(&node(0xc52b, "R1"), Some(kind), found));
    assert_eq!(
        super::target("Logitech:ABCDEF01", None).map(|d| d.index),
        Some(2)
    );
    // Two mice: a profile id the driver does not know needs a name.
    assert_eq!(super::target("Logitech:G Pro", None), None);
    assert_eq!(
        super::target("Logitech:whatever", Some("Logitech M705")).map(|d| d.index),
        Some(2)
    );
    assert!(super::is_native_id("Logitech:12345678"));
    assert!(!super::is_native_id("Logitech:nope"));
    super::set_inventory_for_test(Vec::new());
}

// --- product-picture model ids ----------------------------------------------

#[test]
fn device_information_gives_the_picture_key_of_a_direct_device() {
    let mut features = older_features();
    features.insert(
        0,
        Feature::DeviceInfo {
            model_ids: [0xb034, 0xc547, 0],
            extended: 0x02,
        },
    );
    let (chan, _) = channel(0xb034, wired_mouse(features));
    let node = node(0xb034, "");
    let (receiver, found) = run(probe_channel(&chan, &node));
    assert_eq!(found[0].model_ids, [0xb034, 0xc547]);
    assert_eq!(found[0].extended_model_id, Some(0x02));
    let devices = devices_of(&node, receiver, found);
    let model = super::model_of(&devices[0]);
    assert!(model.logitech);
    assert_eq!(model.kind, crate::device_images::GenericKind::Mouse);
    assert_eq!(model.extended_model_id, Some(0x02));
    // Deduplicated: the node's own PID is already the first transport id.
    assert_eq!(model.product_ids, [0xb034, 0xc547]);
    assert_eq!(model.name.as_deref(), Some("G703"));
}

#[test]
fn a_device_without_device_information_is_keyed_by_its_pids() {
    let (chan, _) = channel(0xc08b, wired_mouse(older_features()));
    let node = node(0xc08b, "");
    let (receiver, found) = run(probe_channel(&chan, &node));
    assert!(found[0].model_ids.is_empty());
    assert_eq!(found[0].extended_model_id, None);
    let model = super::model_of(&devices_of(&node, receiver, found)[0]);
    assert_eq!(model.product_ids, [0xc08b]);
}

#[test]
fn a_paired_device_is_keyed_by_its_wireless_pid_not_the_receiver() {
    let (chan, _) = channel(0xc52b, unifying_bus());
    let node = node(0xc52b, "");
    let (receiver, found) = run(probe_channel(&chan, &node));
    let devices = devices_of(&node, receiver, found);
    let mx = devices
        .iter()
        .find(|device| device.found.wpid == Some(0x4082))
        .expect("MX Master 3");
    let model = super::model_of(mx);
    assert!(!model.product_ids.contains(&0xc52b), "{model:?}");
    assert!(model.product_ids.contains(&0x4082), "{model:?}");
    let keyboard = devices
        .iter()
        .find(|device| device.found.wpid == Some(0x2011))
        .expect("K520");
    assert_eq!(
        super::model_of(keyboard).kind,
        crate::device_images::GenericKind::Keyboard
    );
}

#[test]
fn a_vid_pid_device_id_names_a_device_pid_but_never_a_receiver() {
    assert_eq!(super::product_id_in("Logitech:046d:c08b"), Some(0xc08b));
    assert_eq!(super::product_id_in("Logitech:046d:c52b"), None);
    assert_eq!(super::product_id_in("Logitech:046d:c52b.1"), None);
    assert_eq!(super::product_id_in("Logitech:2B0C1A0D"), None);
    assert_eq!(super::product_id_in("Razer:1532:00b7"), None);
}

// --- capabilities and the panel's device list --------------------------------

#[test]
fn capabilities_of_a_hidpp20_mouse_come_from_its_features() {
    let (chan, bus) = channel(0xc52b, unifying_bus());
    let caps = run(probe::read_capabilities(&chan, 1, false)).unwrap();
    assert_eq!(
        caps.dpi_ranges,
        [probe::DpiSpan {
            min: 200,
            max: 8000,
            step: 50
        }]
    );
    assert!(caps.dpi_values.is_empty());
    assert!(caps.dpi_writable);
    assert_eq!(caps.report_rates, [125, 250, 500, 1000]);
    assert!(caps.report_rate_writable);
    assert!(bus.lock().unwrap().writes.is_empty(), "reading capabilities writes nothing");
}

#[test]
fn capabilities_of_an_older_hidpp20_mouse_list_its_values() {
    let (chan, bus) = channel(0xc08b, wired_mouse(older_features()));
    let caps = run(probe::read_capabilities(&chan, 0xff, false)).unwrap();
    assert!(caps.dpi_ranges.is_empty());
    assert_eq!(caps.dpi_values, [400, 800, 1600, 3200]);
    assert_eq!(caps.report_rates, [125, 500, 1000]);
    assert!(bus.lock().unwrap().writes.is_empty());
}

#[test]
fn a_hidpp10_mouse_offers_no_writes_unless_legacy_writes_are_on() {
    let (chan, _) = channel(0xc52b, unifying_bus());
    let caps = run(probe::read_capabilities(&chan, 2, false)).unwrap();
    assert!(!caps.dpi_writable && caps.dpi_ranges.is_empty());
    assert!(!caps.report_rate_writable && caps.report_rates.is_empty());
    let caps = run(probe::read_capabilities(&chan, 2, true)).unwrap();
    assert!(caps.dpi_writable);
    assert_eq!(caps.dpi_ranges[0].step, 25);
}

#[test]
fn an_asleep_device_has_no_capabilities() {
    let (chan, _) = channel(0xc52b, unifying_bus());
    assert!(matches!(
        run(probe::read_capabilities(&chan, 3, false)),
        Err(ProbeError::Unanswered)
    ));
}

#[test]
fn report_rate_lists_decode_to_hz() {
    use hidpp::feature::{
        extended_report_rate::ExtendedReportRateList, report_rate::ReportRateList,
    };
    assert_eq!(
        probe::extended_list_hz(ExtendedReportRateList::HZ_1000 | ExtendedReportRateList::HZ_8000),
        [1000, 8000]
    );
    // 3 ms and 6 ms are not whole rates and are left out.
    assert_eq!(
        probe::interval_list_hz(ReportRateList::from_bits_retain(0b1010_0111)),
        [125, 500, 1000]
    );
}

#[test]
fn the_panel_list_carries_receiver_model_and_live_settings() {
    let _serial = crate::drivers::TEST_NATIVE
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let (mx, g502) = super::test_device();
    super::set_live_for_test(
        &mx,
        probe::Status {
            battery: Some(Battery {
                percent: 85,
                charging: true,
            }),
            dpi: Some(1000),
            polling_rate_hz: Some(1000),
            name: Some("MX Master 3".into()),
        },
        Some(probe::Capabilities {
            dpi_ranges: vec![probe::DpiSpan {
                min: 200,
                max: 8000,
                step: 50,
            }],
            dpi_values: vec![],
            dpi_writable: true,
            report_rates: vec![125, 1000],
            report_rate_writable: true,
        }),
    );
    let infos = super::infos();
    let mx_info = infos.iter().find(|info| info.id == mx).unwrap();
    assert_eq!(mx_info.name, "Logitech MX Master 3");
    assert_eq!(mx_info.connection, "receiver");
    assert_eq!(mx_info.product_id, 0x4082);
    assert_eq!(mx_info.model_id, "0b023");
    assert_eq!(mx_info.product_ids, ["b023", "4082"]);
    let receiver = mx_info.receiver.as_ref().unwrap();
    assert_eq!((receiver.product_id.as_str(), receiver.slot), ("c52b", 1));
    assert_eq!(mx_info.battery.as_ref().map(|b| (b.percent, b.charging)), Some((85, true)));
    let dpi = mx_info.dpi.as_ref().unwrap();
    assert_eq!((dpi.current, dpi.min, dpi.max, dpi.writable), (Some(1000), Some(200), Some(8000), true));
    let rate = mx_info.report_rate.as_ref().unwrap();
    assert_eq!((rate.current, rate.options.clone()), (Some(1000), vec![125, 1000]));
    assert_eq!(mx_info.image_url, "/v1/logitech/devices/Logitech%3A12345678/image");
    assert_eq!(mx_info.protocol, Some("hidpp20"));

    let g502_info = infos.iter().find(|info| info.id == g502).unwrap();
    assert_eq!(g502_info.connection, "usb");
    assert_eq!(g502_info.product_id, 0xc08b);
    assert_eq!(g502_info.model_id, "c08b");
    assert!(g502_info.receiver.is_none());
    assert!(g502_info.dpi.is_none() && g502_info.battery.is_none());
    assert_eq!(g502_info.online, None);
    super::set_inventory_for_test(Vec::new());
}

fn win_interface(path: &str, product_id: u16, page: u16, usage: u16, mi: i32) -> super::transport::Interface {
    super::transport::Interface {
        path: CString::new(path).unwrap(),
        vendor_id: 0x046d,
        product_id,
        usage_page: page,
        usage,
        interface_number: mi,
        serial: String::new(),
        product: "USB Receiver".into(),
        receiver_child: false,
    }
}

#[test]
fn diagnostics_classify_a_windows_nano_receiver_without_showing_paths() {
    let guid = "{4d1e55b2-f16f-11cf-88cb-001111000030}";
    let path = |mi: u8, col: Option<u8>, n: u8| match col {
        Some(col) => format!(r"\\?\hid#vid_046d&pid_c534&mi_{mi:02}&col{col:02}#8&2b2c4a4a&0&{n:04}#{guid}"),
        None => format!(r"\\?\hid#vid_046d&pid_c534&mi_{mi:02}#8&2b2c4a4a&0&{n:04}#{guid}"),
    };
    let interfaces = vec![
        win_interface(&path(0, None, 0), 0xc534, 0x0001, 0x0006, 0),
        win_interface(&path(1, Some(1), 0), 0xc534, 0x0001, 0x0002, 1),
        win_interface(&path(1, Some(4), 3), 0xc534, 0xff00, 0x0001, 1),
        win_interface(&path(1, Some(5), 4), 0xc534, 0xff00, 0x0002, 1),
        // A wired G502 next to it.
        win_interface(r"\\?\hid#vid_046d&pid_c08b&mi_01&col02#9&aa&0&0001#x", 0xc08b, 0xff00, 0x0002, 1),
    ];
    let reports = super::interface_reports(&interfaces, true, &[(0x046d, 0xc534)]);
    assert_eq!(reports.len(), 5);
    let roles: Vec<&str> = reports.iter().map(|r| r.bridge_role).collect();
    assert_eq!(roles, ["ignored", "ignored", "receiver", "receiver", "device"]);
    assert_eq!(reports[2].hidpp_collection, Some("hidpp-short"));
    assert_eq!(reports[3].hidpp_collection, Some("hidpp-long"));
    assert_eq!(reports[2].node_path_hash, reports[3].node_path_hash);
    assert_eq!(reports[3].receiver_family, Some("Nano Receiver"));
    assert_eq!(reports[3].interface_number, 1);
    assert!(reports[..4].iter().all(|r| r.covered && r.held_by_panel));
    assert!(!reports[4].covered && !reports[4].held_by_panel);
    let json = serde_json::to_string(&reports).unwrap();
    assert!(!json.contains("hid#"), "a raw path leaked: {json}");
    assert_eq!(reports[3].path_hash.len(), 12);
}
