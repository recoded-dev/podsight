use std::{collections::BTreeMap, rc::Rc, sync::Arc, time::Duration};

use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, Pixels, Render, Role, SharedString, Styled,
    Subscription, Task, Window,
    base::TestSupportExt,
    canvas,
    component::{
        ActiveTheme, Icon, IconName, Sizable, StyledExt,
        alert::Alert,
        button::Button,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu, PopupMenuItem},
        resizable::{ResizableState, h_resizable, resizable_panel},
        table::{DataTable, TableEvent, TableState},
    },
    div,
    prelude::*,
    px, rems,
};
use podsight_core::{Backend, Cluster, PodList, PodRow, PodUsage, WatchState, WatchedList};

use crate::{
    namespace_picker::NamespacePicker,
    pod_view::{PodView, PodViewEvent},
    resource_table::{Clicked, Grouping, ResourceTable, Sorted},
    text::upper,
};

/// Ages and health depend on the time, not only on what the cluster sends.
const TICK: Duration = Duration::from_secs(30);

/// A page with a list, and the details of one item next to it.
pub struct ListView {
    backend: Rc<Backend>,
    cluster: Cluster,
    namespaces: Entity<NamespacePicker>,
    /// The pods of each chosen namespace, or of all of them under `None`.
    /// Dropping one stops watching it.
    watched: BTreeMap<Option<String>, Watched>,
    /// Of all watches together.
    state: WatchState,
    /// Missing until the first complete list.
    count: Option<usize>,
    filter: Entity<InputState>,
    /// The table row selected last, to know which way the selection moves.
    selected: usize,
    table: Entity<TableState<ResourceTable>>,
    has_resized_columns: bool,
    /// The pod in the panel next to the list.
    details: Option<Details>,
    /// The pod that the last press of the mouse was on. Pressing again right
    /// after it is a double-click.
    clicked: Option<Clicked>,
    panels: Entity<ResizableState>,
    _ticking: Task<()>,
    _subscriptions: [Subscription; 5],
}

struct Details {
    view: Entity<PodView>,
    _events: Subscription,
}

struct Watched {
    list: PodList,
    usage: WatchedList<PodUsage>,
    _watching: Task<()>,
    _measuring: Task<()>,
}

pub enum ListEvent {
    /// Move these details from the panel to a tab, and show it.
    MoveToTab(Entity<PodView>),
    /// Open a tab without showing it.
    OpenInBackground(Arc<PodRow>),
    /// Connect to the cluster again.
    Reconnect,
}

impl EventEmitter<ListEvent> for ListView {}

