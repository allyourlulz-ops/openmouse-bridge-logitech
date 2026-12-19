//! The HID side of the native Logitech driver: which HID interfaces carry
//! HID++, and a `RawHidChannel` for `openlogi-hidpp` built on Bridge's own
//! `hidapi`.
//!
//! Enumeration never opens a device. A HID++ node is a Logitech HID interface
//! declaring one of the vendor collections HID++ rides on:
//!
//! - `0xFF00 / 0x0002` (long report `0x11`) and `0xFF00 / 0x0001` (short
//!   report `0x10`): USB devices, wired gaming mice and every receiver;
//! - `0xFF43 / 0x0202`: Bluetooth Low Energy devices, long reports only;
//! - `0xFF43 / 0x0602` and `0xFF43 / 0x1A02`: wired G keyboards and the MX
//!   Creative Keypad, which carry both report sizes.
//!
//! Windows splits a device's top-level collections into separate handles, so
//! the short collection is a sibling path of the long one there and is paired
//! with it by path. Linux and macOS give one node per interface carrying both.

use std::{
    error::Error,
    ffi::{CStr, CString},
    io,
    sync::Mutex,
    time::{Duration, Instant},
};

use hidpp::{
    async_trait,
    channel::{RawHidChannel, SHORT_REPORT_ID},
};

pub(crate) const LOGITECH_VENDOR_ID: u16 = 0x046d;
const HIDPP_PAGE: u16 = 0xff00;
const SHORT_USAGE: u16 = 0x0001;

/// HID++ long-report collections as `(usage page, usage, long only)`.
const LONG_COLLECTIONS: [(u16, u16, bool); 4] = [
    (0xff00, 0x0002, false),
    (0xff43, 0x0202, true),
    (0xff43, 0x0602, false),
    (0xff43, 0x1a02, false),
];

/// One HID interface as enumeration reports it. Built from
/// `hidapi::DeviceInfo`, or by hand in tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Interface {
    pub path: CString,
    pub vendor_id: u16,
    pub product_id: u16,
    pub usage_page: u16,
    pub usage: u16,
    /// The USB interface number (`-1` when the OS does not say; Windows
    /// takes it from the path's `MI_NN` token).
    pub interface_number: i32,
    pub serial: String,
    pub product: String,
    /// A per-device node the Linux `hid-logitech-dj` driver creates under a
    /// receiver: HID++ for it goes through the receiver instead.
    pub receiver_child: bool,
}

impl Interface {
    pub(crate) fn from_info(info: &hidapi::DeviceInfo) -> Self {
        Self {
            path: info.path().to_owned(),
            vendor_id: info.vendor_id(),
            product_id: info.product_id(),
            usage_page: info.usage_page(),
            usage: info.usage(),
            interface_number: info.interface_number(),
            serial: info.serial_number().unwrap_or_default().trim().to_owned(),
            product: info.product_string().unwrap_or_default().trim().to_owned(),
            receiver_child: crate::hid::is_receiver_child(info.path()),
        }
    }
}

/// A HID interface Bridge can talk HID++ on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HidppNode {
    /// Stable key for the node: its main path, lossily as text.
    pub key: String,
    /// The long-report collection, or the short one on a short-only node.
    pub path: CString,
    /// Windows only: the sibling short-report collection.
    pub short_path: Option<CString>,
    pub vendor_id: u16,
    pub product_id: u16,
    pub serial: String,
    pub product: String,
    pub supports_short: bool,
    pub supports_long: bool,
}

fn long_collection(usage_page: u16, usage: u16) -> Option<bool> {
    LONG_COLLECTIONS
        .iter()
        .find(|(page, id, _)| (*page, *id) == (usage_page, usage))
        .map(|(_, _, long_only)| *long_only)
}

fn is_short_collection(usage_page: u16, usage: u16) -> bool {
    (usage_page, usage) == (HIDPP_PAGE, SHORT_USAGE)
}

