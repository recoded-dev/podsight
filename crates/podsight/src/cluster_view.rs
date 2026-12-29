use std::{rc::Rc, time::Duration};

use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    MouseDownEvent, ParentElement, Render, Role, SharedString, Styled, Subscription, Task, Window,
    base::TestSupportExt,
    canvas,
    component::{
        ActiveTheme, Icon, IconName, Sizable, StyledExt,
        alert::Alert,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu, PopupMenuItem},
        searchable_list::SearchableListDelegate,
        select::{Select, SelectEvent, SelectState},
        sidebar::{Sidebar, SidebarCollapsible, SidebarMenu, SidebarMenuItem},
        status_bar::StatusBar,
        table::{DataTable, TableEvent, TableState},
        tooltip::Tooltip,
    },
    div,
    prelude::*,
    px, rems,
};
use podsight_core::{Backend, Cluster, PodList, WatchState};

use crate::{
    namespace_list::NamespaceList,
    pod_table::{Grouping, PodTable, Sorted},
};

/// Ages and health depend on the time, not only on what the cluster sends.
const TICK: Duration = Duration::from_secs(30);

/// One connected cluster: the sidebar and the pods.
pub struct ClusterView {
    backend: Rc<Backend>,
    cluster: Cluster,
    /// `None` means all namespaces.
    namespace: Option<String>,
    state: WatchState,
    /// Missing until the first complete list.
    count: Option<usize>,
    namespaces: Entity<SelectState<NamespaceList>>,
    /// The names in the switcher: all of them, or the ones used so far if
    /// listing them is forbidden.
    known_namespaces: Vec<String>,
    filter: Entity<InputState>,
    /// The table row selected last, to know which way the selection moves.
    selected: usize,
    table: Entity<TableState<PodTable>>,
    has_resized_columns: bool,
    /// Replacing this stops the previous watch.
    _watching: Task<()>,
    _watching_namespaces: Task<()>,
    _ticking: Task<()>,
    _subscriptions: [Subscription; 5],
}

