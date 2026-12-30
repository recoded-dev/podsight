use gpui_kit::{
    Anchor, App, AppContext, Context, Entity, EventEmitter, Focusable, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, Task, Window,
    component::{
        ActiveTheme, Sizable, StyledExt,
        button::Button,
        list::{List, ListState},
        popover::Popover,
    },
    div,
    prelude::*,
    rems,
};
use podsight_core::{Backend, Cluster, WatchState};

use crate::namespace_list::{NamespaceList, Namespaces, NamespacesChosen};

/// The button with the chosen namespaces, and the list to choose others from.
/// All pages of a cluster share it.
pub struct NamespacePicker {
    list: Entity<ListState<NamespaceList>>,
    is_open: bool,
    _watching: Task<()>,
    _choosing: Subscription,
}

/// Other namespaces were chosen.
pub struct Picked {
    /// The user is done choosing, so the focus can go back to the page.
    pub is_done: bool,
}

impl EventEmitter<Picked> for NamespacePicker {}

impl NamespacePicker {
    pub fn new(
        backend: &Backend,
        cluster: &Cluster,
        chosen: Namespaces,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let list =
            cx.new(|cx| ListState::new(NamespaceList::new(chosen), window, cx).searchable(true));
        Self {
            is_open: false,
            _watching: Self::watch(backend, cluster, cx),
            _choosing: cx.subscribe(&list, |this, _, event: &NamespacesChosen, cx| {
                this.is_open &= !event.is_done;
                this.list.update(cx, |list, cx| {
                    list.delegate_mut().choose(event.namespaces.clone());
                    cx.notify();
                });
                cx.emit(Picked {
                    is_done: event.is_done,
                });
                cx.notify();
            }),
            list,
        }
    }

    /// All that are known.
    pub fn names<'a>(&self, cx: &'a App) -> impl Iterator<Item = &'a String> + use<'a> {
        self.list.read(cx).delegate().names().iter()
    }

    pub fn chosen<'a>(&self, cx: &'a App) -> &'a Namespaces {
        self.list.read(cx).delegate().chosen()
    }

    pub fn choose(&mut self, chosen: Namespaces, cx: &mut Context<Self>) {
        self.list.update(cx, |list, cx| {
            list.delegate_mut().choose(chosen);
            cx.notify();
        });
        cx.emit(Picked { is_done: true });
        cx.notify();
    }

    /// Where the things on a page are, for the end of a sentence.
    pub fn place(&self, cx: &App) -> SharedString {
        let chosen = self.chosen(cx);
        match (chosen.len(), chosen.first()) {
            (1, Some(name)) => format!("namespace {name}").into(),
            (0, _) => "any namespace".into(),
            _ => "these namespaces".into(),
        }
    }

    fn watch(backend: &Backend, cluster: &Cluster, cx: &mut Context<Self>) -> Task<()> {
        let mut namespaces = backend.watch_namespaces(cluster);
        cx.spawn(async move |this, cx| {
            while let Some(list) = namespaces.next().await {
                // Without permission, the switcher keeps what it knows.
                if list.state != WatchState::Live {
                    continue;
                }
                let names = list.items.iter().map(|name| name.to_string());
                let update = this.update(cx, |this, cx| {
                    this.list.update(cx, |list, cx| {
                        list.delegate_mut().set_names(names);
                        cx.notify();
                    });
                });
                if update.is_err() {
                    return;
                }
            }
        })
    }

    fn set_open(&mut self, is_open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.is_open = is_open;
        if is_open {
            self.list.update(cx, |list, cx| {
                list.delegate_mut().start_over();
                list.set_query("", window, cx);
            });
        }
        cx.notify();
    }
}

impl Render for NamespacePicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chosen = self.chosen(cx);
        let names = chosen.iter().map(String::as_str).collect::<Vec<_>>();
        let (label, all) = match names[..] {
            [] => ("All namespaces".to_owned(), "All namespaces".to_owned()),
            [name] => (name.to_owned(), name.to_owned()),
            _ => (format!("{} namespaces", names.len()), names.join(", ")),
        };
        let trigger = Button::new("namespace")
            .outline()
            .small()
            .label(label)
            .dropdown_caret(true)
            .accessibility_label(format!("Namespace: {all}"))
            .max_w(rems(14.))
            // The button may not have room for the names.
            .when(!names.is_empty(), |button| button.tooltip(all));
        let list = self.list.clone();
        let this = cx.weak_entity();
        Popover::new("namespaces")
            .anchor(Anchor::TopRight)
            .open(self.is_open)
            .on_open_change(move |is_open, window, cx| {
                this.update(cx, |this, cx| this.set_open(*is_open, window, cx))
                    .ok();
            })
            .track_focus(&self.list.focus_handle(cx))
            .trigger(trigger)
            .w(rems(20.))
            .p_0()
            .content(move |_, _, cx| {
                div()
                    .v_flex()
                    .child(
                        List::new(&list)
                            .search_placeholder("Find or type a name")
                            .small()
                            .max_h(rems(20.))
                            .p_1(),
                    )
                    .child(
                        div()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .p_2()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("Click a name to see only that one, or tick several."),
                    )
            })
    }
}
