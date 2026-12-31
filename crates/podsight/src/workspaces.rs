use std::{collections::HashMap, rc::Rc, time::Duration};

use gpui_kit::{
    Action, App, AppContext, Context, Entity, FocusHandle, IntoElement, ModifiersChangedEvent,
    ParentElement, Render, Role, SharedString, Styled, Subscription, Task, Window, actions,
    base::TestSupportExt,
    component::{
        ActiveTheme, Icon, IconName, Placement, Selectable, Sizable, StyledExt, TitleBar,
        WindowExt,
        badge::Badge,
        button::{Button, ButtonVariants},
        menu::{ContextMenuExt, PopupMenuItem},
    },
    div,
    prelude::*,
    rems,
};
use podsight_core::{Backend, Contexts, Result};

use crate::{
    appearance,
    confirm::discard_edits,
    known_clusters::Kubeconfig,
    menu::{Quit, bind, bind_in},
    palette::{Choice, Chosen, OpenPalette, Palette, Place},
    workspace::Workspace,
};

actions!(podsight, [NewWorkspace, Close]);

/// Shows the workspace at this place in the strip, counting from zero.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = podsight, no_json)]
struct ShowWorkspace(usize);

pub fn bind_keys(cx: &mut App) {
    bind(cx, "secondary-t", NewWorkspace);
    bind(cx, "secondary-w", Close);
    bind(cx, "secondary-p", OpenPalette);
    // On Linux and Windows, a text field uses it to go to the line above.
    bind_in(cx, Some("Input"), "secondary-p", OpenPalette);
    for number in 1..=NUMBERED {
        bind(
            cx,
            &format!("secondary-{number}"),
            ShowWorkspace(number - 1),
        );
    }
}

/// How many workspaces have a shortcut.
const NUMBERED: usize = 9;

/// How long ⌘ is held before the numbers appear. Without a delay, they would
/// flash with every other shortcut.
const HOLD: Duration = Duration::from_millis(300);

