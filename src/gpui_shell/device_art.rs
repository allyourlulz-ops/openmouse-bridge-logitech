//! The picture in each device row: the product render when the background
//! lookup has one on disk (see `openmouse_bridge::device_images`), else a
//! generic icon drawn in the panel's muted colour.

use std::borrow::Cow;

use anyhow::Result;
use gpui_kit::*;
use openmouse_bridge::device_images::{self, DeviceImage, DeviceModel, GenericKind};

/// The square every device picture sits in, in logical points.
pub const ART_SIZE: f32 = 36.0;
const ICON_SIZE: f32 = 20.0;

const ICONS: [(&str, &[u8]); 4] = [
    (
        "device-icons/mouse.svg",
        include_bytes!("../../assets/device-icons/mouse.svg"),
    ),
    (
        "device-icons/keyboard.svg",
        include_bytes!("../../assets/device-icons/keyboard.svg"),
    ),
    (
        "device-icons/receiver.svg",
        include_bytes!("../../assets/device-icons/receiver.svg"),
    ),
    (
        "device-icons/headset.svg",
        include_bytes!("../../assets/device-icons/headset.svg"),
    ),
];

/// The asset path of a generic icon.
pub fn icon_path(kind: GenericKind) -> &'static str {
    match kind {
        GenericKind::Mouse => ICONS[0].0,
        GenericKind::Keyboard => ICONS[1].0,
        GenericKind::Receiver => ICONS[2].0,
        GenericKind::Headset => ICONS[3].0,
    }
}

/// gpui-kit's icons plus Bridge's generic device icons.
pub struct BridgeAssets;

impl AssetSource for BridgeAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = ICONS.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(*bytes)));
        }
        assets::AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut names = assets::AllAssets.list(path)?;
        names.extend(
            ICONS
                .iter()
                .filter(|(name, _)| name.starts_with(path))
                .map(|(name, _)| SharedString::from(*name)),
        );
        Ok(names)
    }
}

/// The picture for one device row.
pub fn device_art(device_id: &str, model: &DeviceModel, muted: Hsla, fill: Hsla) -> Div {
    let frame = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(ART_SIZE))
        .rounded_md();
    match device_images::image_for(device_id, model) {
        // Transparent PNG, scaled down to fit with its aspect kept.
        DeviceImage::Render(path) => frame.child(
            img(path)
                .size(px(ART_SIZE))
                .object_fit(ObjectFit::Contain),
        ),
        DeviceImage::Generic(kind) => frame.bg(fill).child(
            svg()
                .path(icon_path(kind))
                .size(px(ICON_SIZE))
                .text_color(muted),
        ),
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's glob brings its own `test` attribute.
    use super::{BridgeAssets, icon_path};
    use gpui_kit::AssetSource as _;
    use openmouse_bridge::device_images::{self, DeviceImage, DeviceModel, GenericKind};

    #[test]
    fn every_generic_kind_has_an_icon_the_asset_source_serves() {
        for kind in [
            GenericKind::Mouse,
            GenericKind::Keyboard,
            GenericKind::Receiver,
            GenericKind::Headset,
        ] {
            let bytes = BridgeAssets
                .load(icon_path(kind))
                .expect("load")
                .expect("an icon");
            let text = std::str::from_utf8(&bytes).expect("utf-8 svg");
            assert!(text.starts_with("<svg"), "{kind:?}");
            assert!(text.contains("currentColor"), "{kind:?} takes the panel colour");
        }
        assert!(
            BridgeAssets
                .list("device-icons/")
                .expect("list")
                .iter()
                .any(|name| name.as_ref() == "device-icons/headset.svg")
        );
    }

    #[test]
    fn devices_without_a_logitech_model_get_their_generic_icon() {
        let model = DeviceModel {
            logitech: false,
            kind: GenericKind::Keyboard,
            ..DeviceModel::default()
        };
        assert_eq!(
            device_images::image_for("Razer:1532:00b7", &model),
            DeviceImage::Generic(GenericKind::Keyboard)
        );
    }
}
