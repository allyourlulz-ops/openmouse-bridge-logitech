use std::{
    cell::RefCell,
    collections::HashMap,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

use super::*;

const INDEX_FIXTURE: &str = include_str!("../../tests/fixtures/device-images/index.json");
const BASE: &str = "https://assets.example";

/// A tiny valid PNG: the fixture render.
fn png() -> Vec<u8> {
    let mut bytes = crate::remote_image::PNG_SIGNATURE.to_vec();
    bytes.extend_from_slice(b"\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89");
    bytes
}

fn index_json() -> String {
    INDEX_FIXTURE.replace("@MX_SHA@", &sha256_hex(&png()))
}

fn index() -> Index {
    Index::parse(index_json().as_bytes()).expect("fixture index")
}

/// Answers from a map and counts the requests; anything else fails like an
/// unreachable network.
#[derive(Default)]
struct Fixtures {
    files: HashMap<String, Vec<u8>>,
    requests: RefCell<Vec<String>>,
}

impl Fixtures {
    fn online() -> Self {
        let mut files = HashMap::new();
        files.insert(format!("{BASE}/index.json"), index_json().into_bytes());
        files.insert(format!("{BASE}/v1/devices/mx_master_3s/front_core.png"), png());
        files.insert(format!("{BASE}/v1/devices/mx_master_4/front_core.png"), png());
        files.insert(format!("{BASE}/v1/devices/k380/front.png"), png());
        Self {
            files,
            ..Self::default()
        }
    }

    fn offline() -> Self {
        Self::default()
    }

    fn count(&self) -> usize {
        self.requests.borrow().len()
    }
}

impl Fetch for Fixtures {
    fn get(&self, url: &str, max_bytes: usize) -> Result<Vec<u8>> {
        self.requests.borrow_mut().push(url.to_owned());
        let bytes = self.files.get(url).cloned().context("unreachable")?;
        ensure!(bytes.len() <= max_bytes, "too big");
        Ok(bytes)
    }
}

fn temp_dir() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "omb-device-images-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn logi(ext: Option<u8>, pids: &[u16], name: Option<&str>) -> DeviceModel {
    DeviceModel {
        logitech: true,
        kind: GenericKind::Mouse,
        extended_model_id: ext,
        product_ids: pids.to_vec(),
        name: name.map(str::to_owned),
    }
}

fn depot(model: &DeviceModel) -> Option<String> {
    index().resolve(model).map(|(depot, _)| depot.to_owned())
}

// --- index lookup and model-id mapping ---------------------------------------

