use std::{
    collections::BTreeMap,
    rc::Rc,
    sync::Arc,
    time::{Duration, SystemTime},
};

use gpui_kit::{
    Anchor, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, Pixels, Render, Role, SharedString, Styled,
    Subscription, Task, Window,
    base::TestSupportExt,
    canvas,
    component::{
        ActiveTheme, Disableable, Icon, IconName, Sizable, StyledExt,
        alert::Alert,
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu, PopupMenuItem},
        popover::Popover,
        resizable::{ResizableState, h_resizable, resizable_panel},
        table::{DataTable, TableEvent, TableState},
    },
    div,
    prelude::*,
    px, rems,
};
use podsight_core::{
    Backend, Cluster, ListSettings, PodRow, PodUsage, ResourceKind, ResourceRef, Watch, WatchState,
    WatchedList, totals,
};

use crate::{
    about::About,
    actions::Actions,
    details_pane::{DetailsPane, PaneEvent},
    item::Item,
    kinds::Kinds,
    namespace_picker::NamespacePicker,
    preferences::{list_settings, remember_list},
    resource_table::{Clicked, EditRow, ResourceTable, Sorted},
    text::upper,
};

/// Ages and health depend on the time, not only on what the cluster sends.
const TICK: Duration = Duration::from_secs(30);

/// A page with all resources of one kind, and the details of one next to them.
pub struct ListView {
    kind: ResourceKind,
    backend: Rc<Backend>,
    cluster: Cluster,
    kinds: Entity<Kinds>,
    namespaces: Entity<NamespacePicker>,
    /// The items in each chosen namespace, or in all of them under `None`.
    watched: BTreeMap<Option<String>, Watched>,
    /// Of all watches together.
    state: WatchState,
    /// Missing until the first complete list.
    count: Option<usize>,
    filter: Entity<InputState>,
    /// The table row selected last, to know which way the selection moves.
    selected_row: usize,
    table: Entity<TableState<ResourceTable>>,
    /// The item in the panel next to the list.
    details: Option<Details>,
    /// The item that the last press of the mouse was on. Pressing again right
    /// after it is a double-click.
    clicked: Option<Clicked>,
    panels: Entity<ResizableState>,
    _ticking: Task<()>,
    _subscriptions: [Subscription; 6],
}

struct Details {
    /// The row that it was opened for. The user may have followed a link to
    /// something else since.
    row: ResourceRef,
    view: Entity<DetailsPane>,
    _events: Subscription,
}

struct Watched {
    items: Vec<Item>,
    state: WatchState,
    /// Only for namespaces, to count them.
    pods: WatchedList<PodRow>,
    usage: WatchedList<PodUsage>,
    /// Dropping these stops watching. There are none while another page is on
    /// screen.
    _watching: Option<Task<()>>,
    _measuring: Option<Task<()>>,
    _counting: Option<Task<()>>,
}

pub enum ListEvent {
    /// Move these details from the panel to a tab, and show it.
    MoveToTab(Entity<DetailsPane>),
    /// Open a tab, and maybe show it.
    OpenTab { about: About, is_shown: bool },
    /// Edit this in a tab. The details of it may just have moved to one.
    Edit(ResourceRef),
    /// Go to the pods in this namespace.
    ShowPods(String),
    /// Connect to the cluster again.
    Reconnect,
}

impl EventEmitter<ListEvent> for ListView {}

