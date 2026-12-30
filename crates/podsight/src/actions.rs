//! What the user can do with a resource, as items of a menu.

use std::rc::Rc;

use gpui_kit::{
    App, Entity,
    component::menu::{PopupMenu, PopupMenuItem},
    prelude::*,
};
use podsight_core::{Action, Backend, Cluster, ResourceRef};

use crate::{confirm::Confirmation, kinds::Kinds, text::upper};

/// Everything it takes to change something in a cluster.
#[derive(Clone)]
pub struct Actions {
    backend: Rc<Backend>,
    cluster: Cluster,
    kinds: Entity<Kinds>,
}

impl Actions {
    pub fn new(backend: Rc<Backend>, cluster: Cluster, kinds: Entity<Kinds>) -> Self {
        Self {
            backend,
            cluster,
            kinds,
        }
    }

    /// What there is to do with a resource. Nothing until the cluster has said
    /// what it can do.
    pub fn of(&self, about: &ResourceRef, cx: &App) -> Vec<Action> {
        self.kinds.read(cx).actions(&about.kind).to_vec()
    }

    /// Adds them to a menu. In a read-only cluster they are there too, so that
    /// the user can find out what is possible and how to allow it.
    pub fn menu(&self, about: &ResourceRef, mut menu: PopupMenu, cx: &App) -> PopupMenu {
        let actions = self.of(about, cx);
        let is_read_only = self.cluster.is_read_only();
        if is_read_only && !actions.is_empty() {
            menu = menu.label("Read-only: the lock on the left allows changes");
        }
        for action in actions {
            let (this, about) = (self.clone(), about.clone());
            // The dots say that it asks something first.
            let item = PopupMenuItem::new(format!("{}…", upper(action.verb())))
                .disabled(is_read_only)
                .when(action == Action::Delete, PopupMenuItem::danger)
                .on_click(move |_, window, cx| {
                    let (backend, cluster) = (this.backend.clone(), this.cluster.clone());
                    let about = about.clone();
                    // The dialog gives the focus back to what had it before, so
                    // wait until the menu is gone. It first hears that it was
                    // used after this, so once is too early.
                    window.defer(cx, move |window, cx| {
                        window.defer(cx, move |window, cx| {
                            Confirmation::open(backend, cluster, about, action, window, cx);
                        });
                    });
                });
            menu = menu.item(item);
        }
        menu
    }
}
