use std::{collections::HashMap, rc::Rc};

use gpui_kit::{
    Action, App, AppContext, Context, Entity, FocusHandle, IntoElement, KeyBinding, ParentElement,
    Render, Role, SharedString, Styled, Subscription, Window, actions,
    component::{
        ActiveTheme, Icon, IconName, Placement, Selectable, StyledExt, TitleBar,
        badge::Badge,
        button::{Button, ButtonVariants},
        menu::{ContextMenuExt, PopupMenuItem},
    },
    div,
    prelude::*,
    rems,
};
use podsight_core::{Backend, Contexts, Result};

use crate::workspace::Workspace;

actions!(podsight, [NewWorkspace, CloseWorkspace]);

/// Shows the workspace at this place in the strip, counting from zero.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = podsight, no_json)]
struct ShowWorkspace(usize);

/// Sets up the keyboard shortcuts.
pub fn init(cx: &mut App) {
    let mut bind = |key: &str, action: Box<dyn Action>| {
        // `secondary` is ⌘ on macOS and Ctrl elsewhere.
        let keys = format!("secondary-{key}");
        let binding = KeyBinding::load(&keys, action, None, false, None, cx);
        cx.bind_keys([binding.expect("a valid shortcut")]);
    };
    bind("t", Box::new(NewWorkspace));
    bind("w", Box::new(CloseWorkspace));
    for number in 1..=9 {
        bind(&number.to_string(), Box::new(ShowWorkspace(number - 1)));
    }
}

/// The whole window: a strip with the open workspaces, and the one in front.
/// The others keep their connection, so they stay current.
pub struct Workspaces {
    backend: Rc<Backend>,
    contexts: Rc<Result<Contexts>>,
    /// Never empty.
    open: Vec<OpenWorkspace>,
    current: usize,
    next_id: usize,
    /// Shortcuts only work while something in the window has the focus. This
    /// gets it when the user clicks next to everything else.
    focus: FocusHandle,
}

struct OpenWorkspace {
    /// Stays the same when workspaces before it are closed.
    id: usize,
    view: Entity<Workspace>,
    _changed: Subscription,
}

impl Workspaces {
    pub fn new(
        backend: Backend,
        contexts: Result<Contexts>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            backend: Rc::new(backend),
            contexts: Rc::new(contexts),
            open: Vec::new(),
            current: 0,
            next_id: 0,
            focus: cx.focus_handle(),
        };
        this.add(window, cx);
        this
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (backend, contexts) = (self.backend.clone(), self.contexts.clone());
        let view = cx.new(|cx| Workspace::new(backend, contexts, window, cx));
        self.open.push(OpenWorkspace {
            id: self.next_id,
            _changed: cx.observe_in(&view, window, |this, _, window, cx| {
                this.update_title(window, cx);
                cx.notify();
            }),
            view,
        });
        self.next_id += 1;
        self.show(self.open.len() - 1, window, cx);
    }

    fn show(&mut self, place: usize, window: &mut Window, cx: &mut Context<Self>) {
        if place >= self.open.len() {
            return;
        }
        self.current = place;
        for (index, workspace) in self.open.iter().enumerate() {
            workspace.view.update(cx, |view, cx| {
                view.set_in_front(index == place, window, cx);
            });
        }
        self.update_title(window, cx);
        cx.notify();
    }

    fn close(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = self.open.iter().position(|workspace| workspace.id == id) else {
            return;
        };
        self.open.remove(place);
        if self.open.is_empty() {
            self.add(window, cx);
            return;
        }
        // Closing the one in front shows the next, or the last one.
        let current = if place < self.current {
            self.current - 1
        } else {
            self.current
        };
        self.show(current.min(self.open.len() - 1), window, cx);
    }

    fn update_title(&self, window: &mut Window, cx: &mut Context<Self>) {
        let current = &self.open[self.current].view;
        window.set_window_title(&match current.read(cx).cluster_name(cx) {
            Some(name) => format!("{name} – PodSight"),
            None => "PodSight".to_owned(),
        });
    }

    fn strip(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let names = self.open.iter();
        let names: Vec<_> = names
            .map(|workspace| workspace.view.read(cx).cluster_name(cx))
            .collect();
        let tiles = self.open.iter().zip(tile_names(&names)).enumerate();
        let tiles: Vec<_> = tiles
            .map(|(place, (workspace, name))| {
                self.tile(place, workspace, name, cx).into_any_element()
            })
            .collect();

        div()
            .id("workspaces")
            .v_flex()
            .flex_shrink_0()
            .w(rems(3.5))
            .h_full()
            .items_center()
            .gap_3()
            .py_3()
            .overflow_y_scroll()
            .bg(cx.theme().muted)
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .id("workspace-tiles")
                    .role(Role::TabList)
                    .aria_label("Workspaces")
                    .v_flex()
                    .flex_shrink_0()
                    .gap_3()
                    .children(tiles),
            )
            .child(
                Button::new("new-workspace")
                    .outline()
                    .flex_shrink_0()
                    .size_9()
                    .icon(IconName::Plus)
                    .accessibility_label("New workspace")
                    .tooltip_with_action("New workspace", &NewWorkspace, None)
                    .tooltip_placement(Placement::Right)
                    .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
            )
    }

    fn tile(
        &self,
        place: usize,
        workspace: &OpenWorkspace,
        name: Option<SharedString>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = workspace.id;
        let is_in_front = place == self.current;
        let view = workspace.view.read(cx);
        let summary = view.summary(cx);
        let mut label = match view.cluster_name(cx) {
            Some(name) => name.to_string(),
            None => "Choose a cluster".to_owned(),
        };
        label += &match summary.needs_attention {
            _ if summary.is_stopped => ", not updating".to_owned(),
            0 => String::new(),
            1 => ", 1 needs attention".to_owned(),
            count => format!(", {count} need attention"),
        };

        let button = Button::new(("workspace", id))
            .size_9()
            .map(|button| match name {
                Some(name) => button.child(div().text_xs().font_semibold().child(name)),
                None => button.icon(IconName::Network),
            })
            .when(is_in_front, |button| button.primary())
            .selected(is_in_front)
            .role(Role::Tab)
            .aria_selected(is_in_front)
            .accessibility_label(label.clone())
            .tooltip(label)
            .tooltip_placement(Placement::Right)
            .on_click(cx.listener(move |this, _, window, cx| this.show(place, window, cx)));
        // The one in front already shows its problems.
        let tile = if is_in_front {
            button.into_any_element()
        } else if summary.is_stopped {
            Badge::new()
                .icon(Icon::new(IconName::TriangleAlert))
                .child(button)
                .into_any_element()
        } else {
            Badge::new()
                .count(summary.needs_attention)
                .max(99)
                .child(button)
                .into_any_element()
        };
        let this = cx.weak_entity();
        div()
            .id(("workspace-tile", id))
            .child(tile)
            .context_menu(move |menu, _, _| {
                let this = this.clone();
                menu.item(
                    PopupMenuItem::new("Close workspace").on_click(move |_, window, cx| {
                        this.update(cx, |this, cx| this.close(id, window, cx)).ok();
                    }),
                )
            })
    }
}

