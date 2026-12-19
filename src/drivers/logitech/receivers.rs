//! Which Logitech USB product ids are wireless receivers, and how Bridge lists
//! the devices paired to each.
//!
//! The receivers OpenLogi's registry knows (`openlogi-device-registry`) come
//! first, with the protocol it assigns them. Bridge adds older receivers from
//! the public USB id lists: they get the most conservative listing that still
//! works, a read-only ping of each pairing slot. Any other Logitech product id
//! in the `0xC5xx` receiver range is treated the same way, read-only.

use openlogi_device_registry::receiver::{
    RECEIVERS, ReceiverBrand, ReceiverProtocol, find_receiver,
};

use super::transport::LOGITECH_VENDOR_ID;

/// The marketed receiver family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Family {
    Bolt,
    Unifying,
    Lightspeed,
    Nano,
    /// 27 MHz cordless receivers (MX1000, Cordless Desktop era).
    Cordless27Mhz,
    /// A `0xC5xx` product id no table here names.
    Unknown,
}

impl Family {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Bolt => "Logi Bolt Receiver",
            Self::Unifying => "Unifying Receiver",
            Self::Lightspeed => "Lightspeed Receiver",
            Self::Nano => "Nano Receiver",
            Self::Cordless27Mhz => "27 MHz Cordless Receiver",
            Self::Unknown => "Logitech Receiver",
        }
    }
}

/// How the paired devices of a receiver are listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Listing {
    /// Bolt's pairing registers (`0xB5`, sub-registers `0x5N` / `0x6N`).
    Bolt,
    /// Unifying's pairing registers (`0xB5`, sub-registers `0x2N`, `0x3N`,
    /// `0x4N`), falling back to [`Self::Ping`] when the receiver does not
    /// implement them.
    UnifyingRegisters,
    /// A HID++ ping of every slot. Read-only, and finds only devices that are
    /// awake.
    Ping,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReceiverKind {
    pub family: Family,
    pub listing: Listing,
    pub slots: u8,
}

/// Legacy receivers OpenLogi's registry does not list. Product ids are from
/// the public USB id lists; protocol support on them is untested.
const LEGACY: &[(u16, Family)] = &[
    // 27 MHz receivers.
    (0xc50e, Family::Cordless27Mhz),
    (0xc512, Family::Cordless27Mhz),
    (0xc513, Family::Cordless27Mhz),
    (0xc517, Family::Cordless27Mhz),
    // Pre-Unifying 2.4 GHz Nano receivers.
    (0xc51b, Family::Nano),
    (0xc521, Family::Nano),
    (0xc525, Family::Nano),
    (0xc526, Family::Nano),
    (0xc529, Family::Nano),
    (0xc52e, Family::Nano),
    (0xc52f, Family::Nano),
    (0xc531, Family::Nano),
    // Lightspeed receivers beyond the registry's list.
    (0xc545, Family::Lightspeed),
];

/// Every Logitech product id range Bridge treats as a receiver: the whole
/// `0xC5xx` block (see [`receiver_kind`]), inclusive.
pub(crate) const RECEIVER_PRODUCT_RANGE: (u16, u16) = (0xc500, 0xc5ff);

/// Every receiver product id a table here names (OpenLogi's registry and the
/// legacy list), sorted. Bridge drives each of them whether or not it found a
/// device behind it, so the control panel must never open them itself.
pub(crate) fn known_receiver_products() -> Vec<u16> {
    let mut products: Vec<u16> = RECEIVERS
        .iter()
        .filter(|receiver| receiver.vendor_id == LOGITECH_VENDOR_ID)
        .map(|receiver| receiver.product_id)
        .chain(LEGACY.iter().map(|(product_id, _)| *product_id))
        .collect();
    products.sort_unstable();
    products.dedup();
    products
}

/// The receiver `product_id` is, or `None` for a device that is not one.
pub(crate) fn receiver_kind(vendor_id: u16, product_id: u16) -> Option<ReceiverKind> {
    if vendor_id != LOGITECH_VENDOR_ID {
        return None;
    }
    if let Some(known) = find_receiver(vendor_id, product_id) {
        let family = match known.brand {
            ReceiverBrand::Bolt => Family::Bolt,
            ReceiverBrand::Unifying => Family::Unifying,
            ReceiverBrand::Nano => Family::Nano,
            ReceiverBrand::Lightspeed => Family::Lightspeed,
        };
        let listing = match known.protocol {
            ReceiverProtocol::Bolt => Listing::Bolt,
            ReceiverProtocol::Unifying => Listing::UnifyingRegisters,
        };
        return Some(ReceiverKind {
            family,
            listing,
            slots: known.pairing_slots().unwrap_or(6),
        });
    }
    if let Some((_, family)) = LEGACY.iter().find(|(id, _)| *id == product_id) {
        return Some(match family {
            Family::Cordless27Mhz => ReceiverKind {
                family: *family,
                listing: Listing::Ping,
                slots: 4,
            },
            _ => ReceiverKind {
                family: *family,
                listing: Listing::UnifyingRegisters,
                slots: 6,
            },
        });
    }
    let (first, last) = RECEIVER_PRODUCT_RANGE;
    (first..=last).contains(&product_id).then_some(ReceiverKind {
        family: Family::Unknown,
        listing: Listing::Ping,
        slots: 6,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_receivers_keep_openlogis_protocol() {
        let bolt = receiver_kind(0x046d, 0xc548).unwrap();
        assert_eq!((bolt.family, bolt.listing), (Family::Bolt, Listing::Bolt));
        let unifying = receiver_kind(0x046d, 0xc52b).unwrap();
        assert_eq!(unifying.listing, Listing::UnifyingRegisters);
        assert_eq!(unifying.slots, 6);
        assert_eq!(
            receiver_kind(0x046d, 0xc539).unwrap().family,
            Family::Lightspeed
        );
        assert_eq!(receiver_kind(0x046d, 0xc534).unwrap().family, Family::Nano);
    }

    #[test]
    fn legacy_and_unknown_receivers_are_listed_read_only() {
        let mx1000 = receiver_kind(0x046d, 0xc50e).unwrap();
        assert_eq!(
            (mx1000.family, mx1000.listing),
            (Family::Cordless27Mhz, Listing::Ping)
        );
        assert_eq!(receiver_kind(0x046d, 0xc52f).unwrap().family, Family::Nano);
        let unknown = receiver_kind(0x046d, 0xc5aa).unwrap();
        assert_eq!(
            (unknown.family, unknown.listing),
            (Family::Unknown, Listing::Ping)
        );
    }

    #[test]
    fn every_known_receiver_is_in_the_receiver_range_and_listed() {
        let known = known_receiver_products();
        // The M220's nano receivers, a Unifying, a Bolt and a 27 MHz one.
        for product in [0xc534, 0xc52f, 0xc52b, 0xc548, 0xc50e, 0xc545] {
            assert!(known.contains(&product), "{product:04x} missing");
        }
        let (first, last) = RECEIVER_PRODUCT_RANGE;
        for product in &known {
            assert!((first..=last).contains(product), "{product:04x}");
            assert!(receiver_kind(0x046d, *product).is_some(), "{product:04x}");
        }
        assert!(known.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn peripherals_are_not_receivers() {
        // G502 HERO (wired), MX Master 3 over Bluetooth, another vendor.
        assert_eq!(receiver_kind(0x046d, 0xc08b), None);
        assert_eq!(receiver_kind(0x046d, 0xb023), None);
        assert_eq!(receiver_kind(0x1532, 0xc52b), None);
    }
}