/// The part of a Windows collection path its sibling collections share: the
/// `&ColNN` token and the instance id's last `&NNNN` segment removed. Any
/// other shape is returned whole (lowercased), so it never pairs.
pub(crate) fn collection_group(path: &str) -> String {
    let lower = path.to_ascii_lowercase();
    let parts: Vec<&str> = lower.split('#').collect();
    if parts.len() < 3 {
        return lower;
    }
    let hardware: Vec<&str> = parts[1]
        .split('&')
        .filter(|part| !part.starts_with("col"))
        .collect();
    let instance = parts[2]
        .rsplit_once('&')
        .map_or(parts[2], |(head, _)| head);
    format!("{}#{}#{}", parts[0], hardware.join("&"), instance)
}

fn lossy(path: &CStr) -> String {
    path.to_string_lossy().into_owned()
}

/// The HID++ nodes among `interfaces`, one per physical HID++ endpoint.
/// `split_collections` is true on Windows, where the short and long
/// collections of one interface have their own paths.
pub(crate) fn hidpp_nodes(interfaces: &[Interface], split_collections: bool) -> Vec<HidppNode> {
    let logitech: Vec<&Interface> = interfaces
        .iter()
        .filter(|info| info.vendor_id == LOGITECH_VENDOR_ID && !info.receiver_child)
        .collect();
    let mut nodes: Vec<HidppNode> = Vec::new();
    for info in &logitech {
        let Some(long_only) = long_collection(info.usage_page, info.usage) else {
            continue;
        };
        if nodes.iter().any(|node| node.path == info.path) {
            continue;
        }
        let (supports_short, short_path) = if long_only {
            (false, None)
        } else if split_collections {
            let group = collection_group(&lossy(&info.path));
            let sibling = logitech.iter().find(|other| {
                other.path != info.path
                    && is_short_collection(other.usage_page, other.usage)
                    && collection_group(&lossy(&other.path)) == group
            });
            (sibling.is_some(), sibling.map(|other| other.path.clone()))
        } else {
            // One node carries both report sizes.
            (true, None)
        };
        nodes.push(HidppNode {
            key: lossy(&info.path),
            path: info.path.clone(),
            short_path,
            vendor_id: info.vendor_id,
            product_id: info.product_id,
            serial: info.serial.clone(),
            product: info.product.clone(),
            supports_short,
            supports_long: true,
        });
    }
    // Short-only HID++ interfaces: early receivers and corded devices that
    // declare only the 7-byte HID++ 1.0 report.
    for info in &logitech {
        if !is_short_collection(info.usage_page, info.usage) {
            continue;
        }
        let claimed = nodes.iter().any(|node| {
            node.path == info.path || node.short_path.as_deref() == Some(info.path.as_c_str())
        }) || (split_collections
            && logitech.iter().any(|other| {
                long_collection(other.usage_page, other.usage).is_some()
                    && collection_group(&lossy(&other.path))
                        == collection_group(&lossy(&info.path))
            }))
            || (!split_collections
                && logitech.iter().any(|other| {
                    other.path == info.path
                        && long_collection(other.usage_page, other.usage).is_some()
                }));
        if claimed {
            continue;
        }
        nodes.push(HidppNode {
            key: lossy(&info.path),
            path: info.path.clone(),
            short_path: None,
            vendor_id: info.vendor_id,
            product_id: info.product_id,
            serial: info.serial.clone(),
            product: info.product.clone(),
            supports_short: true,
            supports_long: false,
        });
    }
    nodes
}

/// Whether the OS hands out one path per top-level collection (Windows).
pub(crate) const SPLIT_COLLECTIONS: bool = cfg!(target_os = "windows");

/// Every Logitech HID interface (collection, on Windows) the OS reports.
/// Enumeration only.
pub(crate) fn enumerate_interfaces() -> anyhow::Result<Vec<Interface>> {
    let api = crate::hid::new_api()?;
    Ok(api
        .device_list()
        .filter(|info| info.vendor_id() == LOGITECH_VENDOR_ID)
        .map(Interface::from_info)
        .collect())
}

