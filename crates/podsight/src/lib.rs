//! The PodSight UI. Kubernetes access lives in `podsight-core`.

mod about;
mod actions;
mod amount;
mod appearance;
mod cluster_picker;
mod cluster_view;
mod confirm;
mod container_view;
mod content_view;
mod details_pane;
mod details_view;
mod event_row;
mod explanation_box;
mod forwards;
mod icons;
mod item;
mod kind_groups;
mod kinds;
mod known_clusters;
mod link;
mod list_view;
mod log;
mod log_view;
mod menu;
mod namespace_list;
mod namespace_picker;
mod overview;
mod palette;
mod pod_overview;
mod preferences;
mod read_only;
mod release_view;
mod resource_overview;
mod resource_table;
mod shared;
mod status;
mod text;
mod workspace;
mod workspaces;
mod yaml_view;

pub use icons::Icons;
pub use log::log_filter;
pub use preferences::{load_settings, settings_file};
pub use workspaces::Workspaces;

/// The packages in `script` name it too, for the icon and to group the windows.
pub const APP_ID: &str = "app.podsight.desktop";

/// Call this once, after `gpui_kit::init`.
pub fn init(cx: &mut gpui_kit::App) {
    cx.set_app_identity(APP_ID, "PodSight");
    appearance::init(cx);
    menu::init(cx);
}
