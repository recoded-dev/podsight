//! What the user can do with a resource, as items of a menu.

use std::rc::Rc;

use gpui_kit::{
    App, Entity, Window, assets,
    component::menu::{PopupMenu, PopupMenuItem},
    prelude::*,
};
use podsight_core::{Action, Backend, Cluster, ResourceRef};

use crate::{
    confirm::{Confirmation, allow_changes},
    kinds::Kinds,
    text::upper,
};

/// Everything it takes to change something in a cluster.
#[derive(Clone)]
pub struct Actions {
    pub backend: Rc<Backend>,
    pub cluster: Cluster,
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
    /// the user can find out what is possible, below a way to allow it. `edit`
    /// goes to where the user can do that.
    pub fn menu(
        &self,
        about: &ResourceRef,
        edit: impl Fn(&mut Window, &mut App) + 'static,
        mut menu: PopupMenu,
        cx: &App,
    ) -> PopupMenu {
        let edit = Rc::new(edit);
        let actions = self.of(about, cx);
        let is_read_only = self.cluster.is_read_only();
        if is_read_only && !actions.is_empty() {
            let cluster = self.cluster.clone();
            let allow = PopupMenuItem::new("Allow changes…")
                .icon(assets::IconName::Lock)
                .on_click(move |_, window, cx| {
                    let cluster = cluster.clone();
                    after_menu(window, cx, move |window, cx| {
                        allow_changes(&cluster, |_, _| {}, window, cx);
                    });
                });
            menu = menu
                .label("This cluster is read-only")
                .item(allow)
                .separator();
        }
        for action in actions {
            let (this, about, edit) = (self.clone(), about.clone(), edit.clone());
            // The dots say that it asks something first.
            let name = match action {
                Action::Edit => "Edit YAML".to_owned(),
                action => format!("{}…", upper(action.verb())),
            };
            let item = PopupMenuItem::new(name)
                .disabled(is_read_only)
                .when(action == Action::Delete, PopupMenuItem::danger)
                .on_click(move |_, window, cx| {
                    let (backend, cluster) = (this.backend.clone(), this.cluster.clone());
                    let (about, edit) = (about.clone(), edit.clone());
                    after_menu(window, cx, move |window, cx| {
                        if action == Action::Edit {
                            edit(window, cx);
                        } else {
                            Confirmation::open(backend, cluster, about, action, window, cx);
                        }
                    });
                });
            menu = menu.item(item);
        }
        menu
    }
}

/// Dialogs give the focus back to what had it before, so they have to wait until
/// the menu is gone. It first hears that it was used after this, so waiting once
/// is too early.
fn after_menu(window: &Window, cx: &mut App, then: impl FnOnce(&mut Window, &mut App) + 'static) {
    window.defer(cx, |window, cx| window.defer(cx, then));
}
