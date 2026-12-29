//! The PodSight UI. Kubernetes access lives in `podsight-core`.

mod amount;
mod cluster_picker;
mod cluster_view;
mod event_row;
mod explanation_box;
mod log_view;
mod menu;
mod namespace_list;
mod pod_table;
mod pod_view;
mod status;
mod text;
mod workspace;
mod workspaces;
mod yaml_view;

pub use menu::init;
pub use workspaces::Workspaces;
