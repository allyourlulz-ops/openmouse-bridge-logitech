//! Product pictures for the tray panel's device rows.
//!
//! Logitech devices get the front render Logitech Options+ shows, found the
//! way OpenLogi finds it (`openlogi-assets`, MIT OR Apache-2.0): the asset
//! mirror at <https://assets.openlogi.org> publishes an `index.json` that maps
//! each product depot to the model ids it answers to and the files it ships,
//! each with a SHA-256. A device's key is `{extended_model_id:x}{pid:04x}`
//! from HID++ DeviceInformation; when that misses, the bare product id
//! (receiver wireless PID or USB/Bluetooth PID) is matched as a suffix, and
//! last the device name against the depot's display name.
//!
//! The renders are Logitech's own product images. Nothing is bundled: they
//! are downloaded at run time, on a background thread, into
//! `<Bridge config dir>/device-images/`, checked against the index's SHA-256,
//! and reused from there offline. Every other device, a Logitech device the
//! index does not know (most older ones), and any failure get a generic
//! mouse, keyboard, receiver or headset icon drawn by the panel.
//!
//! `OPENMOUSE_DEVICE_IMAGES=0` (or `off`, `false`, `no`) turns downloads off;
//! renders already on disk are then still shown. `OPENMOUSE_DEVICE_IMAGES_BASE`
//! points the lookup at another mirror with the same layout.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Turns downloads off when set to `0`, `off`, `false` or `no`.
pub const DISABLE_ENV: &str = "OPENMOUSE_DEVICE_IMAGES";
/// Another mirror with the same layout as [`DEFAULT_BASE`].
pub const BASE_ENV: &str = "OPENMOUSE_DEVICE_IMAGES_BASE";
/// OpenLogi's production asset mirror.
pub const DEFAULT_BASE: &str = "https://assets.openlogi.org";

const INDEX_NAME: &str = "index.json";
const KNOWN_NAME: &str = "devices.json";
/// The renders a depot can ship, most preferred first (OpenLogi's
/// `FRONT_RENDER_FILES`): newer depots use `front_core.png`, older ones
/// `front.png`.
pub const FRONT_RENDER_FILES: [&str; 2] = ["front_core.png", "front.png"];
/// The index is a few hundred KB; anything much bigger is not an index.
pub const MAX_INDEX_BYTES: usize = 8 * 1024 * 1024;
/// A front render is a few hundred KB.
pub const MAX_RENDER_BYTES: usize = 4 * 1024 * 1024;
/// How long a downloaded index is used before it is fetched again. A stale
/// one is still used when the fetch fails.
const INDEX_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);
/// How long a failed fetch waits before the next try, so an offline machine
/// does not retry on every panel refresh.
const RETRY_AFTER: Duration = Duration::from_secs(30 * 60);

/// Which generic icon a device gets without a product picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GenericKind {
    #[default]
    Mouse,
    Keyboard,
    Receiver,
    Headset,
}

impl GenericKind {
    /// The kind a product name suggests; a mouse unless a word says otherwise.
    pub fn from_name(name: &str) -> Self {
        let name = name.to_ascii_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
        if has(&["headset", "headphone", "earbud", "earphone"]) {
            Self::Headset
        } else if has(&["keyboard", "keypad", "numpad", " keys"]) {
            Self::Keyboard
        } else if has(&["receiver", "dongle", "unifying", "lightspeed", "bolt"]) {
            Self::Receiver
        } else {
            Self::Mouse
        }
    }
}

/// What Bridge knows about a device to look its picture up.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceModel {
    /// Only Logitech devices are looked up; the rest get a generic icon.
    pub logitech: bool,
    pub kind: GenericKind,
    /// HID++ DeviceInformation's extended model byte, when the device told.
    pub extended_model_id: Option<u8>,
    /// Product ids, most specific first: DeviceInformation's transport ids,
    /// the receiver's wireless PID, the USB or Bluetooth PID.
    pub product_ids: Vec<u16>,
    /// The device's name, matched against the depot's display name last.
    pub name: Option<String>,
}

