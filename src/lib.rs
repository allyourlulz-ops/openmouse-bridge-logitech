pub mod api;
pub mod applications;
pub mod buttons;
pub mod changelog;
pub mod config;
pub mod device_images;
pub mod devices;
pub mod drivers;
pub mod games;
mod hid;
pub mod hid_access;
#[cfg(target_os = "linux")]
pub mod kwin_focus;
pub mod local_targets;
pub mod platform;
pub mod remote_image;
pub mod service;
pub mod updater;

pub const BRIDGE_PORT: u16 = 17_846;
pub const BRIDGE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The upstream release this build is based on: the version without its
/// pre-release tag. This build adds the native Logitech driver as
/// `<upstream>-logi.N`, so the update feed is compared against the upstream
/// version (an equal upstream release is not an update), and an update is
/// only ever offered, never installed unattended: installing an upstream
/// release replaces this build and its Logitech driver.
pub fn upstream_base_version() -> String {
    match semver::Version::parse(BRIDGE_VERSION) {
        Ok(mut version) => {
            version.pre = semver::Prerelease::EMPTY;
            version.to_string()
        }
        Err(_) => BRIDGE_VERSION.to_owned(),
    }
}

/// Whether this is the Logitech build (see [`upstream_base_version`]).
pub fn logitech_build() -> bool {
    BRIDGE_VERSION.contains("-logi")
}
