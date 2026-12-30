use std::{collections::BTreeMap, rc::Rc};

use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    IntoElement, KeyBinding, ParentElement, Render, Role, SharedString, StyleRefinement, Styled,
    Subscription, Window, actions, assets,
    base::TestSupportExt,
    component::{
        ActiveTheme, Icon, IconName, Sizable, StyledExt,
        button::{Button, ButtonVariants},
        popover::Popover,
        sidebar::{Sidebar, SidebarCollapsible, SidebarMenu, SidebarMenuItem},
        status_bar::StatusBar,
        tab::{Tab, TabBar},
        tooltip::Tooltip,
    },
    div,
    prelude::*,
    px, rems,
};
use podsight_core::{Backend, Cluster, ResourceKind, WatchState};

use crate::{
    about::About,
    confirm::discard_edits,
    details_pane::{DetailsPane, PaneEvent},
    details_view::DetailsView,
    kind_groups::{KindGroup, group_kinds},
    kinds::Kinds,
    list_view::{ListEvent, ListView},
    menu::bind_in,
    namespace_list::Namespaces,
    namespace_picker::{NamespacePicker, Picked},
    palette::{Choice, Place},
    read_only::explanation,
    yaml_view::ReviewChanges,
};

actions!(
    podsight,
    [
        OpenDetails,
        CloseDetails,
        ClearLogs,
        GoBack,
        GoForward,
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
    // A text field uses the same keys to indent, and on Linux and Windows to
    // delete. That makes no sense in the details, unless the user edits something.
    for context in [KEY_CONTEXT, "Details && !Editing > Input"] {
        bind_in(cx, Some(context), "secondary-k", ClearLogs);
        bind_in(cx, Some(context), "secondary-[", GoBack);
        bind_in(cx, Some(context), "secondary-]", GoForward);
    }
    bind_in(cx, Some("Details && Editing"), "secondary-s", ReviewChanges);
}

/// One connected cluster: the sidebar, a page with a list for each kind of
/// resource, and tabs with details.
pub struct ClusterView {
    backend: Rc<Backend>,
    cluster: Cluster,
    namespaces: Entity<NamespacePicker>,
    kinds: Entity<Kinds>,
    /// The pages that were opened so far, by the key of their kind. The one
    /// with pods is always there and always current, because the strip with
    /// workspaces shows whether something is wrong.
    pages: BTreeMap<String, Page>,
    /// The key of the page on screen, or behind the tab in front.
    page: String,
    /// Details that have the whole page. They stay current in the background.
    tabs: Vec<Details>,
    /// The place of the tab on screen. Without one, it is the page with a list.
    front: Option<usize>,
    /// Gets the focus when the user clicks next to everything else.
    focus: FocusHandle,
    _subscriptions: [Subscription; 3],
}

struct Page {
    view: Entity<ListView>,
    _subscriptions: [Subscription; 2],
}

struct Details {
    view: Entity<DetailsPane>,
    _subscriptions: [Subscription; 2],
}

#[derive(Clone)]
pub enum ClusterEvent {
    /// The user wants to choose another cluster.
    Switch,
    /// Connect to the same context again, and show the same things.
    Reconnect { context: String, shown: Shown },
}

impl EventEmitter<ClusterEvent> for ClusterView {}

/// What to show after connecting.
#[derive(Clone)]
pub struct Shown {
    pub kind: ResourceKind,
    pub namespaces: Namespaces,
    /// Otherwise the user allowed changes, or kind made the cluster.
    pub is_read_only: bool,
}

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
        shown: Shown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cluster.set_read_only(shown.is_read_only);
        let chosen = shown.namespaces;
        let namespaces = cx.new(|cx| NamespacePicker::new(&backend, &cluster, chosen, window, cx));
        let kinds = cx.new(|cx| Kinds::new(backend.clone(), cluster.clone(), cx));
        let mut this = Self {
            _subscriptions: [
                cx.subscribe_in(
                    &namespaces,
                    window,
                    |this, _, event: &Picked, window, cx| {
                        if event.is_done {
                            // Back to the list, so the arrow keys work on it.
                            this.focus_handle(cx).focus(window, cx);
                        }
                        // The others do this when they are opened again.
                        let pods = this.pods().clone();
                        for page in [&pods, &this.page().clone()] {
                            page.update(cx, ListView::watch_chosen);
                        }
                    },
                ),
                cx.observe_window_activation(window, |this, window, cx| {
                    if window.is_window_active() {
                        this.kinds.update(cx, Kinds::ask_if_old);
                    }
                }),
                cx.observe(&kinds, |_, _, cx| cx.notify()),
            ],
            backend,
            cluster,
            namespaces,
            kinds,
            pages: BTreeMap::new(),
            page: ResourceKind::pod().key(),
            tabs: Vec::new(),
            front: None,
            focus: cx.focus_handle(),
        };
        this.add_page(&ResourceKind::pod(), window, cx);
        this.bring_page(&shown.kind, window, cx);
        this
    }

    fn add_page(&mut self, kind: &ResourceKind, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|cx| {
            let (backend, cluster) = (self.backend.clone(), self.cluster.clone());
            let namespaces = self.namespaces.clone();
            let kinds = self.kinds.clone();
            ListView::new(
                kind.clone(),
                backend,
                cluster,
                kinds,
                namespaces,
                window,
                cx,
            )
        });
        let page = Page {
            _subscriptions: [
                cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
                    ListEvent::MoveToTab(view) => this.move_to_tab(view, window, cx),
                    ListEvent::OpenTab { about, is_shown } => {
                        this.open_tab(about, *is_shown, window, cx);
                    }
                    ListEvent::Edit(about) => {
                        this.edit(&about.clone().into(), window, cx);
                    }
                    ListEvent::ShowPods(namespace) => {
                        let chosen = Namespaces::from([namespace.clone()]);
                        this.namespaces
                            .update(cx, |namespaces, cx| namespaces.choose(chosen, cx));
                        this.show_page(&ResourceKind::pod(), window, cx);
                    }
                    ListEvent::Reconnect => {
                        let shown = Shown {
                            kind: this.page().read(cx).kind().clone(),
                            namespaces: this.namespaces.read(cx).chosen(cx).clone(),
                            is_read_only: this.cluster.is_read_only(),
                        };
                        let context = this.cluster.context().to_owned();
                        this.leave(ClusterEvent::Reconnect { context, shown }, window, cx);
                    }
                }),
                // For the status bar and the strip with workspaces.
                cx.observe(&view, |_, _, cx| cx.notify()),
            ],
            view,
        };
        self.pages.insert(kind.key(), page);
    }

    /// Shows the list of a kind. Only the one on screen is kept current, and
    /// the pods, because a cluster can have a hundred kinds.
    fn show_page(&mut self, kind: &ResourceKind, window: &mut Window, cx: &mut Context<Self>) {
        self.bring_page(kind, window, cx);
        self.show_tab(None, window, cx);
    }

    /// Doesn't take the focus.
    fn bring_page(&mut self, kind: &ResourceKind, window: &mut Window, cx: &mut Context<Self>) {
        let (key, pods) = (kind.key(), ResourceKind::pod().key());
        if key != self.page {
            if self.page != pods {
                self.page().clone().update(cx, |page, _| page.pause());
            }
            if !self.pages.contains_key(&key) {
                self.add_page(kind, window, cx);
            } else if key != pods {
                self.pages[&key].view.update(cx, ListView::resume);
            }
            self.page = key;
        }
    }

    /// Everything that the palette can go to in this cluster.
    pub fn choices(&self, cx: &App) -> Vec<Choice> {
        let mut choices = Vec::new();
        for (place, tab) in self.tabs.iter().enumerate() {
            let about = tab.view.read(cx).about(cx);
            let (name, what) = (about.name().to_owned(), about.what_and_where());
            choices.push(Choice::new(Place::Tab(place), name, what));
        }
        let mut groups = group_kinds(self.kinds.read(cx).all());
        groups.reverse();
        // Goes through them in the order of the sidebar.
        while let Some(group) = groups.pop() {
            choices.extend(group.kinds.into_iter().map(|kind| {
                let (title, about) = (kind.title(), kind.group.clone());
                let about = if kind.is_custom() {
                    about
                } else {
                    String::new()
                };
                Choice::new(Place::Page(kind), title, about)
            }));
            groups.extend(group.groups.into_iter().rev());
        }
        // Without their pages, nobody knows which ones there are.
        for page in self.pages.values() {
            let page = page.view.read(cx);
            if *page.kind() == ResourceKind::namespace() {
                continue;
            }
            choices.extend(page.items(cx).iter().map(|item| {
                let about = item.reference(page.kind());
                let what = About::from(about.clone()).what_and_where();
                Choice::new(Place::Resource(about), item.name().to_owned(), what)
            }));
        }
        let all = Choice::new(Place::Namespace(None), "All namespaces", "");
        choices.push(all);
        choices.extend(
            self.namespaces
                .read(cx)
                .names(cx)
                .map(|name| Choice::new(Place::Namespace(Some(name.clone())), name.clone(), "")),
        );
        choices
    }

    pub fn go_to(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        match place {
            Place::Tab(place) => self.show_tab(Some(place), window, cx),
            Place::Page(kind) => self.show_page(&kind, window, cx),
            Place::Resource(about) => {
                self.show_page(&about.kind, window, cx);
                self.page()
                    .clone()
                    .update(cx, |page, cx| page.reveal(about, window, cx));
            }
            Place::Namespace(name) => {
                let chosen = Namespaces::from_iter(name);
                self.namespaces
                    .update(cx, |namespaces, cx| namespaces.choose(chosen, cx));
                self.show_tab(None, window, cx);
            }
            // The strip does this.
            Place::Workspace(_) => {}
        }
    }

    fn page(&self) -> &Entity<ListView> {
        &self.pages[&self.page].view
    }

    fn pods(&self) -> &Entity<ListView> {
        &self.pages[&ResourceKind::pod().key()].view
    }

    pub fn cluster_name(&self) -> SharedString {
        self.cluster.context().into()
    }

    pub fn summary(&self, cx: &App) -> Summary {
        Summary {
            needs_attention: self.pods().read(cx).needs_attention(cx),
            is_stopped: matches!(self.pods().read(cx).state(), WatchState::Stopped { .. }),
        }
    }

    fn add_tab(&mut self, view: Entity<DetailsPane>, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.push(Details {
            _subscriptions: [
                cx.subscribe_in(&view, window, |this, view, event, window, cx| match event {
                    PaneEvent::Close => {
                        let place = this.tabs.iter().position(|tab| tab.view == *view);
                        if let Some(place) = place {
                            this.close_tab_at(place, window, cx);
                        }
                    }
                    // It is one already.
                    PaneEvent::OpenInTab | PaneEvent::Edit(_) => {}
                    PaneEvent::OpenTab { about, is_shown } => {
                        this.open_tab(about, *is_shown, window, cx);
                    }
                }),
                // A tab shows whether something needs attention.
                cx.observe(&view, |_, _, cx| cx.notify()),
            ],
            view,
        });
    }

    /// The panel's view becomes the tab, so everything in it stays as it was.
    fn move_to_tab(
        &mut self,
        view: &Entity<DetailsPane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = view.read(cx);
        // Another tab for the same thing doesn't have the way that led here.
        let place = (!pane.has_history()).then(|| self.tab_of(pane.about(cx), cx));
        let place = place.flatten().unwrap_or_else(|| {
            self.add_tab(view.clone(), window, cx);
            self.tabs.len() - 1
        });
        self.show_tab(Some(place), window, cx);
    }

    /// Without `is_shown`, the page on screen stays in front, so the user can
    /// open several.
    fn open_tab(
        &mut self,
        about: &About,
        is_shown: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab_of(about, cx).is_none() {
            let view = cx.new(|cx| {
                let (backend, cluster) = (&self.backend, &self.cluster);
                DetailsPane::new(backend, cluster, &self.kinds, about.clone(), window, cx)
            });
            self.add_tab(view, window, cx);
            cx.notify();
        }
        if is_shown {
            self.show_tab(self.tab_of(about, cx), window, cx);
        }
    }

    /// Edits something in a tab, which can be the one in front.
    fn edit(&mut self, about: &About, window: &mut Window, cx: &mut Context<Self>) {
        let front = self.front.map(|place| self.tabs[place].view.clone());
        if front.is_none_or(|front| front.read(cx).about(cx) != about) {
            self.open_tab(about, true, window, cx);
        }
        if let Some(place) = self.front {
            let view = self.tabs[place].view.clone();
            view.update(cx, |view, cx| view.edit(window, cx));
        }
    }

    /// What the user edited and didn't send to the cluster yet.
    pub fn unsent(&self, cx: &App) -> Vec<String> {
        let tabs = self.tabs.iter().map(|tab| tab.view.read(cx));
        let changed = tabs.filter(|tab| tab.has_changes(cx));
        changed.map(|tab| tab.about(cx).kind_and_name()).collect()
    }

    /// Asks first if something would get lost.
    fn leave(&self, event: ClusterEvent, window: &mut Window, cx: &mut Context<Self>) {
        let unsent = self.unsent(cx);
        if unsent.is_empty() {
            cx.emit(event);
            return;
        }
        let this = cx.weak_entity();
        let leave = move |_: &mut Window, cx: &mut App| {
            this.update(cx, |_, cx| cx.emit(event.clone())).ok();
        };
        discard_edits(&unsent, leave, window, cx);
    }

    fn tab_of(&self, about: &About, cx: &App) -> Option<usize> {
        let mut tabs = self.tabs.iter();
        tabs.position(|tab| tab.view.read(cx).about(cx) == about)
    }

    fn show_tab(&mut self, place: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.front = place.filter(|place| *place < self.tabs.len());
        self.page().clone().update(cx, |page, _| page.leave());
        if let Some(place) = self.front {
            self.tabs[place].view.update(cx, DetailsPane::become_tab);
        }
        self.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Searches where the user is: in the details, or else in the list.
    fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.visible_details(cx).cloned();
        let view = view.filter(|view| self.front.is_some() || view.read(cx).has_focus(window, cx));
        let view = view.map(|pane| pane.read(cx).view().clone());
        if view.is_some_and(|view| view.update(cx, DetailsView::search)) {
            return;
        }
        if self.front.is_none() {
            self.page()
                .clone()
                .update(cx, |page, cx| page.search(window, cx));
        }
    }

    /// The details that the user looks at, in a tab or next to the list.
    fn visible_details<'a>(&'a self, cx: &'a App) -> Option<&'a Entity<DetailsPane>> {
        match self.front {
            Some(place) => self.tabs.get(place).map(|tab| &tab.view),
            None => self.page().read(cx).details(),
        }
    }

    /// Goes around, with the page with a list as the first one.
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
        let view = &self.tabs[place].view;
        if !view.read(cx).has_changes(cx) {
            self.remove_tab(place, window, cx);
            return;
        }
        let name = view.read(cx).about(cx).kind_and_name();
        let (this, view) = (cx.weak_entity(), view.clone());
        let close = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| {
                let place = this.tabs.iter().position(|tab| tab.view == view);
                if let Some(place) = place {
                    this.remove_tab(place, window, cx);
                }
            })
            .ok();
        };
        discard_edits(&[name], close, window, cx);
    }

    fn remove_tab(&mut self, place: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.remove(place);
        // Closing the one in front shows the one before it, and in the end the
        // page with a list.
        let front = match self.front {
            Some(front) if front >= place => front.checked_sub(1),
            front => front,
        };
        self.show_tab(front, window, cx);
    }

    fn tab_bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let tabs = self.tabs.iter().enumerate().map(|(place, tab)| {
            let view = tab.view.read(cx);
            let needs_attention = view.view().read(cx).needs_attention();
            let about = view.about(cx);
            let name = SharedString::from(about.name().to_owned());
            let hint = about.hint();
            let mut label = name.to_string();
            if let Some(hint) = &hint {
                label = format!("{label}, {hint}");
            }
            if needs_attention {
                label.push_str(", needs attention");
            }
            let is_container = about.container.is_some();
            let id = SharedString::from(format!("tab-{name}"));
            let about = format!("{name}, {}", about.what_and_where());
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
                        .child(
                            div()
                                .when(is_container, Styled::flex_shrink_0)
                                .min_w_0()
                                .truncate()
                                .child(name.clone()),
                        )
                        .children(hint.map(|hint| {
                            div()
                                // The name of a pod can be long.
                                .when(!is_container, Styled::flex_shrink_0)
                                .min_w_0()
                                .truncate()
                                .text_color(cx.theme().muted_foreground)
                                .child(hint)
                        }))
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
        let list = SharedString::from(self.page().read(cx).kind().title());
        TabBar::new("tabs")
            .child(
                Tab::new().aria_label(list.clone()).child(
                    div()
                        .id("tab-list")
                        .test_support()
                        .aria_label(list.clone())
                        .child(list),
                ),
            )
            .children(tabs)
            .selected_index(self.front.map_or(0, |place| place + 1))
            .on_click(cx.listener(|this, place: &usize, window, cx| {
                this.show_tab(place.checked_sub(1), window, cx);
            }))
    }

    fn status(&self, cx: &App) -> (SharedString, IconName) {
        let state = match self.front {
            Some(place) => self.tabs[place].view.read(cx).state(cx),
            None => self.page().read(cx).state(),
        };
        match state {
            WatchState::Loading => ("Loading…".into(), IconName::LoaderCircle),
            WatchState::Live => ("Live".into(), IconName::CircleCheck),
            WatchState::Reconnecting { .. } => ("Reconnecting…".into(), IconName::LoaderCircle),
            WatchState::Stopped { .. } => ("Not updating".into(), IconName::TriangleAlert),
            WatchState::Incomplete { .. } => ("Partly live".into(), IconName::TriangleAlert),
        }
    }

    fn sidebar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let context = self.cluster_name();
        let kinds = self.kinds.read(cx);
        Sidebar::new("sidebar")
            .collapsible(SidebarCollapsible::None)
            // Fits PersistentVolumeClaims.
            .w(px(244.))
            .header(
                div()
                    .v_flex()
                    .w_full()
                    .items_start()
                    .child(
                        div()
                            .h_flex()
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
                                    .flex_1()
                                    .min_w_0()
                                    .text_lg()
                                    .font_semibold()
                                    .child(context),
                            )
                            .child(
                                Button::new("switch-cluster")
                                    .ghost()
                                    .small()
                                    .icon(IconName::ChevronsUpDown)
                                    .accessibility_label("Switch cluster")
                                    .tooltip("Switch cluster")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.leave(ClusterEvent::Switch, window, cx);
                                    })),
                            ),
                    )
                    .child(self.lock(cx)),
            )
            .child(
                SidebarMenu::new().children(
                    group_kinds(kinds.all())
                        .into_iter()
                        .map(|group| self.sidebar_group(group, true, cx)),
                ),
            )
            .when_some(kinds.problem().cloned(), |sidebar, problem| {
                sidebar.footer(
                    div()
                        .v_flex()
                        .items_start()
                        .gap_2()
                        .text_sm()
                        .child(
                            div()
                                .id("kinds-problem")
                                .test_support()
                                .aria_label(problem.clone())
                                .child(format!("Only pods can be shown: {problem}")),
                        )
                        .child(
                            Button::new("find-kinds")
                                .outline()
                                .small()
                                .label("Try again")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.kinds.update(cx, Kinds::ask);
                                })),
                        ),
                )
            })
    }

    /// Says whether anything can be changed here, on every page.
    fn lock(&self, cx: &Context<Self>) -> AnyElement {
        let button = Button::new("lock")
            .ghost()
            .xsmall()
            .compact()
            // Lines the icon up with the name.
            .ml(rems(-0.25))
            .text_color(cx.theme().muted_foreground);
        if self.cluster.is_read_only() {
            let cluster = self.cluster.clone();
            let button = button.icon(assets::IconName::Lock).label("Read-only");
            return Popover::new("lock-explanation")
                .trigger(button)
                .content(move |_, _, cx| {
                    let popover = cx.weak_entity();
                    let close = move |window: &mut Window, cx: &mut App| {
                        popover
                            .update(cx, |popover, cx| popover.dismiss(window, cx))
                            .ok();
                    };
                    explanation(&cluster, close, cx)
                })
                .into_any_element();
        }
        button
            .icon(assets::IconName::LockOpen)
            .label("Changes allowed")
            .tooltip("PodSight asks before each change. Click to make this read-only.")
            .on_click(cx.listener(|this, _, _, cx| {
                this.cluster.set_read_only(true);
                cx.notify();
            }))
            .into_any_element()
    }

    fn sidebar_group(
        &self,
        group: KindGroup,
        is_open: bool,
        cx: &Context<Self>,
    ) -> SidebarMenuItem {
        let kinds = group.kinds.into_iter().map(|kind| {
            let is_active = self.front.is_none() && kind.key() == self.page;
            SidebarMenuItem::new(kind.title())
                .id(SharedString::from(kind.key()))
                .active(is_active)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show_page(&kind, window, cx);
                }))
        });
        let groups = group.groups.into_iter();
        SidebarMenuItem::new(group.title.clone())
            .id(SharedString::from(group.title))
            .label_style(StyleRefinement::default().text_color(cx.theme().muted_foreground))
            .default_open(is_open)
            .click_to_toggle(true)
            .children(kinds)
            .children(groups.map(|group| self.sidebar_group(group, false, cx)))
    }
}