/// What the panel shows for a device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceImage {
    /// A product picture on disk (PNG with transparency).
    Render(PathBuf),
    Generic(GenericKind),
}

// ---------------------------------------------------------------------------
// The index (the schema of OpenLogi's `stage_assets.py`).

#[derive(Debug, Deserialize)]
pub struct Index {
    pub schema_version: u32,
    /// Sorted, so a suffix match that several depots share always picks the
    /// same one.
    pub devices: BTreeMap<String, DeviceEntry>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DeviceEntry {
    #[serde(rename = "modelId")]
    pub model_id: String,
    #[serde(rename = "modelIds", default)]
    pub model_ids: Vec<String>,
    #[serde(rename = "displayName", default)]
    pub display_name: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    pub asset_path: String,
    #[serde(default)]
    pub files: Vec<FileEntry>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct FileEntry {
    pub name: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub bytes: u64,
}

impl DeviceEntry {
    fn model_id_candidates(&self) -> impl Iterator<Item = &str> + '_ {
        std::iter::once(self.model_id.as_str()).chain(
            self.model_ids
                .iter()
                .map(String::as_str)
                .filter(|id| !id.eq_ignore_ascii_case(&self.model_id)),
        )
    }

    /// The depot's front render, when it ships one.
    pub fn front_render(&self) -> Option<&FileEntry> {
        FRONT_RENDER_FILES
            .iter()
            .find_map(|name| self.files.iter().find(|file| file.name == *name))
    }

    /// The generic icon the depot's type suggests.
    pub fn generic_kind(&self) -> Option<GenericKind> {
        match self.kind.to_ascii_uppercase().as_str() {
            "MOUSE" | "TRACKBALL" | "TOUCHPAD" | "PRESENTER" => Some(GenericKind::Mouse),
            "KEYBOARD" | "NUMPAD" => Some(GenericKind::Keyboard),
            "HEADSET" | "HEADPHONES" => Some(GenericKind::Headset),
            "RECEIVER" | "DONGLE" => Some(GenericKind::Receiver),
            _ => None,
        }
    }
}

impl Index {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let index: Self = serde_json::from_slice(bytes).context("the device image index is not valid JSON")?;
        ensure!(
            index.schema_version == 1,
            "unsupported device image index schema {}",
            index.schema_version
        );
        Ok(index)
    }

    fn find(&self, matches: impl Fn(&str) -> bool) -> Option<(&str, &DeviceEntry)> {
        self.devices
            .iter()
            .find(|(_, entry)| entry.model_id_candidates().any(&matches))
            .map(|(depot, entry)| (depot.as_str(), entry))
    }

    /// The depot for `model`, by (1) `{ext:x}{pid:04x}`, (2) the bare PID as
    /// a suffix of a listed model id, (3) the name against `displayName`.
    pub fn resolve(&self, model: &DeviceModel) -> Option<(&str, &DeviceEntry)> {
        let pids: Vec<u16> = model.product_ids.iter().copied().filter(|id| *id != 0).collect();
        if let Some(ext) = model.extended_model_id {
            for pid in &pids {
                let key = format!("{ext:x}{pid:04x}");
                if let Some(hit) = self.find(|id| id.eq_ignore_ascii_case(&key)) {
                    return Some(hit);
                }
            }
        }
        for pid in &pids {
            let suffix = format!("{pid:04x}");
            if let Some(hit) = self.find(|id| id.to_ascii_lowercase().ends_with(&suffix)) {
                return Some(hit);
            }
        }
        let name = model.name.as_deref().map(display_name_of)?;
        if name.is_empty() {
            return None;
        }
        self.devices
            .iter()
            .find(|(_, entry)| entry.display_name.eq_ignore_ascii_case(name))
            .map(|(depot, entry)| (depot.as_str(), entry))
    }
}

/// A device name without the brand: "Logitech MX Master 3S" is "MX Master 3S".
fn display_name_of(name: &str) -> &str {
    let name = name.trim();
    for prefix in ["logitech ", "logi "] {
        if name.len() > prefix.len() && name[..prefix.len()].eq_ignore_ascii_case(prefix) {
            return name[prefix.len()..].trim();
        }
    }
    name
}

