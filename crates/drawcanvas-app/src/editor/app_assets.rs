//! App-only static assets for the original Lucide glyphs that Ely's pinned
//! `IconName` set does not provide under the same name.
//!
//! Ely's own asset source is tried first (`ely_core::Assets::before`), so this
//! source only ever answers the `app-icons/` paths below. The SVGs are copied
//! from the locked React dependency (lucide-react) together with its ISC
//! license; nothing is downloaded and no dependency is added.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let bytes: &'static [u8] = match path {
            "app-icons/boxes.svg" => include_bytes!("../../assets/icons/boxes.svg"),
            "app-icons/images.svg" => include_bytes!("../../assets/icons/images.svg"),
            "app-icons/folder-kanban.svg" => include_bytes!("../../assets/icons/folder-kanban.svg"),
            "app-icons/settings-2.svg" => include_bytes!("../../assets/icons/settings-2.svg"),
            "app-icons/clock-3.svg" => include_bytes!("../../assets/icons/clock-3.svg"),
            "app-icons/layers.svg" => include_bytes!("../../assets/icons/layers.svg"),
            "app-icons/clapperboard.svg" => {
                include_bytes!("../../assets/icons/clapperboard.svg")
            }
            _ => return Ok(None),
        };
        Ok(Some(Cow::Borrowed(bytes)))
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}