impl ListView {
    pub fn new(
        backend: Rc<Backend>,
        cluster: Cluster,
        namespaces: Entity<NamespacePicker>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let table = cx.new(|cx| {
            TableState::new(ResourceTable::new(), window, cx)
                .loop_selection(false)
                .col_movable(false)
                .col_selectable(false)
                .select_on_modifier_click(false)
        });
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter pods"));
        let subscriptions = [
            cx.subscribe(&filter, |this, filter, event, cx| {
                if let InputEvent::Change = event {
                    let text = filter.read(cx).value();
                    this.update_table(cx, |table| table.set_filter(text));
                }
            }),
            cx.subscribe_in(
                &table,
                window,
                |this, table, event: &TableEvent, window, cx| match event {
                    TableEvent::ColumnWidthsChanged(widths) if this.details.is_none() => {
                        this.has_resized_columns = true;
                        table.update(cx, |table, _| {
                            table.delegate_mut().widths = Some(widths.clone());
                        });
                    }
                    TableEvent::SelectRow(row) => {
                        this.skip_heading(*row, cx);
                        // The panel follows the arrow keys, but only a click or
                        // Enter opens it.
                        if this.details.is_some() {
                            this.open_selected(window, cx);
                        }
                    }
                    _ => {}
                },
            ),
            cx.subscribe_in(&table, window, |this, _, clicked: &Clicked, window, cx| {
                if clicked.in_tab {
                    cx.emit(ListEvent::OpenInBackground(clicked.pod.clone()));
                } else {
                    this.open(&clicked.pod, window, cx);
                }
                this.clicked = Some(clicked.clone());
            }),
            cx.subscribe(&table, |this, _, _: &Sorted, cx| {
                this.update_table(cx, |_| {});
            }),
            cx.observe_window_bounds(window, |this, _, cx| {
                let is_held = this.table.read(cx).delegate().widths.is_some();
                if is_held && !this.has_resized_columns {
                    this.update_table(cx, |table| table.widths = None);
                }
            }),
        ];
        let mut this = Self {
            backend,
            cluster,
            namespaces,
            watched: BTreeMap::new(),
            state: WatchState::Loading,
            count: None,
            filter,
            selected: 0,
            table,
            has_resized_columns: false,
            details: None,
            clicked: None,
            panels: cx.new(|_| ResizableState::default()),
            _ticking: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(TICK).await;
                    let update = this.update(cx, |this: &mut Self, cx| {
                        this.update_table(cx, ResourceTable::arrange);
                    });
                    if update.is_err() {
                        return;
                    }
                }
            }),
            _subscriptions: subscriptions,
        };
        this.watch_chosen(cx);
        this
    }

    pub fn state(&self) -> &WatchState {
        &self.state
    }

    pub fn needs_attention(&self, cx: &App) -> usize {
        self.table.read(cx).delegate().needs_attention()
    }

    /// The details next to the list.
    pub fn details(&self) -> Option<&Entity<PodView>> {
        self.details.as_ref().map(|details| &details.view)
    }

    /// Another page or tab comes to the front.
    pub fn leave(&mut self) {
        self.clicked = None;
    }

    /// Shows what is in the chosen namespaces, or in all if there are none. The
    /// ones that were already on screen stay.
    pub fn watch_chosen(&mut self, cx: &mut Context<Self>) {
        let chosen = self.namespaces.read(cx).chosen(cx);
        let has_one = chosen.len() == 1;
        let places: Vec<_> = if chosen.is_empty() {
            vec![None]
        } else {
            chosen.iter().cloned().map(Some).collect()
        };
        if places.iter().eq(self.watched.keys()) {
            return;
        }
        // The heading would only repeat the one namespace.
        if has_one {
            self.update_table(cx, |table| {
                if table.grouping() == Grouping::Namespace {
                    table.set_grouping(Grouping::Health);
                }
            });
        }
        self.watched.retain(|place, _| places.contains(place));
        for place in places {
            if !self.watched.contains_key(&place) {
                let watched = self.watch(place.clone(), cx);
                self.watched.insert(place, watched);
            }
        }
        self.count = None;
        self.show(cx);
        self.show_usage(cx);
    }

    fn watch(&self, place: Option<String>, cx: &Context<Self>) -> Watched {
        let mut pods = self.backend.watch_pods(&self.cluster, place.as_deref());
        let mut usage = self.backend.watch_usage(&self.cluster, place.as_deref());
        let measured = place.clone();
        Watched {
            usage: WatchedList {
                items: Vec::new(),
                state: WatchState::Loading,
            },
            _measuring: cx.spawn(async move |this, cx| {
                while let Some(list) = usage.next().await {
                    let update = this.update(cx, |this, cx| {
                        if let Some(watched) = this.watched.get_mut(&measured) {
                            watched.usage = list;
                            this.show_usage(cx);
                        }
                    });
                    if update.is_err() {
                        return;
                    }
                }
            }),
            list: PodList {
                items: Vec::new(),
                state: WatchState::Loading,
            },
            _watching: cx.spawn(async move |this, cx| {
                while let Some(list) = pods.next().await {
                    let update = this.update(cx, |this, cx| {
                        if let Some(watched) = this.watched.get_mut(&place) {
                            watched.list = list;
                            this.show(cx);
                        }
                    });
                    if update.is_err() {
                        return;
                    }
                }
            }),
        }
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        let list = PodList::combine(self.watched.values().map(|watched| &watched.list));
        self.state = list.state;
        self.count = match self.state {
            WatchState::Live | WatchState::Incomplete { .. } => Some(list.items.len()),
            WatchState::Loading => None,
            // The last known pods.
            _ if !list.items.is_empty() => Some(list.items.len()),
            _ => self.count,
        };
        let is_loading = self.state == WatchState::Loading && list.items.is_empty();
        let empty_message = match self.count {
            Some(_) => format!("No pods in {}.", self.namespaces.read(cx).place(cx)).into(),
            None => SharedString::default(),
        };
        self.table.update(cx, |table, _| {
            let delegate = table.delegate_mut();
            delegate.is_loading = is_loading;
            delegate.empty_message = empty_message;
        });
        self.update_table(cx, |table| table.set_pods(list.items));
    }

    fn show_usage(&mut self, cx: &mut Context<Self>) {
        let list = WatchedList::combine(self.watched.values().map(|watched| &watched.usage));
        let problem = match list.state {
            WatchState::Loading | WatchState::Live => None,
            WatchState::Reconnecting { message }
            | WatchState::Stopped { message }
            | WatchState::Incomplete { message } => Some(upper(&message).into()),
        };
        self.update_table(cx, |table| {
            table.usage_problem = problem;
            table.set_usage(&list.items);
        });
    }

    fn update_table(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut ResourceTable)) {
        self.table.update(cx, |table, cx| {
            change(table.delegate_mut());
            // Keeps the same pod selected, also when its row moved.
            table.refresh(cx);
        });
        self.selected = self.table.read(cx).selected_row().unwrap_or(self.selected);
        cx.notify();
    }

    /// The name column fills the space that the others leave. If it still did
    /// that while the user makes another column wider, the name would shrink
    /// and the divider would stay in its place, instead of following the
    /// pointer. So from the first press on, every column keeps its width.
    fn hold_column_widths(&mut self, cx: &mut Context<Self>) {
        let table = self.table.read(cx);
        if table.delegate().widths.is_none() && !table.delegate().is_compact {
            let widths = (0..).map_while(|column| table.col_width(column)).collect();
            self.update_table(cx, |table| table.widths = Some(widths));
        }
    }

    /// Notices a press before the table does. An element can't do this with
    /// its own listener, because the dividers keep the pointer for themselves.
    ///
    /// The table can't notice a double-click either: the first click opens the
    /// panel, often right under the pointer, so the second one misses the row.
    /// And the first tab moves the rows down, to make room for the tab bar.
    fn press_listener(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let this = cx.weak_entity();
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                    if !phase.capture() {
                        return;
                    }
                    this.update(cx, |this, cx| {
                        if event.button != MouseButton::Left || event.click_count == 1 {
                            this.clicked = None;
                        }
                        if let Some(clicked) = &this.clicked {
                            cx.stop_propagation();
                            if !clicked.in_tab {
                                this.move_to_tab(cx);
                            }
                        } else if bounds.contains(&event.position) {
                            this.hold_column_widths(cx);
                        }
                    })
                    .ok();
                });
            },
        )
        .absolute()
        .inset_0()
    }

    /// Headings are rows too, but there is nothing to select in them.
    fn skip_heading(&mut self, row: usize, cx: &mut Context<Self>) {
        if self.table.read(cx).delegate().is_heading(row) {
            // The first row is always a heading, so there is nothing above it.
            let next = if row < self.selected && row > 0 {
                row - 1
            } else {
                row + 1
            };
            self.table
                .update(cx, |table, cx| table.set_selected_row(next, cx));
        } else {
            self.selected = row;
        }
    }

    /// Shows a pod in the panel next to the list.
    fn open(&mut self, pod: &PodRow, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.details.as_ref();
        if open.is_some_and(|details| details.view.read(cx).is_about(pod)) {
            return;
        }
        self.details = Some(self.details_of(pod, window, cx));
        self.update_table(cx, |table| table.is_compact = true);
    }

    fn details_of(&self, pod: &PodRow, window: &mut Window, cx: &mut Context<Self>) -> Details {
        let view = cx.new(|cx| PodView::new(&self.backend, &self.cluster, pod, window, cx));
        Details {
            _events: cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
                PodViewEvent::Close => this.close(window, cx),
                PodViewEvent::OpenInTab => this.move_to_tab(cx),
            }),
            view,
        }
    }

    /// The panel's view becomes the tab, so everything in it stays as it was.
    fn move_to_tab(&mut self, cx: &mut Context<Self>) {
        if let Some(details) = self.details.take() {
            self.update_table(cx, |table| table.is_compact = false);
            cx.emit(ListEvent::MoveToTab(details.view));
        }
    }

    pub fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.update(cx, |filter, cx| {
            filter.focus(window, cx);
            filter.select_all(window, cx);
        });
    }

    pub fn open_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let table = self.table.read(cx);
        let row = table.selected_row();
        if let Some(pod) = row.and_then(|row| table.delegate().pod(row)).cloned() {
            self.open(&pod, window, cx);
        }
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.details = None;
        self.update_table(cx, |table| table.is_compact = false);
        // The panel may have had the focus.
        self.focus_handle(cx).focus(window, cx);
    }

    fn toolbar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let table = self.table.read(cx).delegate();
        let grouping = table.grouping();
        let count = self.count.map(|total| match table.shown() {
            shown if shown < total => format!("{shown} of {total}"),
            _ => total.to_string(),
        });
        let has_many_namespaces = self.namespaces.read(cx).chosen(cx).len() != 1;
        let this = cx.weak_entity();
        div()
            .h_flex()
            .flex_shrink_0()
            .h_12()
            .px_2()
            .gap_2()
            .child(div().font_semibold().child("Pods"))
            .children(count.map(|count| {
                div()
                    .id("pod-count")
                    .test_support()
                    .aria_label(count.clone())
                    .text_color(cx.theme().muted_foreground)
                    .child(count)
            }))
            .child(div().flex_1())
            .child(self.namespaces.clone())
            .child(
                Button::new("group-by")
                    .outline()
                    .small()
                    .label(format!("Group by: {}", grouping.name()))
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu, _, _| {
                        Grouping::ALL
                            .into_iter()
                            .filter(|option| has_many_namespaces || *option != Grouping::Namespace)
                            .fold(menu, |menu, option| {
                                let this = this.clone();
                                let item = PopupMenuItem::new(option.name())
                                    .checked(option == grouping)
                                    .on_click(move |_, _, cx| {
                                        this.update(cx, |this, cx| {
                                            this.update_table(cx, |table| {
                                                table.set_grouping(option)
                                            });
                                        })
                                        .ok();
                                    });
                                menu.item(item)
                            })
                    }),
            )
            .child(
                // Gives way first when the window is narrow.
                div().w(rems(14.)).min_w(rems(8.)).child(
                    Input::new(&self.filter)
                        .id("filter")
                        .small()
                        .cleanable(true)
                        .prefix(Icon::new(IconName::Search).small()),
                ),
            )
    }

    /// Says what is wrong, and whether the pods on screen can be trusted.
    fn problem(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let (message, is_final) = match &self.state {
            WatchState::Loading | WatchState::Live => return None,
            WatchState::Reconnecting { message } => (message, false),
            WatchState::Stopped { message } | WatchState::Incomplete { message } => (message, true),
        };
        let is_incomplete = matches!(self.state, WatchState::Incomplete { .. });
        let title = match self.count {
            _ if is_incomplete => "Some pods are missing or out of date",
            Some(_) => "These pods may be out of date",
            None => "The pods could not be loaded",
        };
        let message = SharedString::from(format!("Reason: {message}"));
        let (alert, color) = if is_final && !is_incomplete {
            (
                Alert::error("problem-text", message.clone()),
                cx.theme().red,
            )
        } else {
            (
                Alert::warning("problem-text", message.clone()),
                cx.theme().yellow,
            )
        };
        // Yellow text on a yellow background is hard to read.
        let alert = alert
            .icon(Icon::new(IconName::TriangleAlert).text_color(color))
            .text_color(cx.theme().foreground);
        Some(
            div()
                .id("problem")
                .role(Role::Group)
                .test_support()
                .aria_label(format!("{title}. {message}"))
                .h_flex()
                .gap_3()
                .px_2()
                .pb_3()
                .child(div().flex_1().min_w_0().child(alert.title(title)))
                .when(is_final, |row| {
                    row.child(
                        Button::new("reconnect")
                            .label("Reconnect")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ListEvent::Reconnect))),
                    )
                }),
        )
    }

    fn list_and_details(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let list = div()
            .relative()
            .size_full()
            .child(
                DataTable::new(&self.table)
                    .accessibility_label("Pods")
                    .bordered(false),
            )
            .child(self.press_listener(cx));
        let details = self.details.as_ref().map(|details| {
            div()
                .size_full()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(details.view.clone())
        });
        h_resizable("list-and-details")
            .with_state(&self.panels)
            .child(
                resizable_panel()
                    .size_range(px(220.)..Pixels::MAX)
                    .child(list),
            )
            .child(
                resizable_panel()
                    .size(px(440.))
                    .size_range(px(320.)..Pixels::MAX)
                    .visible(details.is_some())
                    .children(details),
            )
    }
}

impl Focusable for ListView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.table.focus_handle(cx)
    }
}

impl Render for ListView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .child(self.toolbar(cx))
            .children(self.problem(cx))
            .child(div().flex_1().min_h_0().child(self.list_and_details(cx)))
    }
}
