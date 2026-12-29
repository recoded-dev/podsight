//! Kubernetes access for PodSight.
//!
//! This crate must not depend on GPUI. The UI talks to it through [`Backend`].

mod backend;
mod contexts;
mod details;
mod error;
mod events;
mod explain;
mod logs;
mod manifest;
mod pods;
mod shell_path;
mod usage;
mod watch;

pub use backend::{Backend, BackendTask, Cluster};
pub use contexts::is_namespace_name;
pub use contexts::{ClusterContext, Contexts};
pub use details::{
    Container, ContainerRole, ContainerState, Exit, Limits, PodCondition, PodDetails,
};
pub use error::{Error, Result};
pub use events::{PodEvent, newest_first};
pub use explain::{Explanation, explain};
pub use logs::{LogLines, LogNews, LogSource, LogState, LogStream};
pub use manifest::Manifest;
pub use pods::{Health, PodRow};
pub use usage::{PodUsage, Usage};
pub use watch::{PodList, PodWatch, Watch, WatchState, WatchedList};
