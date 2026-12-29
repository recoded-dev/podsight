//! Kubernetes access for PodSight.
//!
//! This crate must not depend on GPUI. The UI talks to it through [`Backend`].

mod backend;
mod contexts;
mod error;
#[cfg_attr(not(test), expect(dead_code, reason = "the pod watch will use it"))]
mod pods;
mod shell_path;

pub use backend::{Backend, BackendTask};
pub use contexts::{ClusterContext, Contexts};
pub use error::{Error, Result};
pub use pods::PodRow;