/// Whether a path or file name from the index is safe to join to a URL and
/// to name a cache file: relative, no `..`, plain characters.
fn safe_relative(path: &str, allow_slash: bool) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.') || (allow_slash && b == b'/'))
        && path.split('/').all(|part| part != ".." && part != ".")
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The URL and cache file name of a depot's front render.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderRef {
    pub url: String,
    pub file_name: String,
    pub sha256: Option<String>,
}

pub fn render_ref(base: &str, depot: &str, entry: &DeviceEntry) -> Option<RenderRef> {
    let file = entry.front_render()?;
    let asset_path = entry.asset_path.trim_start_matches('/');
    if !safe_relative(asset_path, true) || !safe_relative(depot, false) {
        return None;
    }
    let sha256 = is_sha256(&file.sha256).then(|| file.sha256.to_ascii_lowercase());
    let file_name = match &sha256 {
        Some(sha) => format!("{sha}.png"),
        None => format!("{depot}-{}", file.name),
    };
    let separator = if asset_path.ends_with('/') { "" } else { "/" };
    Some(RenderRef {
        url: format!("{}/{asset_path}{separator}{}", base.trim_end_matches('/'), file.name),
        file_name,
        sha256,
    })
}

// ---------------------------------------------------------------------------
// The cache and the fetch.

/// How the cache reaches the network; tests pass fixtures.
pub trait Fetch {
    fn get(&self, url: &str, max_bytes: usize) -> Result<Vec<u8>>;
}

/// The real network, through Bridge's reqwest client with the same public
/// address checks, timeouts and size caps as `remote_image`.
pub struct Network;

impl Fetch for Network {
    fn get(&self, url: &str, max_bytes: usize) -> Result<Vec<u8>> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .context("could not start the download runtime")?;
        runtime.block_on(crate::remote_image::fetch_bytes(url, max_bytes))
    }
}

/// The on-disk cache: `index.json`, `devices.json` (device id to the render
/// it resolved to, so a device that is not plugged in keeps its picture) and
/// the renders, named by their SHA-256.
pub struct Cache {
    dir: PathBuf,
    base: String,
    downloads: bool,
}

/// What [`Cache::resolve`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolved {
    Render(PathBuf),
    /// The index knows the device but has no render, or knows nothing of it;
    /// the kind is the depot's when it has one.
    NoRender(Option<GenericKind>),
}

impl Cache {
    pub fn new(dir: PathBuf, base: String, downloads: bool) -> Self {
        Self { dir, base, downloads }
    }

    fn index_path(&self) -> PathBuf {
        self.dir.join(INDEX_NAME)
    }

    fn renders(&self) -> PathBuf {
        self.dir.join("renders")
    }