/// Every HID++ node on the bus. Enumeration only.
pub(crate) fn enumerate() -> anyhow::Result<Vec<HidppNode>> {
    Ok(hidpp_nodes(&enumerate_interfaces()?, SPLIT_COLLECTIONS))
}

/// Which HID++ collection an interface declares, if any.
pub(crate) fn collection_kind(usage_page: u16, usage: u16) -> Option<&'static str> {
    if is_short_collection(usage_page, usage) {
        return Some("hidpp-short");
    }
    match long_collection(usage_page, usage)? {
        true => Some("hidpp-long-only"),
        false => Some("hidpp-long"),
    }
}

/// How long one `read_report` call waits before handing control back to the
/// channel's read loop (which then checks whether it should stop).
const READ_SLICE: Duration = Duration::from_millis(60);
const READ_POLL_MS: i32 = 12;

/// A HID++ node opened through `hidapi`.
pub(crate) struct HidapiChannel {
    vendor_id: u16,
    product_id: u16,
    main: Mutex<hidapi::HidDevice>,
    short: Option<Mutex<hidapi::HidDevice>>,
    supports: (bool, bool),
}

impl HidapiChannel {
    pub(crate) fn open(node: &HidppNode) -> anyhow::Result<Self> {
        let api = crate::hid::new_api()?;
        let main = api.open_path(&node.path)?;
        let short = match &node.short_path {
            Some(path) => Some(Mutex::new(api.open_path(path)?)),
            None => None,
        };
        Ok(Self {
            vendor_id: node.vendor_id,
            product_id: node.product_id,
            main: Mutex::new(main),
            short,
            supports: (node.supports_short, node.supports_long),
        })
    }
}

fn boxed(error: impl Into<Box<dyn Error + Send + Sync>>) -> Box<dyn Error + Send + Sync> {
    error.into()
}

fn lock(device: &Mutex<hidapi::HidDevice>) -> std::sync::MutexGuard<'_, hidapi::HidDevice> {
    device
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[async_trait]
impl RawHidChannel for HidapiChannel {
    fn vendor_id(&self) -> u16 {
        self.vendor_id
    }

    fn product_id(&self) -> u16 {
        self.product_id
    }

    async fn write_report(&self, src: &[u8]) -> Result<usize, Box<dyn Error + Sync + Send>> {
        let device = match (&self.short, src.first()) {
            (Some(short), Some(&SHORT_REPORT_ID)) => short,
            _ => &self.main,
        };
        lock(device).write(src).map_err(boxed)
    }

