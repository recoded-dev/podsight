use std::rc::Rc;

use gpui_kit::{AppContext, Context, Entity};
use podsight_core::{Backend, Cluster};

use crate::{forwards::Forwards, kinds::Kinds};

/// A connected cluster, and what all views of it share.
#[derive(Clone)]
pub struct Shared {
    pub backend: Rc<Backend>,
    pub cluster: Cluster,
    /// To know where links lead.
    pub kinds: Entity<Kinds>,
    pub forwards: Entity<Forwards>,
}

impl Shared {
    pub fn new<T>(backend: Rc<Backend>, cluster: Cluster, cx: &mut Context<T>) -> Self {
        Self {
            kinds: cx.new(|cx| Kinds::new(backend.clone(), cluster.clone(), cx)),
            forwards: cx.new(|_| Forwards::new(backend.clone(), cluster.clone())),
            backend,
            cluster,
        }
    }
}
