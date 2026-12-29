use std::{collections::BTreeMap, rc::Rc, time::Duration};

use gpui_kit::{
    Anchor, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyBinding, MouseButton, MouseDownEvent, ParentElement, Pixels, Render, Role, SharedString,
    Styled, Subscription, Task, Window, actions,
    base::TestSupportExt,
    canvas,
    component::{
        ActiveTheme, Icon, IconName, Sizable, StyledExt,
        alert::Alert,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
        list::{List, ListState},
        menu::{DropdownMenu, PopupMenuItem},
        popover::Popover,
        resizable::{ResizableState, h_resizable, resizable_panel},
        sidebar::{Sidebar, SidebarCollapsible, SidebarMenu, SidebarMenuItem},
        status_bar::StatusBar,
        tab::{Tab, TabBar},
        table::{DataTable, TableEvent, TableState},
        tooltip::Tooltip,
    },
    div,
    prelude::*,
    px, rems,
};
use podsight_core::{Backend, Cluster, PodList, PodRow, PodUsage, WatchState, WatchedList};

use crate::{
    menu::bind_in,
    namespace_list::{NamespaceList, Namespaces, NamespacesChosen},
    pod_table::{Clicked, Grouping, PodTable, Sorted},
    pod_view::{PodView, PodViewEvent},
    text::upper,
};

actions!(
    podsight,
    [
        OpenDetails,
        CloseDetails,
        ClearLogs,
        NextTab,
        PreviousTab,
        Search
    ]
);

const KEY_CONTEXT: &str = "Cluster";

/// Call this after `gpui_kit::init`. With the same context, the last binding
/// comes first, and the table's own Escape clears the selection.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", OpenDetails, Some("Cluster > DataTable")),
        KeyBinding::new("escape", CloseDetails, Some("Cluster > DataTable")),
        KeyBinding::new("escape", CloseDetails, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-tab", NextTab, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, Some(KEY_CONTEXT)),
    ]);
    bind_in(cx, Some(KEY_CONTEXT), "secondary-f", Search);
    // Shift with ] arrives as }, without Shift. So "secondary-shift-]" would
    // never match.
    bind_in(cx, Some(KEY_CONTEXT), "secondary-}", NextTab);
    bind_in(cx, Some(KEY_CONTEXT), "secondary-{", PreviousTab);
    // On Linux and Windows, a text field uses the same keys to delete. That
    // only makes no sense in the details, where nothing can be edited.
    for context in [KEY_CONTEXT, "Details > Input"] {
        bind_in(cx, Some(context), "secondary-k", ClearLogs);
    }
}

/// Ages and health depend on the time, not only on what the cluster sends.
const TICK: Duration = Duration::from_secs(30);

/// One connected cluster: the sidebar, the pods with the details of one next to
/// them, and tabs with the details of others.
pub struct ClusterView {
    backend: Rc<Backend>,
    cluster: Cluster,
    /// The pods of each chosen namespace, or of all of them under `None`.
    /// Dropping one stops watching it.
    watched: BTreeMap<Option<String>, Watched>,
    /// Of all watches together.
    state: WatchState,
    /// Missing until the first complete list.
    count: Option<usize>,
    namespaces: Entity<ListState<NamespaceList>>,
    are_namespaces_open: bool,
    filter: Entity<InputState>,
    /// The table row selected last, to know which way the selection moves.
    selected: usize,
    table: Entity<TableState<PodTable>>,
    has_resized_columns: bool,
    /// The pod in the panel next to the list.
    details: Option<Details>,
    /// The pod that the last press of the mouse was on. Pressing again right
    /// after it is a double-click.
    clicked: Option<Clicked>,
    /// Remembers the panel's width while it is closed.
    panels: Entity<ResizableState>,
    /// Details that have the whole page. They stay current in the background.
    tabs: Vec<Details>,
    /// The place of the tab on screen. Without one, it is the list of pods.
    front: Option<usize>,
    /// Gets the focus when the user clicks next to everything else.
    focus: FocusHandle,
    _watching_namespaces: Task<()>,
    _ticking: Task<()>,
    _subscriptions: [Subscription; 6],
}

struct Details {
    view: Entity<PodView>,
    _subscriptions: [Subscription; 2],
}

struct Watched {
    list: PodList,
    usage: WatchedList<PodUsage>,
    _watching: Task<()>,
    _measuring: Task<()>,
}

pub enum ClusterEvent {
    /// The user wants to choose another cluster.
    Switch,
    /// Connect to the same context again, and show the same namespaces.
    Reconnect {
        context: String,
        namespaces: Namespaces,
    },
}

impl EventEmitter<ClusterEvent> for ClusterView {}

