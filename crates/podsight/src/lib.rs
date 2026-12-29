//! The PodSight UI. Kubernetes access lives in `podsight-core`.

mod cluster_picker;
mod cluster_view;
mod menu;
mod namespace_list;
mod pod_table;
mod workspace;
mod workspaces;

pub use menu::init;
pub use workspaces::Workspaces;