impl ListView {
    pub fn new(
        kind: ResourceKind,
        backend: Rc<Backend>,
        cluster: Cluster,
        kinds: Entity<Kinds>,
        namespaces: Entity<NamespacePicker>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = list_settings(&kind, cx);
        let table = cx.new(|cx| {
            let mut table = ResourceTable::new(kind.clone(), settings);
            let actions = Actions::new(backend.clone(), cluster.clone(), kinds.clone());
            table.actions = Some(actions);
            TableState::new(table, window, cx)
                .loop_selection(false)
                .col_movable(false)
                .col_selectable(false)
                .select_on_modifier_click(false)
        });
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder(format!("Filter {}", kind.noun())));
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
                        table.update(cx, |table, _| table.delegate_mut().resize(widths));
                        this.remember(cx, |saved, now| saved.widths = now.widths);
                    }
                    TableEvent::SelectRow(row) => {
                        this.skip_heading(*row, cx);
                        // The panel follows the arrow keys, but only a click or
                        // Enter opens it.
                        let row = this.details.as_ref().map(|details| details.row.clone());
                        if row.is_some() && row != this.selected(cx) {
                            this.open_selected(window, cx);
                        }
                    }
                    _ => {}
                },
            ),
            cx.subscribe_in(&table, window, |this, _, clicked: &Clicked, window, cx| {
                let about = clicked.item.reference(&this.kind);
                if clicked.in_tab {
                    cx.emit(ListEvent::OpenTab {
                        about: about.into(),
                        is_shown: false,
                    });
                } else {
                    this.open(about, window, cx);
                }
                this.clicked = Some(clicked.clone());
            }),
            cx.subscribe(&table, |_, _, EditRow(about), cx| {
                cx.emit(ListEvent::Edit(about.clone()));
            }),
            cx.subscribe(&table, |this, _, _: &Sorted, cx| {
                this.update_table(cx, |_| {});
                this.remember(cx, |saved, now| saved.sort = now.sort);
            }),
            cx.observe_window_bounds(window, |this, _, cx| {
                if this.table.read(cx).delegate().is_held() {
                    this.update_table(cx, ResourceTable::release_widths);
                }
            }),
        ];
        let mut this = Self {
            kind,
            backend,
            cluster,
            kinds,
            namespaces,
            watched: BTreeMap::new(),
            state: WatchState::Loading,
            count: None,
            filter,
            selected_row: 0,
            table,
            details: None,
            clicked: None,
            panels: cx.new(|_| ResizableState::default()),
            _ticking: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(TICK).await;
                    let update = this.update(cx, |this: &mut Self, cx| {
                        this.show_usage(cx);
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
    pub fn details(&self) -> Option<&Entity<DetailsPane>> {
        self.details.as_ref().map(|details| &details.view)
    }

    pub fn kind(&self) -> &ResourceKind {
        &self.kind
    }

    /// Another page or tab comes to the front.
    pub fn leave(&mut self) {
        self.clicked = None;
    }

    /// Stops watching, but remembers what is on the page.
    pub fn pause(&mut self) {
        for watched in self.watched.values_mut() {
            watched._watching = None;
            watched._measuring = None;
            watched._counting = None;
        }
    }

    /// Watches again after a pause. The old items stay until the new ones are
    /// there.
    pub fn resume(&mut self, cx: &mut Context<Self>) {
        let places: Vec<_> = self.watched.keys().cloned().collect();
        for place in places {
            let new = self.watch(place.clone(), cx);
            if let Some(watched) = self.watched.get_mut(&place) {
                let old = std::mem::replace(watched, new);
                watched.items = old.items;
                watched.pods = old.pods;
                watched.usage = old.usage;
            }
        }
        self.watch_chosen(cx);
        self.show(cx);
    }

    fn is_about_pods(&self) -> bool {
        self.kind == ResourceKind::pod()
    }

    fn is_about_namespaces(&self) -> bool {
        self.kind == ResourceKind::namespace()
    }

    /// Shows what is in the chosen namespaces, or in all if there are none. The
    /// ones that were already on screen stay.
    pub fn watch_chosen(&mut self, cx: &mut Context<Self>) {
        let chosen = self.namespaces.read(cx).chosen(cx);
        let has_many = chosen.len() != 1;
        let places: Vec<_> = if chosen.is_empty() || !self.kind.is_namespaced {
            vec![None]
        } else {
            chosen.iter().cloned().map(Some).collect()
        };
        if places.iter().eq(self.watched.keys()) {
            return;
        }
        self.update_table(cx, |table| table.has_many_namespaces = has_many);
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
        let (backend, cluster, namespace) = (&self.backend, &self.cluster, place.as_deref());
        let measuring = (self.is_about_pods() || self.is_about_namespaces()).then(|| {
            let mut usage = backend.watch_usage(cluster, namespace);
            let measured = place.clone();
            cx.spawn(async move |this, cx| {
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
            })
        });
        let counting = self.is_about_namespaces().then(|| {
            let mut pods = backend.watch_pods(cluster, None);
            let counted = place.clone();
            cx.spawn(async move |this, cx| {
                while let Some(list) = pods.next().await {
                    let update = this.update(cx, |this, cx| {
                        if let Some(watched) = this.watched.get_mut(&counted) {
                            watched.pods = list;
                            this.show_usage(cx);
                        }
                    });
                    if update.is_err() {
                        return;
                    }
                }
            })
        });
        let watching = if self.is_about_pods() {
            let pods = backend.watch_pods(cluster, namespace);
            follow(place, pods, Item::Pod, cx)
        } else {
            let items = backend.watch_resources(cluster, &self.kind, namespace);
            follow(place, items, Item::Other, cx)
        };
        Watched {
            items: Vec::new(),
            state: WatchState::Loading,
            pods: WatchedList {
                items: Vec::new(),
                state: WatchState::Loading,
            },
            usage: WatchedList {
                items: Vec::new(),
                state: WatchState::Loading,
            },
            _watching: Some(watching),
            _measuring: measuring,
            _counting: counting,
        }
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        let watched = self.watched.values();
        self.state = WatchState::combine(watched.clone().map(|watched| &watched.state));
        let items: Vec<_> = watched.flat_map(|watched| watched.items.clone()).collect();
        self.count = match self.state {
            WatchState::Live | WatchState::Incomplete { .. } => Some(items.len()),
            // What was there before a pause.
            WatchState::Loading => self.count,
            // The last known ones.
            _ if !items.is_empty() => Some(items.len()),
            _ => self.count,
        };
        let is_loading = self.state == WatchState::Loading && items.is_empty();
        let empty_message = match self.count {
            Some(_) if self.kind.is_namespaced => {
                let place = self.namespaces.read(cx).place(cx);
                format!("No {} in {place}.", self.kind.noun()).into()
            }
            Some(_) => format!("No {} in this cluster.", self.kind.noun()).into(),
            None => SharedString::default(),
        };
        self.table.update(cx, |table, _| {
            let delegate = table.delegate_mut();
            delegate.is_loading = is_loading;
            delegate.empty_message = empty_message;
        });
        self.update_table(cx, |table| table.set_items(items));
    }

    fn show_usage(&mut self, cx: &mut Context<Self>) {
        let list = WatchedList::combine(self.watched.values().map(|watched| &watched.usage));
        let problem = problem_of(&list.state);
        if !self.is_about_namespaces() {
            self.update_table(cx, |table| {
                table.usage_problem = problem;
                table.set_usage(&list.items);
            });
            return;
        }
        let pods = WatchedList::combine(self.watched.values().map(|watched| &watched.pods));
        let is_known = !pods.items.is_empty() || pods.state == WatchState::Live;
        let totals = is_known.then(|| totals(&pods.items, &list.items, SystemTime::now()));
        self.update_table(cx, |table| {
            table.usage_problem = problem;
            table.pods_problem = problem_of(&pods.state);
            if let Some(totals) = totals {
                table.set_totals(totals);
            }
        });
    }

    fn update_table(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut ResourceTable)) {
        self.table.update(cx, |table, cx| {
            change(table.delegate_mut());
            // Keeps the same pod selected, also when its row moved.
            table.refresh(cx);
        });
        self.selected_row = self
            .table
            .read(cx)
            .selected_row()
            .unwrap_or(self.selected_row);
        cx.notify();
    }

    /// Remembers one part of how the list looks, for the next time.
    fn remember(&self, cx: &mut App, change: impl FnOnce(&mut ListSettings, ListSettings)) {
        let now = self.table.read(cx).delegate().settings().clone();
        remember_list(&self.kind, cx, |saved| change(saved, now));
    }

    fn change_columns(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut ResourceTable)) {
        self.update_table(cx, change);
        self.remember(cx, |saved, now| {
            saved.hidden = now.hidden;
            saved.widths = now.widths;
            // Hiding the column that it was sorted by changes that too.
            saved.sort = now.sort;
        });
    }

    /// The name column fills the space that the others leave. If it still did
    /// that while the user makes another column wider, the name would shrink
    /// and the divider would stay in its place, instead of following the
    /// pointer. So from the first press on, every column keeps its width.
    fn hold_column_widths(&mut self, cx: &mut Context<Self>) {
        let table = self.table.read(cx);
        if !table.delegate().is_held() && !table.delegate().is_compact {
            let widths = (0..).map_while(|column| table.col_width(column)).collect();
            self.update_table(cx, |table| table.hold_widths(widths));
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
            let next = if row < self.selected_row && row > 0 {
                row - 1
            } else {
                row + 1
            };
            self.table
                .update(cx, |table, cx| table.set_selected_row(next, cx));
        } else {
            self.selected_row = row;
        }
    }

    /// Shows the details in the panel next to the list. What matters about a
    /// namespace is what is in it, so that shows its pods.
    fn open(&mut self, about: ResourceRef, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_about_namespaces() {
            cx.emit(ListEvent::ShowPods(about.name));
            return;
        }
        let open = self.details.as_ref();
        if open.is_some_and(|details| details.view.read(cx).about(cx).is(&about)) {
            return;
        }
        self.details = Some(self.details_of(about, window, cx));
        self.update_table(cx, |table| table.is_compact = true);
    }

    fn details_of(
        &self,
        about: ResourceRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Details {
        let row = about.clone();
        let view = cx.new(|cx| {
            let (backend, cluster) = (&self.backend, &self.cluster);
            DetailsPane::new(backend, cluster, &self.kinds, about.into(), window, cx)
        });
        Details {
            _events: cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
                PaneEvent::Close => this.close(window, cx),
                PaneEvent::OpenInTab => this.move_to_tab(cx),
                PaneEvent::Edit(about) => {
                    this.move_to_tab(cx);
                    cx.emit(ListEvent::Edit(about.clone()));
                }
                PaneEvent::OpenTab { about, is_shown } => cx.emit(ListEvent::OpenTab {
                    about: about.clone(),
                    is_shown: *is_shown,
                }),
            }),
            row,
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

    pub fn items<'a>(&self, cx: &'a App) -> &'a [Item] {
        self.table.read(cx).delegate().items()
    }

    /// Goes to one item, wherever it is in the list.
    pub fn reveal(&mut self, about: ResourceRef, window: &mut Window, cx: &mut Context<Self>) {
        let row = self.table.read(cx).delegate().row_of(&about);
        self.open(about, window, cx);
        if let Some(row) = row {
            self.table
                .update(cx, |table, cx| table.set_selected_row(row, cx));
        }
    }

    pub fn open_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(about) = self.selected(cx) {
            self.open(about, window, cx);
        }
    }

    fn selected(&self, cx: &App) -> Option<ResourceRef> {
        let table = self.table.read(cx);
        let item = table.delegate().item(table.selected_row()?)?;
        Some(item.reference(&self.kind))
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
        let groupings = table.groupings();
        let columns = self.column_choice(cx);
        let this = cx.weak_entity();
        div()
            .h_flex()
            .flex_shrink_0()
            .h_12()
            .px_2()
            .gap_2()
            .child(
                // The sidebar has the whole name too.
                div()
                    .min_w_0()
                    .truncate()
                    .font_semibold()
                    .child(self.kind.title()),
            )
            .children(count.map(|count| {
                div()
                    .id("count")
                    .test_support()
                    .aria_label(count.clone())
                    .text_color(cx.theme().muted_foreground)
                    .child(count)
            }))
            .child(div().flex_1())
            .children(self.kind.is_namespaced.then(|| self.namespaces.clone()))
            .children((groupings.len() > 1).then(|| {
                Button::new("group-by")
                    .outline()
                    .small()
                    .label(format!("Group by: {}", grouping.name()))
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu, _, _| {
                        groupings.iter().fold(menu, |menu, option| {
                            let option = *option;
                            let this = this.clone();
                            let item = PopupMenuItem::new(option.name())
                                .checked(option == grouping)
                                .on_click(move |_, _, cx| {
                                    this.update(cx, |this, cx| {
                                        this.update_table(cx, |table| table.set_grouping(option));
                                        this.remember(cx, |saved, now| {
                                            saved.group_by = now.group_by;
                                        });
                                    })
                                    .ok();
                                });
                            menu.item(item)
                        })
                    })
            }))
            .child(columns)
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

    /// Stays open, to hide more than one.
    fn column_choice(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let table = self.table.read(cx).delegate();
        let choices = table.choices();
        let has_changed = table.has_changed_columns();
        let this = cx.weak_entity();
        Popover::new("columns")
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("choose-columns")
                    .outline()
                    .small()
                    .icon(IconName::Settings2)
                    .accessibility_label("Columns")
                    .tooltip("Choose columns"),
            )
            .content(move |_, _, _| {
                let boxes = choices
                    .iter()
                    .enumerate()
                    .map(|(index, (title, is_shown))| {
                        let (this, title) = (this.clone(), title.clone());
                        Checkbox::new(("column", index))
                            .label(title.clone())
                            .checked(*is_shown)
                            .on_click(move |is_shown, _, cx| {
                                this.update(cx, |this, cx| {
                                    this.change_columns(cx, |table| {
                                        table.show_column(&title, *is_shown);
                                    });
                                })
                                .ok();
                            })
                    });
                let this = this.clone();
                div().v_flex().gap_2().children(boxes).child(
                    Button::new("reset-columns")
                        .ghost()
                        .small()
                        .label("Reset columns")
                        .tooltip("Show all columns, with their usual widths")
                        .disabled(!has_changed)
                        .on_click(move |_, _, cx| {
                            this.update(cx, |this, cx| {
                                this.change_columns(cx, ResourceTable::reset_columns);
                            })
                            .ok();
                        }),
                )
            })
    }

    /// Says what is wrong, and whether the items on screen can be trusted.
    fn problem(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let (message, is_final) = match &self.state {
            WatchState::Loading | WatchState::Live => return None,
            WatchState::Reconnecting { message } => (message, false),
            WatchState::Stopped { message } | WatchState::Incomplete { message } => (message, true),
        };
        let is_incomplete = matches!(self.state, WatchState::Incomplete { .. });
        let noun = self.kind.noun();
        let title = match self.count {
            _ if is_incomplete => format!("Some {noun} are missing or out of date"),
            Some(_) => format!("These {noun} may be out of date"),
            None => format!("The {noun} could not be loaded"),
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
                    .accessibility_label(self.kind.title())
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

/// For a tooltip.
fn problem_of(state: &WatchState) -> Option<SharedString> {
    match state {
        WatchState::Loading | WatchState::Live => None,
        WatchState::Reconnecting { message }
        | WatchState::Stopped { message }
        | WatchState::Incomplete { message } => Some(upper(message).into()),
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

/// Keeps the items of one place up to date, as long as the task exists.
fn follow<T: Send + Sync + 'static>(
    place: Option<String>,
    mut watch: Watch<T>,
    item: fn(Arc<T>) -> Item,
    cx: &Context<ListView>,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        while let Some(list) = watch.next().await {
            let update = this.update(cx, |this, cx| {
                let Some(watched) = this.watched.get_mut(&place) else {
                    return;
                };
                // After a pause, old items are better than none.
                if list.state == WatchState::Live || !list.items.is_empty() {
                    watched.items = list.items.into_iter().map(item).collect();
                }
                watched.state = list.state;
                this.show(cx);
            });
            if update.is_err() {
                return;
            }
        }
    })
}
