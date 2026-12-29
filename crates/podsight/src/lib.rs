//! The PodSight UI. Kubernetes access lives in `podsight-core`.

mod amount;
mod cluster_picker;
mod cluster_view;
mod event_row;
mod explanation_box;
mod item;
mod kind_groups;
mod list_view;
mod log;
mod log_view;
mod menu;
mod namespace_list;
mod namespace_picker;
mod pod_view;
mod resource_table;
mod status;
mod text;
mod workspace;
mod workspaces;
mod yaml_view;

pub use log::log_filter;
pub use menu::init;
pub use workspaces::Workspaces;