    /// The cached index, fetching a new one when it is missing or old and
    /// downloads are on. A failed fetch falls back to the cached copy.
    pub fn index(&self, fetch: &dyn Fetch) -> Result<Index> {
        let path = self.index_path();
        let cached = fs::read(&path).ok();
        let fresh = fs::metadata(&path)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age < INDEX_MAX_AGE);
        if let Some(bytes) = &cached
            && (fresh || !self.downloads)
            && let Ok(index) = Index::parse(bytes)
        {
            return Ok(index);
        }
        if self.downloads {
            let url = format!("{}/{INDEX_NAME}", self.base.trim_end_matches('/'));
            match fetch.get(&url, MAX_INDEX_BYTES).and_then(|bytes| {
                let index = Index::parse(&bytes)?;
                Ok((bytes, index))
            }) {
                Ok((bytes, index)) => {
                    write_atomic(&path, &bytes)?;
                    return Ok(index);
                }
                Err(error) => {
                    if let Some(index) = cached.as_deref().and_then(|bytes| Index::parse(bytes).ok()) {
                        tracing::debug!(%error, "Using the cached device image index");
                        return Ok(index);
                    }
                    return Err(error);
                }
            }
        }
        bail!("no device image index is cached and downloads are off")
    }

    /// The render on disk when it is there and matches its hash.
    pub fn cached_render(&self, render: &RenderRef) -> Option<PathBuf> {
        let path = self.renders().join(&render.file_name);
        let bytes = fs::read(&path).ok()?;
        let valid = crate::remote_image::image_type(&bytes) == Some("image/png")
            && render.sha256.as_ref().is_none_or(|sha| sha256_hex(&bytes) == *sha);
        if valid {
            Some(path)
        } else {
            let _ = fs::remove_file(&path);
            None
        }
    }

    /// The render on disk, downloading it first when needed.
    pub fn render(&self, render: &RenderRef, fetch: &dyn Fetch) -> Result<PathBuf> {
        if let Some(path) = self.cached_render(render) {
            return Ok(path);
        }
        ensure!(self.downloads, "device image downloads are off");
        let bytes = fetch.get(&render.url, MAX_RENDER_BYTES)?;
        ensure!(
            crate::remote_image::image_type(&bytes) == Some("image/png"),
            "the device image is not a PNG"
        );
        if let Some(sha) = &render.sha256 {
            ensure!(sha256_hex(&bytes) == *sha, "the device image does not match its checksum");
        }
        let path = self.renders().join(&render.file_name);
        write_atomic(&path, &bytes)?;
        Ok(path)
    }

    /// The picture for `model`: the index lookup, then the render.
    pub fn resolve(&self, model: &DeviceModel, fetch: &dyn Fetch) -> Result<Resolved> {
        let index = self.index(fetch)?;
        let Some((depot, entry)) = index.resolve(model) else {
            return Ok(Resolved::NoRender(None));
        };
        let kind = entry.generic_kind();
        let Some(render) = render_ref(&self.base, depot, entry) else {
            return Ok(Resolved::NoRender(kind));
        };
        Ok(Resolved::Render(self.render(&render, fetch)?))
    }

    fn known_path(&self) -> PathBuf {
        self.dir.join(KNOWN_NAME)
    }

    /// Device ids and the render file each resolved to.
    pub fn known(&self) -> HashMap<String, String> {
        fs::read(self.known_path())
            .ok()
            .and_then(|bytes| serde_json::from_slice::<KnownRenders>(&bytes).ok())
            .map(|known| known.devices)
            .unwrap_or_default()
    }

    pub fn remember(&self, device_id: &str, render: &Path) -> Result<()> {
        let Some(name) = render.file_name().and_then(|name| name.to_str()) else {
            return Ok(());
        };
        let mut devices = self.known();
        if devices.get(device_id).map(String::as_str) == Some(name) {
            return Ok(());
        }
        devices.insert(device_id.to_owned(), name.to_owned());
        let bytes = serde_json::to_vec_pretty(&KnownRenders { devices })?;
        write_atomic(&self.known_path(), &bytes)
    }

    /// The render a device resolved to before, when it is still on disk.
    pub fn remembered(&self, device_id: &str) -> Option<PathBuf> {
        let name = self.known().remove(device_id)?;
        if !safe_relative(&name, false) {
            return None;
        }
        let path = self.renders().join(&name);
        let bytes = fs::read(&path).ok()?;
        (crate::remote_image::image_type(&bytes) == Some("image/png")).then_some(path)
    }
}

#[derive(Default, Deserialize, Serialize)]
struct KnownRenders {
    devices: HashMap<String, String>,
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().context("the cache path has no parent")?;
    fs::create_dir_all(dir).with_context(|| format!("could not create {}", dir.display()))?;
    let temp = path.with_extension(format!("tmp{}", std::process::id()));
    fs::write(&temp, bytes).with_context(|| format!("could not write {}", temp.display()))?;
    fs::rename(&temp, path).with_context(|| format!("could not save {}", path.display()))
}

/// What the panel shows when no render is at hand.
pub fn fallback(model: &DeviceModel, depot_kind: Option<GenericKind>) -> DeviceImage {
    DeviceImage::Generic(depot_kind.unwrap_or(model.kind))
}

// ---------------------------------------------------------------------------
// The process-wide store the panel asks, filled by one background worker.

pub fn downloads_enabled() -> bool {
    switch_on(std::env::var(DISABLE_ENV).ok().as_deref())
}