impl Render for Workspaces {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NewWorkspace, window, cx| this.add(window, cx)))
            .on_action(cx.listener(|this, _: &CloseWorkspace, window, cx| {
                this.close(this.open[this.current].id, window, cx);
            }))
            .on_action(cx.listener(|this, ShowWorkspace(place), window, cx| {
                this.show(*place, window, cx);
            }))
            .v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                TitleBar::new().child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("PodSight"),
                ),
            )
            .child(
                div()
                    .h_flex()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .child(self.strip(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.open[self.current].view.clone()),
                    ),
            )
    }
}

/// What to write on each tile. Clusters with the same initials get a number.
fn tile_names(clusters: &[Option<SharedString>]) -> Vec<Option<SharedString>> {
    let mut used = HashMap::new();
    let names = clusters.iter().map(|cluster| {
        let initials = initials(cluster.as_ref()?);
        let count = used.entry(initials.clone()).or_insert(0);
        *count += 1;
        Some(match *count {
            1 => initials.into(),
            count => format!("{initials}{count}").into(),
        })
    });
    names.collect()
}

/// Two letters for a cluster: `kind-dev` becomes `KD`.
fn initials(cluster: &str) -> String {
    // EKS and OpenShift put the name after a slash, GKE after underscores and
    // kubeadm after an @.
    let name = cluster.rsplit(['/', '@']).next().unwrap_or(cluster);
    let name = match name.strip_prefix("gke_") {
        Some(name) => name.rsplit('_').next().unwrap_or(name),
        None => name,
    };
    let mut words = name
        .split(|letter: char| !letter.is_alphanumeric())
        .filter(|word| !word.is_empty());
    let letters: String = match (words.next(), words.next_back()) {
        (Some(first), Some(last)) => first.chars().take(1).chain(last.chars().take(1)).collect(),
        (Some(only), None) => only.chars().take(2).collect(),
        _ => "?".to_owned(),
    };
    letters.to_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clusters_are_shortened_to_initials() {
        assert_eq!(initials("kind-dev"), "KD");
        assert_eq!(initials("shop-eu-staging"), "SS");
        assert_eq!(initials("minikube"), "MI");
        assert_eq!(
            initials("arn:aws:eks:eu-west-1:123:cluster/shop-prod"),
            "SP"
        );
        assert_eq!(initials("gke_company_europe-west1-b_blog"), "BL");
        assert_eq!(initials("kubernetes-admin@home"), "HO");
        assert_eq!(initials("--"), "?");
    }

    #[test]
    fn clusters_with_the_same_initials_get_a_number() {
        let clusters = [
            Some("shop-staging"),
            None,
            Some("site-staging"),
            Some("dev"),
        ];
        let names = tile_names(&clusters.map(|name| name.map(SharedString::from)));
        let names: Vec<_> = names.iter().map(|name| name.as_deref()).collect();
        assert_eq!(names, [Some("SS"), None, Some("SS2"), Some("DE")]);
    }
}