    async fn read_report(&self, buf: &mut [u8]) -> Result<usize, Box<dyn Error + Sync + Send>> {
        let deadline = Instant::now() + READ_SLICE;
        loop {
            let read = lock(&self.main)
                .read_timeout(buf, READ_POLL_MS)
                .map_err(boxed)?;
            if read > 0 {
                return Ok(read);
            }
            if let Some(short) = &self.short {
                let read = lock(short).read_timeout(buf, READ_POLL_MS).map_err(boxed)?;
                if read > 0 {
                    return Ok(read);
                }
            }
            if Instant::now() >= deadline {
                return Err(boxed(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "no HID++ report yet",
                )));
            }
        }
    }

    fn supports_short_long_hidpp(&self) -> Option<(bool, bool)> {
        Some(self.supports)
    }

    async fn get_report_descriptor(
        &self,
        _buf: &mut [u8],
    ) -> Result<usize, Box<dyn Error + Sync + Send>> {
        // Never asked: `supports_short_long_hidpp` always answers.
        Err(boxed(io::Error::new(
            io::ErrorKind::Unsupported,
            "the report layout comes from enumeration",
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn interface(path: &str, product_id: u16, page: u16, usage: u16) -> Interface {
        Interface {
            path: CString::new(path).unwrap(),
            vendor_id: LOGITECH_VENDOR_ID,
            product_id,
            usage_page: page,
            usage,
            interface_number: -1,
            serial: String::new(),
            product: "USB Receiver".into(),
            receiver_child: false,
        }
    }

    #[test]
    fn linux_lists_one_node_per_hidraw_with_both_report_sizes() {
        let nodes = hidpp_nodes(
            &[
                interface("/dev/hidraw0", 0xc52b, 0x0001, 0x0002),
                interface("/dev/hidraw2", 0xc52b, 0xff00, 0x0001),
                interface("/dev/hidraw2", 0xc52b, 0xff00, 0x0002),
                // A keyboard's consumer-control interface is not HID++.
                interface("/dev/hidraw3", 0xc52b, 0x000c, 0x0001),
            ],
            false,
        );
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].key, "/dev/hidraw2");
        assert!(nodes[0].supports_short && nodes[0].supports_long);
        assert_eq!(nodes[0].short_path, None);
    }

    #[test]
    fn windows_pairs_the_short_collection_with_its_long_sibling() {
        let long = r"\\?\hid#vid_046d&pid_c52b&mi_02&col02#9&2e21f2a0&0&0001#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let short = r"\\?\hid#vid_046d&pid_c52b&mi_02&col01#9&2e21f2a0&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let other = r"\\?\hid#vid_046d&pid_c548&mi_02&col01#7&11111111&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let nodes = hidpp_nodes(
            &[
                interface(short, 0xc52b, 0xff00, 0x0001),
                interface(long, 0xc52b, 0xff00, 0x0002),
                interface(other, 0xc548, 0xff00, 0x0001),
            ],
            true,
        );
        assert_eq!(nodes.len(), 2, "{nodes:#?}");
        assert_eq!(nodes[0].path.to_str().unwrap(), long);
        assert_eq!(nodes[0].short_path.as_ref().unwrap().to_str().unwrap(), short);
        assert!(nodes[0].supports_short);
        // A short collection with no long sibling is a short-only node.
        assert_eq!(nodes[1].product_id, 0xc548);
        assert!(nodes[1].supports_short && !nodes[1].supports_long);
    }

    /// What Windows 10 reports for a nano receiver (M220 / MK270 class,
    /// `046d:c534`): interface 0 is the keyboard, interface 1 carries the
    /// mouse, consumer, system-control and both HID++ collections, each with
    /// its own path. `id` is the instance id's shared part.
    fn windows_nano(product_id: u16, id: &str, upper: bool) -> Vec<Interface> {
        let collections: [(u8, u8, u16, u16); 6] = [
            (0, 0, 0x0001, 0x0006),
            (1, 1, 0x0001, 0x0002),
            (1, 2, 0x000c, 0x0001),
            (1, 3, 0x0001, 0x0080),
            (1, 4, 0xff00, 0x0001),
            (1, 5, 0xff00, 0x0002),
        ];
        collections
            .iter()
            .map(|(mi, col, page, usage)| {
                let path = if *mi == 0 {
                    format!(r"\\?\hid#vid_046d&pid_{product_id:04x}&mi_00#{id}&0&0000#{{4d1e55b2-f16f-11cf-88cb-001111000030}}")
                } else {
                    format!(
                        r"\\?\hid#vid_046d&pid_{product_id:04x}&mi_01&col{col:02}#{id}&0&{:04}#{{4d1e55b2-f16f-11cf-88cb-001111000030}}",
                        col - 1
                    )
                };
                let path = if upper { path.to_ascii_uppercase() } else { path };
                let mut info = interface(&path, product_id, *page, *usage);
                info.interface_number = i32::from(*mi);
                info
            })
            .collect()
    }

    #[test]
    fn windows_nano_receiver_yields_one_node_with_both_report_sizes() {
        for upper in [false, true] {
            let interfaces = windows_nano(0xc534, "8&2b2c4a4a", upper);
            let nodes = hidpp_nodes(&interfaces, true);
            assert_eq!(nodes.len(), 1, "{nodes:#?}");
            let node = &nodes[0];
            assert_eq!(node.product_id, 0xc534);
            assert!(node.supports_short && node.supports_long);
            assert!(lossy(&node.path).to_ascii_lowercase().contains("&col05#"));
            assert!(
                lossy(node.short_path.as_ref().unwrap())
                    .to_ascii_lowercase()
                    .contains("&col04#")
            );
            assert!(super::super::receivers::receiver_kind(node.vendor_id, node.product_id).is_some());
        }
    }

    #[test]
    fn windows_two_nano_receivers_of_one_model_stay_apart() {
        let mut interfaces = windows_nano(0xc534, "8&2b2c4a4a", false);
        interfaces.extend(windows_nano(0xc534, "8&11d0be7", false));
        let nodes = hidpp_nodes(&interfaces, true);
        assert_eq!(nodes.len(), 2);
        for node in &nodes {
            let group = collection_group(&lossy(&node.path));
            assert_eq!(
                collection_group(&lossy(node.short_path.as_ref().unwrap())),
                group
            );
        }
        assert_ne!(nodes[0].key, nodes[1].key);
    }

    #[test]
    fn windows_short_only_receiver_is_a_short_node() {
        // An older nano receiver (c52f) that declares only the short report.
        let interfaces: Vec<Interface> = windows_nano(0xc52f, "7&1ec1c9a7", false)
            .into_iter()
            .filter(|info| (info.usage_page, info.usage) != (0xff00, 0x0002))
            .collect();
        let nodes = hidpp_nodes(&interfaces, true);
        assert_eq!(nodes.len(), 1);
        assert!(nodes[0].supports_short && !nodes[0].supports_long);
        assert!(lossy(&nodes[0].path).contains("&col04#"));
    }

    #[test]
    fn windows_long_collection_listed_before_its_short_sibling_still_pairs() {
        let mut interfaces = windows_nano(0xc534, "8&2b2c4a4a", false);
        interfaces.reverse();
        let nodes = hidpp_nodes(&interfaces, true);
        assert_eq!(nodes.len(), 1);
        assert!(nodes[0].short_path.is_some());
    }

    #[test]
    fn collection_kinds() {
        assert_eq!(collection_kind(0xff00, 0x0001), Some("hidpp-short"));
        assert_eq!(collection_kind(0xff00, 0x0002), Some("hidpp-long"));
        assert_eq!(collection_kind(0xff43, 0x0202), Some("hidpp-long-only"));
        assert_eq!(collection_kind(0x0001, 0x0002), None);
    }

    #[test]
    fn bluetooth_low_energy_nodes_are_long_only() {
        let nodes = hidpp_nodes(&[interface("/dev/hidraw5", 0xb034, 0xff43, 0x0202)], false);
        assert_eq!(nodes.len(), 1);
        assert!(!nodes[0].supports_short && nodes[0].supports_long);
    }

    #[test]
    fn receiver_children_and_other_vendors_are_skipped() {
        let mut child = interface("/dev/hidraw7", 0xc52b, 0xff00, 0x0002);
        child.receiver_child = true;
        let mut foreign = interface("/dev/hidraw8", 0x1234, 0xff00, 0x0002);
        foreign.vendor_id = 0x1532;
        assert!(hidpp_nodes(&[child, foreign], false).is_empty());
    }

    #[test]
    fn collection_groups_ignore_the_collection_and_instance_suffix() {
        assert_eq!(
            collection_group(r"\\?\HID#VID_046D&PID_C52B&MI_02&Col01#9&ABC&0&0000#{x}"),
            collection_group(r"\\?\hid#vid_046d&pid_c52b&mi_02&col02#9&abc&0&0001#{x}"),
        );
        assert_ne!(
            collection_group(r"\\?\hid#vid_046d&pid_c52b&mi_02&col01#9&abc&0&0000#{x}"),
            collection_group(r"\\?\hid#vid_046d&pid_c52b&mi_01&col01#9&abc&0&0000#{x}"),
        );
        assert_eq!(collection_group("/dev/hidraw0"), "/dev/hidraw0");
    }
}