/// The whole window: a strip with the open workspaces, and the one in front.
/// The others keep their connection, so they stay current.
pub struct Workspaces {
    backend: Rc<Backend>,
    kubeconfig: Entity<Kubeconfig>,
    /// Never empty.
    open: Vec<OpenWorkspace>,
    current: usize,
    next_id: usize,
    /// Shows which number brings each workspace to the front.
    are_numbers_shown: bool,
    /// Runs while ⌘ is held, or Ctrl on Windows and Linux.
    holding: Option<Task<()>>,
    _activated: Subscription,
    _appearance: Subscription,
    /// Waits for what the user chooses in the palette.
    _choosing: Option<Subscription>,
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
        read_kubeconfig: impl Fn() -> Result<Contexts> + Send + Sync + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |this, cx| this.may_quit(window, cx))
                .unwrap_or(true)
        });
        // gpui-kit starts light, whatever the system looks like.
        appearance::apply(window, cx);
        let mut this = Self {
            backend: Rc::new(backend),
            kubeconfig: cx.new(|_| Kubeconfig::new(read_kubeconfig)),
            open: Vec::new(),
            current: 0,
            next_id: 0,
            are_numbers_shown: false,
            holding: None,
            // After switching to another app with ⌘Tab, nobody tells this one
            // that the key is up again.
            _activated: cx.observe_window_activation(window, |this, _, cx| this.hold(false, cx)),
            _appearance: cx.observe_window_appearance(window, |_, window, cx| {
                appearance::apply(window, cx);
            }),
            _choosing: None,
            focus: cx.focus_handle(),
        };
        this.add(window, cx);
        this
    }

    /// Asks first if something would get lost. After a yes, it quits.
    fn may_quit(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let workspaces = self.open.iter();
        let unsent: Vec<_> = workspaces
            .flat_map(|workspace| workspace.view.read(cx).unsent(cx))
            .collect();
        if unsent.is_empty() {
            return true;
        }
        // It can be this question.
        if !window.has_active_dialog(cx) {
            discard_edits(&unsent, |_, cx| cx.quit(), window, cx);
        }
        false
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (backend, kubeconfig) = (self.backend.clone(), self.kubeconfig.clone());
        let view = cx.new(|cx| Workspace::new(backend, kubeconfig, window, cx));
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

    /// Asks first if something would get lost.
    fn close(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.open.iter().find(|workspace| workspace.id == id);
        let unsent = workspace.map(|workspace| workspace.view.read(cx).unsent(cx));
        let unsent = unsent.unwrap_or_default();
        if unsent.is_empty() {
            self.remove(id, window, cx);
            return;
        }
        let this = cx.weak_entity();
        let close = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| this.remove(id, window, cx)).ok();
        };
        discard_edits(&unsent, close, window, cx);
    }

    fn remove(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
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

    /// Shows the numbers when the key for shortcuts is held for a moment.
    fn hold(&mut self, is_held: bool, cx: &mut Context<Self>) {
        if !is_held {
            self.holding = None;
            if self.are_numbers_shown {
                self.are_numbers_shown = false;
                cx.notify();
            }
        } else if self.holding.is_none() {
            self.holding = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(HOLD).await;
                this.update(cx, |this, cx| {
                    this.are_numbers_shown = true;
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The key goes up while the palette has the focus.
        self.hold(false, cx);
        let mut choices = self.open[self.current].view.read(cx).choices(cx);
        for (place, workspace) in self.open.iter().enumerate() {
            if place != self.current {
                let name = workspace.view.read(cx).cluster_name(cx);
                let name = name.unwrap_or_else(|| "Choose a cluster".into());
                choices.push(Choice::new(Place::Workspace(place), name, ""));
            }
        }
        let palette = Palette::open(choices, window, cx);
        let choosing = cx.subscribe_in(&palette, window, |this, _, Chosen(place), window, cx| {
            if let Place::Workspace(place) = place {
                this.show(*place, window, cx);
            } else {
                let view = this.open[this.current].view.clone();
                view.update(cx, |view, cx| view.go_to(place.clone(), window, cx));
            }
        });
        self._choosing = Some(choosing);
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
            .relative()
            .child(tile)
            .when(self.are_numbers_shown && place < NUMBERED, |tile| {
                // In a corner, so the name of the cluster stays readable. The
                // other one has the number of problems.
                tile.child(
                    div()
                        .id(("workspace-number", id))
                        .test_support()
                        .aria_label((place + 1).to_string())
                        .absolute()
                        .bottom(rems(-0.375))
                        .right(rems(-0.375))
                        .h_flex()
                        .justify_center()
                        .size_4()
                        .rounded(cx.theme().radius)
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().background)
                        .text_color(cx.theme().foreground)
                        .text_xs()
                        .line_height(rems(0.75))
                        .child((place + 1).to_string()),
                )
            })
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
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
                let keys = event.modifiers;
                let is_held = keys.secondary(cx) && keys.number_of_modifiers() == 1;
                this.hold(is_held, cx);
            }))
            .on_action(cx.listener(|this, _: &NewWorkspace, window, cx| this.add(window, cx)))
            .on_action(cx.listener(|this, _: &OpenPalette, window, cx| {
                this.open_palette(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Close, window, cx| {
                // A tab inside the workspace goes first, wherever the focus is.
                let current = &this.open[this.current];
                let (id, view) = (current.id, current.view.clone());
                if !view.update(cx, |view, cx| view.close_tab(window, cx)) {
                    this.close(id, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Quit, window, cx| {
                if this.may_quit(window, cx) {
                    cx.quit();
                }
            }))
            .on_action(cx.listener(|this, ShowWorkspace(place), window, cx| {
                this.show(*place, window, cx);
            }))
            .v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                TitleBar::new()
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("PodSight"),
                    )
                    .child(
                        div()
                            .h_flex()
                            .gap_1()
                            .mr_2()
                            .child(appearance::picker())
                            .child(
                                Button::new("open-palette")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Search)
                                    .accessibility_label("Go to…")
                                    .tooltip_with_action("Go to…", &OpenPalette, None)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_palette(window, cx)
                                    })),
                            ),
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
