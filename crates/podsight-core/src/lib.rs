//! Kubernetes access for PodSight.
//!
//! This crate must not depend on GPUI. The UI talks to it through [`Backend`].

mod backend;
mod change;
mod content;
mod contexts;
mod details;
mod edit;
mod error;
mod events;
mod explain;
mod forward;
mod health;
mod kinds;
mod links;
mod logs;
mod manifest;
mod pods;
mod releases;
mod resource_details;
mod resources;
mod settings;
mod setup;
mod shell_path;
mod status;
mod table;
mod totals;
mod usage;
mod warnings;
mod watch;

pub use backend::{Backend, BackendTask, Cluster};
pub use change::{Action, Change, Confirmed, Subject};
pub use content::{Content, Entry, Ingress, PodFilter, Route, Service, ServicePort};
pub use contexts::is_namespace_name;
pub use contexts::{ClusterContext, Contexts};
pub use details::{
    Container, ContainerRole, ContainerState, Exit, ImageId, Limits, PodCondition, PodDetails,
};
pub use edit::{Edit, Review};
pub use error::{Error, Result};
pub use events::{PodEvent, newest_first};
pub use explain::{Explanation, explain};
pub use forward::{Forward, ForwardState, ForwardTarget};
pub use health::Health;
pub use kinds::{FoundKind, ResourceKind, ResourceRef};
pub use links::Link;
pub use logs::{LogChoice, LogLines, LogNews, LogSource, LogState, LogStream};
pub use manifest::Manifest;
pub use pods::{PodRow, age};
pub use releases::{Release, Revision};
pub use resource_details::{Condition, ResourceDetails};
pub use resources::{Cell, ResourceRow, duration};
pub use settings::{Appearance, ListSettings, Settings};
pub use setup::{Check, CheckAbout, ContainerPort, Mount, MountSource, Setup, Variable};
pub use status::Status;
pub use table::TableColumn;
pub use totals::{Totals, totals};
pub use usage::{PodUsage, Usage, quantity};
pub use watch::{PodList, PodWatch, Watch, WatchState, WatchedList};
