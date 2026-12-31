//! The icons in the app: those of gpui-kit's components, and a few more.

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString, assets, assets::icon_assets};

// gpui-kit has many more in `assets::IconName`, but only draws the ones that
// are listed here.
icon_assets!(MoreIcons, [Cable, Lock, LockOpen, SunMoon]);

/// Where the app finds its icons.
pub struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match MoreIcons.load(path)? {
            Some(icon) => Ok(Some(icon)),
            None => assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut icons = assets::Assets.list(path)?;
        icons.extend(MoreIcons.list(path)?);
        Ok(icons)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_its_own_icons_and_those_of_the_components() {
        for icon in [assets::IconName::Lock, assets::IconName::Search] {
            let found = Icons.load(&icon.path()).expect("an icon");
            assert!(found.is_some_and(|svg| !svg.is_empty()));
        }
        let all = Icons.list("icons/").expect("icons");
        assert!(all.contains(&assets::IconName::LockOpen.path()));
    }
}