/// What to know about a cluster that is not on screen.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Summary {
    pub needs_attention: usize,
    /// It will not update again by itself.
    pub is_stopped: bool,
}

impl ClusterView {
    pub fn new(
        backend: Rc<Backend>,
        cluster: Cluster,
        chosen: Namespaces,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let namespaces = cx.new(|cx| {
            let list = NamespaceList::new(chosen.clone());
            ListState::new(list, window, cx).searchable(true)
        });
        let table = cx.new(|cx| {
            TableState::new(PodTable::new(), window, cx)
                .loop_selection(false)
                .col_movable(false)
                .col_selectable(false)
                .select_on_modifier_click(false)
        });
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter pods"));
        let subscriptions = [
            cx.subscribe_in(
                &namespaces,
                window,
                |this, _, event: &NamespacesChosen, window, cx| {
                    if event.is_done {
                        // Back to the pods, so the arrow keys work on them.
                        this.focus_handle(cx).focus(window, cx);
                        this.are_namespaces_open = false;
                    }
                    this.choose(event.namespaces.clone(), cx);
                },
            ),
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
                    this.open_in_tab(&clicked.pod, window, cx);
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
            _watching_namespaces: Self::watch_namespaces(&backend, &cluster, cx),
            watched: BTreeMap::new(),
            namespaces,
            are_namespaces_open: false,
            backend,
            cluster,
            state: WatchState::Loading,
            count: None,
            filter,
            selected: 0,
            table,
            has_resized_columns: false,
            details: None,
            clicked: None,
            panels: cx.new(|_| ResizableState::default()),
            tabs: Vec::new(),
            front: None,
            focus: cx.focus_handle(),
            _ticking: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(TICK).await;
                    if this.update(cx, Self::tick).is_err() {
                        return;
                    }
                }
            }),
            _subscriptions: subscriptions,
        };
        this.choose(chosen, cx);
        this
    }

    pub fn cluster_name(&self) -> SharedString {
        self.cluster.context().into()
    }

    pub fn summary(&self, cx: &App) -> Summary {
        Summary {
            needs_attention: self.table.read(cx).delegate().needs_attention(),
            is_stopped: matches!(self.state, WatchState::Stopped { .. }),
        }
    }

    fn chosen<'a>(&self, cx: &'a App) -> &'a Namespaces {
        self.namespaces.read(cx).delegate().chosen()
    }

    /// Shows the pods of these namespaces, or of all if there are none. The
    /// ones that were already on screen stay.
    fn choose(&mut self, chosen: Namespaces, cx: &mut Context<Self>) {
        let places: Vec<_> = if chosen.is_empty() {
            vec![None]
        } else {
            chosen.iter().cloned().map(Some).collect()
        };
        if places.iter().eq(self.watched.keys()) {
            return;
        }
        // The heading would only repeat the one namespace.
        if chosen.len() == 1 {
            self.update_table(cx, |table| {
                if table.grouping() == Grouping::Namespace {
                    table.set_grouping(Grouping::Health);
                }
            });
        }
        self.namespaces.update(cx, |list, cx| {
            list.delegate_mut().choose(chosen);
            cx.notify();
        });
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

    fn watch_namespaces(backend: &Backend, cluster: &Cluster, cx: &mut Context<Self>) -> Task<()> {
        let mut namespaces = backend.watch_namespaces(cluster);
        cx.spawn(async move |this, cx| {
            while let Some(list) = namespaces.next().await {
                // Without permission, the switcher keeps what it knows.
                if list.state != WatchState::Live {
                    continue;
                }
                let names = list.items.iter().map(|name| name.to_string());
                let update = this.update(cx, |this, cx| {
                    this.namespaces.update(cx, |list, cx| {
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

    fn open_namespaces(&mut self, is_open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.are_namespaces_open = is_open;
        if is_open {
            self.namespaces.update(cx, |list, cx| {
                list.delegate_mut().start_over();
                list.set_query("", window, cx);
            });
        }
        cx.notify();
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
            Some(_) => format!("No pods in {}.", self.place(cx)).into(),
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

    fn tick(&mut self, cx: &mut Context<Self>) {
        self.update_table(cx, PodTable::arrange);
    }

    fn update_table(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut PodTable)) {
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
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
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
                                this.move_to_tab(window, cx);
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
            _subscriptions: [
                cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
                    PodViewEvent::Close => this.close(window, cx),
                    PodViewEvent::OpenInTab => this.move_to_tab(window, cx),
                }),
                // A tab shows whether its pod needs attention.
                cx.observe(&view, |_, _, cx| cx.notify()),
            ],
            view,
        }
    }

    /// The panel's view becomes the tab, so everything in it stays as it was.
    fn move_to_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(details) = self.details.take() else {
            return;
        };
        self.update_table(cx, |table| table.is_compact = false);
        let pod = details.view.read(cx);
        let (namespace, name) = (pod.namespace(), pod.name());
        let place = self.tab_of(&namespace, &name, cx).unwrap_or_else(|| {
            self.tabs.push(details);
            self.tabs.len() - 1
        });
        self.show_tab(Some(place), window, cx);
    }

    /// The page on screen stays in front, so the user can open several pods.
    fn open_in_tab(&mut self, pod: &PodRow, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab_of(&pod.namespace, &pod.name, cx).is_none() {
            self.tabs.push(self.details_of(pod, window, cx));
            cx.notify();
        }
    }

    fn tab_of(&self, namespace: &str, name: &str, cx: &App) -> Option<usize> {
        self.tabs.iter().position(|tab| {
            let pod = tab.view.read(cx);
            pod.namespace() == namespace && pod.name() == name
        })
    }

    fn show_tab(&mut self, place: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.front = place.filter(|place| *place < self.tabs.len());
        self.clicked = None;
        if let Some(place) = self.front {
            self.tabs[place].view.update(cx, PodView::become_tab);
        }
        self.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Searches where the user is: in the details, or else in the list.
    fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.visible_details().cloned();
        let view = view.filter(|view| self.front.is_some() || view.read(cx).has_focus(window, cx));
        if view.is_some_and(|view| view.update(cx, PodView::search)) {
            return;
        }
        if self.front.is_none() {
            self.filter.update(cx, |filter, cx| {
                filter.focus(window, cx);
                filter.select_all(window, cx);
            });
        }
    }

    /// The details that the user looks at, in a tab or next to the list.
    fn visible_details(&self) -> Option<&Entity<PodView>> {
        let details = match self.front {
            Some(place) => self.tabs.get(place),
            None => self.details.as_ref(),
        };
        details.map(|details| &details.view)
    }

    /// Goes around, with the list of pods as the first one.
    fn step_tab(&mut self, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.tabs.len() + 1;
        let current = self.front.map_or(0, |place| place + 1);
        let next = (current + step) % count;
        self.show_tab(next.checked_sub(1), window, cx);
    }

    /// Closes the tab in front. Returns whether there was one.
    pub fn close_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let place = self.front;
        if let Some(place) = place {
            self.close_tab_at(place, window, cx);
        }
        place.is_some()
    }

    fn close_tab_at(&mut self, place: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.remove(place);
        // Closing the one in front shows the one before it, and in the end the
        // list of pods.
        let front = match self.front {
            Some(front) if front >= place => front.checked_sub(1),
            front => front,
        };
        self.show_tab(front, window, cx);
    }

    fn tab_bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let tabs = self.tabs.iter().enumerate().map(|(place, tab)| {
            let pod = tab.view.read(cx);
            let needs_attention = pod.needs_attention();
            let name = pod.name();
            let label = if needs_attention {
                format!("{name}, needs attention")
            } else {
                name.to_string()
            };
            let id = SharedString::from(format!("tab-{name}"));
            let about = format!("{name} in namespace {}", pod.namespace());
            Tab::new()
                .aria_label(label.clone())
                .child(
                    div()
                        .id(id)
                        .test_support()
                        .aria_label(label)
                        .h_flex()
                        .gap_1p5()
                        .max_w(rems(16.))
                        .when(needs_attention, |tab| {
                            tab.child(
                                Icon::new(IconName::TriangleAlert)
                                    .xsmall()
                                    .flex_shrink_0()
                                    .text_color(cx.theme().red),
                            )
                        })
                        .child(div().min_w_0().truncate().child(name.clone()))
                        .tooltip(move |window, cx| Tooltip::new(about.clone()).build(window, cx)),
                )
                .suffix(
                    Button::new("close-tab")
                        .ghost()
                        .xsmall()
                        .mr_1()
                        .icon(IconName::Close)
                        .accessibility_label(format!("Close {name}"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            // Otherwise the tab would come to the front too.
                            cx.stop_propagation();
                            this.close_tab_at(place, window, cx);
                        })),
                )
        });
        TabBar::new("tabs")
            .child(
                Tab::new().aria_label("Pods").child(
                    div()
                        .id("tab-pods")
                        .test_support()
                        .aria_label("Pods")
                        .child("Pods"),
                ),
            )
            .children(tabs)
            .selected_index(self.front.map_or(0, |place| place + 1))
            .on_click(cx.listener(|this, place: &usize, window, cx| {
                this.show_tab(place.checked_sub(1), window, cx);
            }))
    }

    fn open_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let table = self.table.read(cx);
        let row = table.selected_row();
        if let Some(pod) = row.and_then(|row| table.delegate().pod(row)).cloned() {
            self.open(&pod, window, cx);
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        let has_many_namespaces = self.chosen(cx).len() != 1;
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
            .child(self.namespace_switcher(cx))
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

    fn namespace_switcher(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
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
        let list = self.namespaces.clone();
        let this = cx.weak_entity();
        Popover::new("namespaces")
            .anchor(Anchor::TopRight)
            .open(self.are_namespaces_open)
            .on_open_change(move |is_open, window, cx| {
                this.update(cx, |this, cx| this.open_namespaces(*is_open, window, cx))
                    .ok();
            })
            .track_focus(&self.namespaces.focus_handle(cx))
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

    fn place(&self, cx: &App) -> SharedString {
        let chosen = self.chosen(cx);
        match (chosen.len(), chosen.first()) {
            (1, Some(name)) => format!("namespace {name}").into(),
            (0, _) => "any namespace".into(),
            _ => "these namespaces".into(),
        }
    }

    fn status(&self, cx: &App) -> (SharedString, IconName) {
        let state = match self.front {
            Some(place) => self.tabs[place].view.read(cx).state(),
            None => &self.state,
        };
        match state {
            WatchState::Loading => ("Loading…".into(), IconName::LoaderCircle),
            WatchState::Live => ("Live".into(), IconName::CircleCheck),
            WatchState::Reconnecting { .. } => ("Reconnecting…".into(), IconName::LoaderCircle),
            WatchState::Stopped { .. } => ("Not updating".into(), IconName::TriangleAlert),
            WatchState::Incomplete { .. } => ("Partly live".into(), IconName::TriangleAlert),
        }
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
        let context = self.cluster.context().to_owned();
        let namespaces = self.chosen(cx).clone();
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
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(ClusterEvent::Reconnect {
                                    context: context.clone(),
                                    namespaces: namespaces.clone(),
                                });
                            })),
                    )
                }),
        )
    }

    fn sidebar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let context = self.cluster_name();
        Sidebar::new("sidebar")
            .collapsible(SidebarCollapsible::None)
            .w(px(216.))
            .header(
                div()
                    .v_flex()
                    .w_full()
                    .items_start()
                    .gap_1()
                    .child(
                        // Names can be long, and two clusters may
                        // only differ at the end. So show all of it.
                        div()
                            .id("cluster")
                            .test_support()
                            .aria_label(context.clone())
                            .w_full()
                            .font_semibold()
                            .child(context),
                    )
                    .child(
                        Button::new("switch-cluster")
                            .ghost()
                            .small()
                            .compact()
                            // Lines the icon up with the name.
                            .ml(rems(-0.5))
                            .icon(IconName::ArrowLeft)
                            .label("Switch cluster")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ClusterEvent::Switch))),
                    ),
            )
            .child(
                SidebarMenu::new().child(
                    SidebarMenuItem::new("Pods")
                        .icon(Icon::new(IconName::GalleryVerticalEnd))
                        .active(self.front.is_none())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.show_tab(None, window, cx);
                        })),
                ),
            )
    }
}

