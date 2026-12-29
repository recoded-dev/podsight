//! The PodSight UI. Kubernetes access lives in `podsight-core`.

mod cluster_picker;
mod cluster_view;
mod namespace_list;
mod pod_table;
mod workspace;
mod workspaces;

pub use workspaces::{Workspaces, init};
