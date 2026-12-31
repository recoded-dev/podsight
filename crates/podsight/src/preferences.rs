//! Remembers how PodSight and its lists look, also after a restart.

use std::path::PathBuf;

use gpui_kit::{App, Global, Task};
use podsight_core::{Appearance, ListSettings, ResourceKind, Settings};

/// Shared by all windows, workspaces and clusters.
#[derive(Default)]
struct Preferences {
    settings: Settings,
    /// Without one, they are only remembered until PodSight quits.
    file: Option<PathBuf>,
    /// Writing in the background, one after the other.
    saving: Option<Task<()>>,
}

impl Global for Preferences {}

/// Call this once, before a window opens.
pub fn load_settings(file: Option<PathBuf>, cx: &mut App) {
    let loaded = file.as_deref().map(Settings::load);
    let settings = match loaded {
        Some(Ok(settings)) => settings,
        Some(Err(error)) => {
            tracing::warn!("the settings could not be read: {error}");
            Settings::default()
        }
        None => Settings::default(),
    };
    cx.set_global(Preferences {
        settings,
        file,
        saving: None,
    });
    cx.on_app_quit(|cx| {
        let saving = cx.default_global::<Preferences>().saving.take();
        async move {
            if let Some(saving) = saving {
                saving.await;
            }
        }
    })
    .detach();
}

/// Where the settings are, if the system has a folder for them.
pub fn settings_file() -> Option<PathBuf> {
    let folder = if cfg!(target_os = "linux") {
        "podsight"
    } else {
        "PodSight"
    };
    Some(dirs::config_dir()?.join(folder).join("settings.json"))
}

pub fn appearance(cx: &mut App) -> Appearance {
    cx.default_global::<Preferences>().settings.appearance
}

pub fn remember_appearance(appearance: Appearance, cx: &mut App) {
    let settings = &mut cx.default_global::<Preferences>().settings;
    if settings.appearance != appearance {
        settings.appearance = appearance;
        save(cx);
    }
}

pub fn list_settings(kind: &ResourceKind, cx: &mut App) -> ListSettings {
    let lists = &cx.default_global::<Preferences>().settings.lists;
    lists.get(&kind.key()).cloned().unwrap_or_default()
}

/// Changes one part, because the list of another cluster may have changed
/// another part since.
pub fn remember_list(kind: &ResourceKind, cx: &mut App, change: impl FnOnce(&mut ListSettings)) {
    let preferences = cx.default_global::<Preferences>();
    let list = preferences.settings.lists.entry(kind.key()).or_default();
    let before = list.clone();
    change(list);
    if *list != before {
        save(cx);
    }
}

fn save(cx: &mut App) {
    let background = cx.background_executor().clone();
    let preferences = cx.default_global::<Preferences>();
    if let Some(file) = preferences.file.clone() {
        let settings = preferences.settings.clone();
        let before = preferences.saving.take();
        preferences.saving = Some(background.spawn(async move {
            if let Some(before) = before {
                before.await;
            }
            if let Err(error) = settings.save(&file) {
                tracing::warn!("the settings could not be saved: {error}");
            }
        }));
    }
}