impl ClusterView {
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

impl Focusable for ClusterView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.front {
            Some(place) => self.tabs[place].view.focus_handle(cx),
            None => self.table.focus_handle(cx),
        }
    }
}

impl Render for ClusterView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (status, status_icon) = self.status(cx);
        let page = match self.front {
            Some(place) => div().child(self.tabs[place].view.clone()),
            None => div()
                .v_flex()
                .child(self.toolbar(cx))
                .children(self.problem(cx))
                .child(div().flex_1().min_h_0().child(self.list_and_details(cx))),
        };

        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &OpenDetails, window, cx| {
                this.open_selected(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseDetails, window, cx| {
                if this.front.is_none() && this.details.is_some() {
                    this.close(window, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &Search, window, cx| this.search(window, cx)))
            .on_action(cx.listener(|this, _: &ClearLogs, window, cx| {
                let view = this.visible_details().cloned();
                if !view.is_some_and(|view| view.update(cx, |view, cx| view.clear_logs(window, cx)))
                {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.step_tab(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                this.step_tab(this.tabs.len(), window, cx);
            }))
            .h_flex()
            .size_full()
            .items_stretch()
            .child(self.sidebar(cx))
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_w_0()
                    .when(!self.tabs.is_empty(), |column| {
                        column.child(self.tab_bar(cx))
                    })
                    .child(page.flex_1().min_h_0())
                    .child(
                        StatusBar::new()
                            .left(
                                div()
                                    .id("status")
                                    .role(Role::Status)
                                    .test_support()
                                    .aria_label(status.clone())
                                    .h_flex()
                                    .gap_1()
                                    .child(Icon::new(status_icon).xsmall())
                                    .child(status),
                            )
                            .right(format!("Kubernetes {}", self.cluster.version())),
                    ),
            )
    }
}