#[test]
fn the_index_parses_with_and_without_model_ids() {
    let index = index();
    assert_eq!(index.devices.len(), 5);
    let k380 = &index.devices["k380"];
    assert!(k380.model_ids.is_empty());
    assert_eq!(k380.model_id_candidates().collect::<Vec<_>>(), ["1b342"]);
    assert!(Index::parse(br#"{"schema_version": 2, "devices": {}}"#).is_err());
    assert!(Index::parse(b"<html>").is_err());
}

#[test]
fn ext_and_pid_form_the_strict_key() {
    // HID++ DeviceInformation: ext 2, pid b043 is "2b043".
    assert_eq!(depot(&logi(Some(2), &[0xb043], None)).as_deref(), Some("mx_master_3s"));
    // The secondary id in modelIds matches too.
    assert_eq!(depot(&logi(Some(2), &[0xb034], None)).as_deref(), Some("mx_master_3s"));
    assert_eq!(depot(&logi(Some(1), &[0xb342], None)).as_deref(), Some("k380"));
}

#[test]
fn a_bare_pid_matches_as_a_suffix_when_the_ext_byte_differs_or_is_unknown() {
    // MX Master 4 reports ext 01 but the registry says 2b042.
    assert_eq!(depot(&logi(Some(1), &[0xb042], None)).as_deref(), Some("mx_master_4"));
    // A receiver's wireless PID, no DeviceInformation.
    assert_eq!(depot(&logi(None, &[0xb034], None)).as_deref(), Some("mx_master_3s"));
    // Zero PIDs (unused transport slots) are ignored.
    assert_eq!(depot(&logi(None, &[0, 0xb342], None)).as_deref(), Some("k380"));
}

#[test]
fn the_name_is_the_last_resort_and_must_match_exactly() {
    assert_eq!(
        depot(&logi(None, &[0x4082], Some("Logitech MX Master 3S"))).as_deref(),
        Some("mx_master_3s")
    );
    assert_eq!(depot(&logi(None, &[], Some("mx master 4"))).as_deref(), Some("mx_master_4"));
    assert_eq!(depot(&logi(None, &[], Some("Logitech MX Master 3"))), None);
    assert_eq!(depot(&logi(None, &[0x4082], None)), None);
}

#[test]
fn the_front_render_prefers_the_core_schema_and_some_depots_have_none() {
    let index = index();
    assert_eq!(
        index.devices["mx_master_3s"].front_render().map(|f| f.name.as_str()),
        Some("front_core.png")
    );
    assert_eq!(
        index.devices["k380"].front_render().map(|f| f.name.as_str()),
        Some("front.png")
    );
    assert!(index.devices["unifying_receiver"].front_render().is_none());
    assert_eq!(
        index.devices["unifying_receiver"].generic_kind(),
        Some(GenericKind::Receiver)
    );
}

#[test]
fn render_urls_join_the_asset_path_and_unsafe_paths_are_refused() {
    let index = index();
    let mx = render_ref(BASE, "mx_master_3s", &index.devices["mx_master_3s"]).expect("ref");
    assert_eq!(mx.url, format!("{BASE}/v1/devices/mx_master_3s/front_core.png"));
    assert_eq!(mx.sha256.as_deref(), Some(sha256_hex(&png()).as_str()));
    assert_eq!(mx.file_name, format!("{}.png", sha256_hex(&png())));
    // No usable hash: named by depot, checked only for being a PNG.
    let k380 = render_ref(BASE, "k380", &index.devices["k380"]).expect("ref");
    assert_eq!(k380.sha256, None);
    assert_eq!(k380.file_name, "k380-front.png");
    assert!(render_ref(BASE, "evil", &index.devices["evil"]).is_none());
    assert!(render_ref(BASE, "../x", &index.devices["k380"]).is_none());
}

#[test]
fn generic_kinds_follow_the_name() {
    assert_eq!(GenericKind::from_name("Logitech MX Keys S"), GenericKind::Keyboard);
    assert_eq!(GenericKind::from_name("G915 Wireless Keyboard"), GenericKind::Keyboard);
    assert_eq!(GenericKind::from_name("PRO X Wireless Headset"), GenericKind::Headset);
    assert_eq!(GenericKind::from_name("Unifying Receiver"), GenericKind::Receiver);
    assert_eq!(GenericKind::from_name("Razer Viper V3 Pro"), GenericKind::Mouse);
}

// --- cache hit, miss and fallback ---------------------------------------------

#[test]
fn a_miss_downloads_then_a_hit_reads_the_disk_only() {
    let dir = temp_dir();
    let cache = Cache::new(dir.clone(), BASE.into(), true);
    let net = Fixtures::online();
    let model = logi(Some(2), &[0xb043], None);
    let Resolved::Render(path) = cache.resolve(&model, &net).expect("resolve") else {
        panic!("expected a render");
    };
    assert_eq!(fs::read(&path).expect("cached"), png());
    assert!(path.starts_with(dir.join("renders")));
    assert_eq!(net.count(), 2, "index + render");
    // Second time: index fresh on disk, render matches its hash.
    let again = cache.resolve(&model, &net).expect("resolve");
    assert_eq!(again, Resolved::Render(path));
    assert_eq!(net.count(), 2, "nothing fetched on a hit");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_cache_works_offline() {
    let dir = temp_dir();
    let model = logi(None, &[0xb342], None);
    let first = Cache::new(dir.clone(), BASE.into(), true)
        .resolve(&model, &Fixtures::online())
        .expect("online");
    // Index made stale: the refetch fails, the cached copy is used.
    let index = dir.join("index.json");
    let old = SystemTime::now() - Duration::from_secs(30 * 24 * 3600);
    fs::File::options()
        .write(true)
        .open(&index)
        .and_then(|file| file.set_modified(old))
        .expect("age the index");
    let offline = Fixtures::offline();
    let cache = Cache::new(dir.clone(), BASE.into(), true);
    assert_eq!(cache.resolve(&model, &offline).expect("offline"), first);
    assert_eq!(offline.count(), 1, "one failed index refresh, no render fetch");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_corrupt_render_is_dropped_and_fetched_again() {
    let dir = temp_dir();
    let cache = Cache::new(dir.clone(), BASE.into(), true);
    let net = Fixtures::online();
    let model = logi(Some(2), &[0xb043], None);
    let Resolved::Render(path) = cache.resolve(&model, &net).expect("resolve") else {
        panic!("expected a render");
    };
    let mut bad = png();
    bad.push(0);
    fs::write(&path, bad).expect("corrupt");
    cache.resolve(&model, &net).expect("resolve");
    assert_eq!(fs::read(&path).expect("refetched"), png());
    assert_eq!(net.count(), 3);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_render_that_fails_its_checksum_is_not_kept() {
    let dir = temp_dir();
    let cache = Cache::new(dir.clone(), BASE.into(), true);
    let mut net = Fixtures::online();
    let mut tampered = png();
    tampered.extend_from_slice(b"tampered");
    net.files
        .insert(format!("{BASE}/v1/devices/mx_master_3s/front_core.png"), tampered);
    let error = cache
        .resolve(&logi(Some(2), &[0xb043], None), &net)
        .expect_err("checksum");
    assert!(error.to_string().contains("checksum"), "{error}");
    assert!(fs::read_dir(dir.join("renders")).map_or(true, |mut d| d.next().is_none()));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn unknown_devices_and_depots_without_a_render_fall_back_to_a_generic_icon() {
    let dir = temp_dir();
    let cache = Cache::new(dir.clone(), BASE.into(), true);
    let net = Fixtures::online();
    let legacy = logi(None, &[0x1028], Some("Logitech M570"));
    assert_eq!(cache.resolve(&legacy, &net).expect("resolve"), Resolved::NoRender(None));
    assert_eq!(fallback(&legacy, None), DeviceImage::Generic(GenericKind::Mouse));
    let receiver = logi(None, &[0xc52b], None);
    assert_eq!(
        cache.resolve(&receiver, &net).expect("resolve"),
        Resolved::NoRender(Some(GenericKind::Receiver))
    );
    assert_eq!(
        fallback(&receiver, Some(GenericKind::Receiver)),
        DeviceImage::Generic(GenericKind::Receiver)
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn no_network_and_no_cache_is_an_error_the_caller_turns_into_the_icon() {
    let dir = temp_dir();
    let cache = Cache::new(dir.clone(), BASE.into(), true);
    assert!(cache.resolve(&logi(Some(2), &[0xb043], None), &Fixtures::offline()).is_err());
    let job = Job {
        key: "k".into(),
        device_id: "Logitech:ABC".into(),
        model: logi(Some(2), &[0xb043], None),
    };
    // `work` with the real network is not run here; the fallback path is
    // the remembered render, and there is none.
    assert_eq!(cache.remembered(&job.device_id), None);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn downloads_off_uses_only_what_is_on_disk() {
    let dir = temp_dir();
    let model = logi(Some(2), &[0xb043], None);
    let off = Fixtures::online();
    assert!(
        Cache::new(dir.clone(), BASE.into(), false)
            .resolve(&model, &off)
            .is_err()
    );
    assert_eq!(off.count(), 0, "nothing fetched with downloads off");
    let first = Cache::new(dir.clone(), BASE.into(), true)
        .resolve(&model, &Fixtures::online())
        .expect("online");
    let off = Fixtures::online();
    assert_eq!(
        Cache::new(dir.clone(), BASE.into(), false)
            .resolve(&model, &off)
            .expect("from disk"),
        first
    );
    assert_eq!(off.count(), 0);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_device_remembers_its_render_for_when_it_is_unplugged() {
    let dir = temp_dir();
    let cache = Cache::new(dir.clone(), BASE.into(), true);
    let Resolved::Render(path) = cache
        .resolve(&logi(Some(2), &[0xb043], None), &Fixtures::online())
        .expect("resolve")
    else {
        panic!("expected a render");
    };
    cache.remember("Logitech:2B0C1A", &path).expect("remember");
    assert_eq!(cache.remembered("Logitech:2B0C1A"), Some(path.clone()));
    assert_eq!(cache.remembered("Logitech:other"), None);
    // A tampered entry cannot point outside the cache.
    fs::write(
        dir.join("devices.json"),
        br#"{"devices": {"x": "../index.json"}}"#,
    )
    .expect("write");
    assert_eq!(cache.remembered("x"), None);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn oversized_downloads_are_refused() {
    let dir = temp_dir();
    let cache = Cache::new(dir.clone(), BASE.into(), true);
    let mut net = Fixtures::online();
    net.files.insert(
        format!("{BASE}/index.json"),
        vec![b' '; MAX_INDEX_BYTES + 1],
    );
    assert!(cache.index(&net).is_err());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn the_switch_turns_downloads_off() {
    for (value, on) in [
        (None, true),
        (Some("0"), false),
        (Some("off"), false),
        (Some(" No "), false),
        (Some("false"), false),
        (Some("1"), true),
        (Some("on"), true),
    ] {
        assert_eq!(switch_on(value), on, "{value:?}");
    }
    // Under test the store never starts a worker.
    let model = logi(Some(2), &[0xb043], None);
    assert_eq!(image_for("Logitech:X", &model), DeviceImage::Generic(GenericKind::Mouse));
}