pub enum ClusterEvent {
    /// The user wants to choose another cluster.
    Switch,
    /// Connect to the same context again, and show the same namespace.
    Reconnect {
        context: String,
        namespace: Option<String>,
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
        namespace: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let known_namespaces: Vec<_> = namespace.iter().cloned().collect();
        let namespaces = cx.new(|cx| {
            let list = NamespaceList::new(&known_namespaces);
            let selected = list.position(&namespace);
            SelectState::new(list, selected, window, cx).searchable(true)
        });
        let table = cx.new(|cx| {
            TableState::new(PodTable::new(), window, cx)
                .loop_selection(false)
                .col_movable(false)
                .col_selectable(false)
        });
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter pods"));
        let subscriptions = [
            cx.subscribe_in(
                &namespaces,
                window,
                |this, _, event: &SelectEvent<NamespaceList>, window, cx| {
                    if let SelectEvent::Confirm(Some(namespace)) = event {
                        this.pick_namespace(namespace.clone(), window, cx);
                    }
                },
            ),
            cx.subscribe(&filter, |this, filter, event, cx| {
                if let InputEvent::Change = event {
                    let text = filter.read(cx).value();
                    this.update_table(cx, |table| table.set_filter(text));
                }
            }),
            cx.subscribe(&table, |this, table, event: &TableEvent, cx| match event {
                TableEvent::ColumnWidthsChanged(widths) => {
                    this.has_resized_columns = true;
                    table.update(cx, |table, _| {
                        table.delegate_mut().widths = Some(widths.clone());
                    });
                }
                TableEvent::SelectRow(row) => this.skip_heading(*row, cx),
                _ => {}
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
            _watching_namespaces: Self::watch_namespaces(&backend, &cluster, window, cx),
            namespace,
            namespaces,
            known_namespaces,
            backend,
            cluster,
            state: WatchState::Loading,
            count: None,
            filter,
            selected: 0,
            table,
            has_resized_columns: false,
            _watching: Task::ready(()),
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
        this.watch(cx);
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

    fn watch(&mut self, cx: &mut Context<Self>) {
        let mut pods = self
            .backend
            .watch_pods(&self.cluster, self.namespace.as_deref());
        self._watching = cx.spawn(async move |this, cx| {
            while let Some(list) = pods.next().await {
                if this.update(cx, |this, cx| this.show(list, cx)).is_err() {
                    return;
                }
            }
        });
    }

    fn watch_namespaces(
        backend: &Backend,
        cluster: &Cluster,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let mut namespaces = backend.watch_namespaces(cluster);
        cx.spawn_in(window, async move |this, cx| {
            while let Some(list) = namespaces.next().await {
                // Without permission, the switcher keeps what it knows.
                if list.state != WatchState::Live {
                    continue;
                }
                let names = list.items.iter().map(|name| name.to_string()).collect();
                let update = this.update_in(cx, |this, window, cx| {
                    this.known_namespaces = names;
                    this.list_namespaces(window, cx);
                });
                if update.is_err() {
                    return;
                }
            }
        })
    }

    fn list_namespaces(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Keep the chosen one, even when it was deleted or never existed.
        if let Some(current) = &self.namespace
            && let Err(place) = self.known_namespaces.binary_search(current)
        {
            self.known_namespaces.insert(place, current.clone());
        }
        let list = NamespaceList::new(&self.known_namespaces);
        self.namespaces
            .update(cx, |select, cx| select.set_items(list, window, cx));
    }

    fn pick_namespace(
        &mut self,
        namespace: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Back to the pods, so the arrow keys work on them.
        self.focus_handle(cx).focus(window, cx);
        if namespace == self.namespace {
            return;
        }
        self.namespace = namespace;
        self.list_namespaces(window, cx);
        self.state = WatchState::Loading;
        self.count = None;
        let has_one_namespace = self.namespace.is_some();
        // Pods of the previous namespace must not look like this one's.
        self.update_table(cx, |table| {
            table.is_loading = true;
            table.set_pods(Vec::new());
            if has_one_namespace && table.grouping() == Grouping::Namespace {
                table.set_grouping(Grouping::Health);
            }
        });
        self.watch(cx);
    }

    fn show(&mut self, list: PodList, cx: &mut Context<Self>) {
        self.state = list.state;
        if self.state == WatchState::Live {
            self.count = Some(list.items.len());
        }
        let is_loading = self.state == WatchState::Loading;
        let empty_message = match self.count {
            Some(_) => format!("No pods in {}.", self.place()).into(),
            None => SharedString::default(),
        };
        self.table.update(cx, |table, _| {
            let delegate = table.delegate_mut();
            delegate.is_loading = is_loading;
            delegate.empty_message = empty_message;
        });
        self.update_table(cx, |table| table.set_pods(list.items));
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
        if table.delegate().widths.is_none() {
            let widths = (0..).map_while(|column| table.col_width(column)).collect();
            self.update_table(cx, |table| table.widths = Some(widths));
        }
    }

    /// Notices a press before the table does. An element can't do this with
    /// its own listener, because the dividers keep the pointer for themselves.
    fn press_listener(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let this = cx.weak_entity();
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                    if phase.capture() && bounds.contains(&event.position) {
                        this.update(cx, |this, cx| this.hold_column_widths(cx)).ok();
                    }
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

    fn toolbar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let table = self.table.read(cx).delegate();
        let grouping = table.grouping();
        let count = self.count.map(|total| match table.shown() {
            shown if shown < total => format!("{shown} of {total}"),
            _ => total.to_string(),
        });
        let has_many_namespaces = self.namespace.is_none();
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
            .child(
                div()
                    .id("namespace-place")
                    .w(rems(11.))
                    .flex_shrink_0()
                    // The end of a long name doesn't fit.
                    .when_some(self.namespace.clone(), |place, name| {
                        place
                            .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx))
                    })
                    .child(
                        Select::new(&self.namespaces)
                            .id("namespace")
                            .accessibility_label("Namespace")
                            .search_placeholder("Find or type a name")
                            .menu_width(rems(20.))
                            .small(),
                    ),
            )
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

    fn place(&self) -> SharedString {
        match &self.namespace {
            Some(name) => format!("namespace {name}").into(),
            None => "any namespace".into(),
        }
    }

    fn status(&self) -> (SharedString, IconName) {
        match &self.state {
            WatchState::Loading => ("Loading…".into(), IconName::LoaderCircle),
            WatchState::Live => ("Live".into(), IconName::CircleCheck),
            WatchState::Reconnecting { .. } => ("Reconnecting…".into(), IconName::LoaderCircle),
            WatchState::Stopped { .. } => ("Not updating".into(), IconName::TriangleAlert),
        }
    }

    /// Says what is wrong, and whether the pods on screen can be trusted.
    fn problem(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let (message, is_final) = match &self.state {
            WatchState::Loading | WatchState::Live => return None,
            WatchState::Reconnecting { message } => (message, false),
            WatchState::Stopped { message } => (message, true),
        };
        let title = match (self.count, is_final) {
            (Some(_), _) => "These pods may be out of date",
            (None, _) => "The pods could not be loaded",
        };
        let message = SharedString::from(format!("Reason: {message}"));
        let (alert, color) = if is_final {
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
        let namespace = self.namespace.clone();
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
                                    namespace: namespace.clone(),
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
                        .active(true),
                ),
            )
    }
}

impl Focusable for ClusterView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.table.focus_handle(cx)
    }
}

impl Render for ClusterView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (status, status_icon) = self.status();

        div()
            .h_flex()
            .size_full()
            .items_stretch()
            .child(self.sidebar(cx))
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(self.toolbar(cx))
                    .children(self.problem(cx))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(
                                DataTable::new(&self.table)
                                    .accessibility_label("Pods")
                                    .bordered(false),
                            )
                            .child(self.press_listener(cx)),
                    )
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