impl Focusable for ClusterView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.front {
            Some(place) => self.tabs[place].view.focus_handle(cx),
            None => self.page().focus_handle(cx),
        }
    }
}

impl Render for ClusterView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (status, status_icon) = self.status(cx);
        let page = match self.front {
            Some(place) => div().child(self.tabs[place].view.clone()),
            None => div().child(self.page().clone()),
        };

        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &OpenDetails, window, cx| {
                let page = this.page().clone();
                page.update(cx, |page, cx| page.open_selected(window, cx));
            }))
            .on_action(cx.listener(|this, _: &CloseDetails, window, cx| {
                let page = this.page().clone();
                if this.front.is_none() && page.read(cx).details().is_some() {
                    page.update(cx, |page, cx| page.close(window, cx));
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &Search, window, cx| this.search(window, cx)))
            .on_action(cx.listener(|this, _: &ClearLogs, window, cx| {
                let view = this.visible_details(cx);
                let view = view.map(|pane| pane.read(cx).view().clone());
                if !view.is_some_and(|view| view.update(cx, |view, cx| view.clear_logs(window, cx)))
                {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &GoBack, window, cx| {
                match this.visible_details(cx).cloned() {
                    Some(pane) => pane.update(cx, |pane, cx| pane.go_back(window, cx)),
                    None => cx.propagate(),
                }
            }))
            .on_action(cx.listener(|this, _: &GoForward, window, cx| {
                match this.visible_details(cx).cloned() {
                    Some(pane) => pane.update(cx, |pane, cx| pane.go_forward(window, cx)),
                    None => cx.propagate(),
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