/// [`DISABLE_ENV`]'s value: on unless it says `0`, `false`, `off` or `no`.
fn switch_on(value: Option<&str>) -> bool {
    value.is_none_or(|value| {
        !matches!(value.trim().to_ascii_lowercase().as_str(), "0" | "false" | "off" | "no")
    })
}

fn base_url() -> String {
    std::env::var(BASE_ENV)
        .ok()
        .map(|base| base.trim().to_owned())
        .filter(|base| base.starts_with("https://") || base.starts_with("http://"))
        .unwrap_or_else(|| DEFAULT_BASE.to_owned())
}

fn cache_dir() -> Option<PathBuf> {
    let config = crate::config::config_path().ok()?;
    Some(config.parent()?.join("device-images"))
}

struct Job {
    key: String,
    device_id: String,
    model: DeviceModel,
}

#[derive(Default)]
struct Store {
    ready: HashMap<String, DeviceImage>,
    asked: HashSet<String>,
    failed_at: HashMap<String, SystemTime>,
    worker: Option<mpsc::Sender<Job>>,
}

static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn store() -> std::sync::MutexGuard<'static, Store> {
    STORE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Bumps whenever a picture becomes ready, so the panel knows to redraw.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// The picture for a device, right away. Logitech devices without one yet
/// get the generic icon now and their render once the background worker has
/// it; nothing here waits on the disk beyond a cached lookup, or on the
/// network.
pub fn image_for(device_id: &str, model: &DeviceModel) -> DeviceImage {
    let generic = DeviceImage::Generic(model.kind);
    if !model.logitech || cfg!(test) {
        return generic;
    }
    // A device's model can grow (its HID++ ids arrive with the first
    // probe), so a lookup is per device and model.
    let key = format!("{device_id}\u{1f}{model:?}");
    let mut store = store();
    if let Some(image) = store.ready.get(&key) {
        return image.clone();
    }
    let retry_due = store
        .failed_at
        .get(&key)
        .is_none_or(|at| at.elapsed().unwrap_or_default() >= RETRY_AFTER);
    if store.asked.contains(&key) || !retry_due {
        return generic;
    }
    store.asked.insert(key.clone());
    if store.worker.is_none() {
        store.worker = spawn_worker();
    }
    if let Some(worker) = &store.worker
        && worker
            .send(Job {
                key: key.clone(),
                device_id: device_id.to_owned(),
                model: model.clone(),
            })
            .is_err()
    {
        store.worker = None;
        store.asked.remove(&key);
    }
    generic
}

fn spawn_worker() -> Option<mpsc::Sender<Job>> {
    let dir = cache_dir()?;
    let (sender, jobs) = mpsc::channel::<Job>();
    std::thread::Builder::new()
        .name("device-images".into())
        .spawn(move || {
            let cache = Cache::new(dir, base_url(), downloads_enabled());
            for job in jobs {
                let image = work(&cache, &job);
                let mut store = store();
                store.asked.remove(&job.key);
                match image {
                    Some(image) => {
                        store.failed_at.remove(&job.key);
                        store.ready.insert(job.key, image);
                        GENERATION.fetch_add(1, Ordering::Relaxed);
                    }
                    None => {
                        store.failed_at.insert(job.key, SystemTime::now());
                    }
                }
            }
        })
        .ok()?;
    Some(sender)
}

/// One lookup: a final image, or `None` to retry later (network failure).
fn work(cache: &Cache, job: &Job) -> Option<DeviceImage> {
    match cache.resolve(&job.model, &Network) {
        Ok(Resolved::Render(path)) => {
            let _ = cache.remember(&job.device_id, &path);
            Some(DeviceImage::Render(path))
        }
        Ok(Resolved::NoRender(kind)) => Some(
            cache
                .remembered(&job.device_id)
                .map_or_else(|| fallback(&job.model, kind), DeviceImage::Render),
        ),
        Err(error) => {
            tracing::debug!(%error, device = %job.device_id, "No product picture for the device");
            // A device seen before keeps its picture offline.
            cache.remembered(&job.device_id).map(DeviceImage::Render)
        }
    }
}

#[cfg(test)]
mod tests;
