use std::{cmp::Reverse, collections::BTreeSet, sync::Arc, time::SystemTime};

use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    ParentElement, Render, Role, ScrollHandle, SharedString, Styled, Subscription, Task, Window,
    base::TestSupportExt,
    component::{
        ActiveTheme, Icon, IconName, StyledExt,
        alert::Alert,
        scroll::ScrollableElement,
        tab::{Tab, TabBar},
    },
    div,
    prelude::*,
};
use podsight_core::{
    Container, Content, Health, Link, Manifest, PodDetails, PodEvent, PodFilter, PodRow, PodUsage,
    ResourceDetails, ResourceKind, ResourceRow, Watch, WatchState, WatchedList, newest_first,
};

use crate::{
    about::About,
    actions::Actions,
    event_row::event_row,
    log_view::LogView,
    overview::section,
    shared::Shared,
    text::LINE_HEIGHT,
    yaml_view::{WantsEdit, YamlView},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    Overview,
    Logs,
    /// What someone gave to Helm.
    Values,
    Yaml,
}

impl Page {
    /// Only pods write logs, so a workload has those of its pods.
    fn all(about: &About) -> &'static [Self] {
        if about.container.is_some() {
            &[Self::Overview, Self::Logs]
        } else if about.resource.kind == ResourceKind::pod() || about.resource.kind.is_workload() {
            &[Self::Overview, Self::Logs, Self::Yaml]
        } else if about.resource.kind == ResourceKind::release() {
            &[Self::Overview, Self::Values, Self::Yaml]
        } else {
            &[Self::Overview, Self::Yaml]
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Logs => "Logs",
            Self::Values => "Values",
            Self::Yaml => "YAML",
        }
    }
}

/// Everything about one resource. What is special about pods is in
/// `pod_overview.rs`.
pub struct DetailsView {
    pub(crate) shared: Shared,
    about: About,
    /// The last known ones, also after it was deleted.
    details: Option<Details>,
    pub(crate) is_deleted: bool,
    state: WatchState,
    /// Missing until it is known which resource has this name.
    pub(crate) events: Option<Related<PodEvent, String>>,
    /// Those that a Service, a workload or a node is about.
    pub(crate) pods: Option<Related<PodRow, PodFilter>>,
    /// Those that a CronJob made, the last one first.
    pub(crate) jobs: Option<Related<ResourceRow, String>>,
    /// To see whether those of an Ingress exist.
    pub(crate) services: Option<Related<ResourceRow>>,
    /// The values of a Secret that the user wants to see.
    pub(crate) revealed: BTreeSet<String>,
    /// The containers that the user wants to know more about.
    pub(crate) expanded: BTreeSet<String>,
    /// Only pods have this.
    pub(crate) usage: WatchedList<PodUsage>,
    page: Page,
    /// Loaded when the user first opens them. They stay current after that.
    pub(crate) logs: Option<Entity<LogView>>,
    values: Option<Yaml>,
    yaml: Option<Yaml>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _watching: Task<()>,
    _measuring: Option<Task<()>>,
    _shared_changed: [Subscription; 2],
}

struct Yaml {
    view: Entity<YamlView>,
    _subscriptions: [Subscription; 2],
}

enum Details {
    Pod(Arc<PodDetails>),
    Other(Arc<ResourceDetails>),
}

impl Details {
    fn uid(&self) -> &str {
        match self {
            Self::Pod(pod) => &pod.uid,
            Self::Other(other) => &other.uid,
        }
    }
}

/// A list that belongs to the resource, such as its events.
pub(crate) struct Related<T, About = ()> {
    /// Another one needs another list.
    about: About,
    pub list: WatchedList<T>,
    _watching: Task<()>,
}

impl<T: Send + Sync + 'static, About> Related<T, About> {
    /// `change` puts a new list in its place.
    fn new(
        about: About,
        mut watch: Watch<T>,
        change: fn(&mut DetailsView, WatchedList<T>),
        cx: &Context<DetailsView>,
    ) -> Self {
        Self {
            about,
            list: WatchedList {
                items: Vec::new(),
                state: WatchState::Loading,
            },
            _watching: cx.spawn(async move |this, cx| {
                while let Some(list) = watch.next().await {
                    let update = this.update(cx, |this, cx| {
                        change(this, list);
                        cx.notify();
                    });
                    if update.is_err() {
                        return;
                    }
                }
            }),
        }
    }

    /// The items, once they are known.
    pub fn known(&self) -> Option<&[Arc<T>]> {
        let is_known = match self.list.state {
            WatchState::Live | WatchState::Incomplete { .. } => true,
            WatchState::Reconnecting { .. } => !self.list.items.is_empty(),
            WatchState::Loading | WatchState::Stopped { .. } => false,
        };
        is_known.then_some(&self.list.items)
    }
}

/// The user clicked on a link to another resource.
pub struct Follow {
    pub to: About,
    pub target: Target,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// In place of these details, with a way back.
    Here,
    Tab,
    /// Without showing it.
    BackgroundTab,
}

impl EventEmitter<Follow> for DetailsView {}
impl EventEmitter<WantsEdit> for DetailsView {}

impl DetailsView {
    pub fn new(shared: &Shared, about: About, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let resource = &about.resource;
        let Shared {
            backend,
            cluster,
            kinds,
            forwards,
        } = shared;
        let (watching, measuring) = if resource.kind == ResourceKind::pod() {
            let pods = backend.watch_pod(cluster, &resource.namespace, &resource.name);
            let mut usage = backend.watch_pod_usage(cluster, &resource.namespace, &resource.name);
            let measuring = cx.spawn(async move |this, cx| {
                while let Some(list) = usage.next().await {
                    let update = this.update(cx, |this: &mut Self, cx| {
                        this.usage = list;
                        cx.notify();
                    });
                    if update.is_err() {
                        return;
                    }
                }
            });
            (follow(pods, Details::Pod, window, cx), Some(measuring))
        } else {
            let others = backend.watch_resource(cluster, resource);
            (follow(others, Details::Other, window, cx), None)
        };
        Self {
            _shared_changed: [
                cx.observe(kinds, |_, _, cx| cx.notify()),
                cx.observe(forwards, |_, _, cx| cx.notify()),
            ],
            shared: shared.clone(),
            about,
            details: None,
            is_deleted: false,
            state: WatchState::Loading,
            events: None,
            pods: None,
            jobs: None,
            services: None,
            revealed: BTreeSet::new(),
            expanded: BTreeSet::new(),
            usage: WatchedList {
                items: Vec::new(),
                state: WatchState::Loading,
            },
            page: Page::Overview,
            logs: None,
            values: None,
            yaml: None,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            _watching: watching,
            _measuring: measuring,
        }
    }

    /// Takes over what the cluster says now. Without details, there is no such
    /// resource, or not anymore.
    fn receive(
        &mut self,
        state: WatchState,
        details: Option<Details>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // While loading, an empty list says nothing yet.
        self.is_deleted = match state {
            WatchState::Live => details.is_none(),
            _ => self.is_deleted && details.is_none(),
        };
        let was_live = self.state == WatchState::Live;
        self.state = state;
        // After a sleep of the computer, a dead connection looks the same as a
        // container that writes nothing.
        if let Some(logs) = &self.logs
            && !was_live
            && self.state == WatchState::Live
        {
            logs.read(cx).resume();
        }
        if let Some(details) = details {
            // Kubernetes knows nothing about releases.
            if self.about.resource.kind != ResourceKind::release() {
                self.watch_events(details.uid(), cx);
            }
            self.update_logs(&details, window, cx);
            if let Details::Other(other) = &details {
                self.watch_pods(other.pods.as_ref(), cx);
                if self.about.resource.kind.key() == "cronjobs.batch" {
                    self.watch_jobs(&other.uid, cx);
                }
                if matches!(other.content, Some(Content::Ingress(_))) {
                    self.watch_services(cx);
                }
            }
            self.details = Some(details);
        }
        cx.notify();
    }

    pub fn about(&self) -> &About {
        &self.about
    }

    pub fn page(&self) -> Page {
        self.page
    }

    pub fn state(&self) -> &WatchState {
        &self.state
    }

    pub fn needs_attention(&self) -> bool {
        let needs_attention = match &self.details {
            Some(Details::Pod(pod)) => match &self.about.container {
                Some(name) => {
                    let container = pod.container(name);
                    container.is_some_and(|it| it.status().0 == Health::NeedsAttention)
                }
                None => pod.row.needs_attention(SystemTime::now()),
            },
            Some(Details::Other(other)) => {
                other.row.health(SystemTime::now()) == Some(Health::NeedsAttention)
            }
            None => false,
        };
        !self.is_deleted && needs_attention
    }

    /// Switches between the pages of the same resource.
    pub fn open(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != page {
            self.page = page;
            self.show_page(window, cx);
        }
    }

    /// Opens the YAML and lets the user change it.
    pub fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Page::Yaml, window, cx);
        if let Some(yaml) = &self.yaml {
            yaml.view.update(cx, |view, cx| view.edit(window, cx));
        }
    }

    /// Whether the user can type in the page on screen.
    pub fn is_editing(&self, cx: &App) -> bool {
        let yaml = self.yaml.as_ref().filter(|_| self.page == Page::Yaml);
        yaml.is_some_and(|yaml| yaml.view.read(cx).is_editing())
    }

    /// Whether something gets lost when this goes away.
    pub fn has_changes(&self, cx: &App) -> bool {
        let yaml = self.yaml.as_ref();
        yaml.is_some_and(|yaml| yaml.view.read(cx).has_changes())
    }

    /// Starts to search in the page on screen. Returns whether that is possible.
    pub fn search(&mut self, cx: &mut Context<Self>) -> bool {
        let yaml = match self.page {
            Page::Overview => return false,
            Page::Logs => {
                let logs = self.logs.as_ref();
                return logs.map(|it| it.update(cx, LogView::search)).is_some();
            }
            Page::Values => &self.values,
            Page::Yaml => &self.yaml,
        };
        let yaml = yaml.as_ref();
        yaml.map(|it| it.view.update(cx, YamlView::search))
            .is_some()
    }

    /// Returns whether there are logs on screen.
    pub fn clear_logs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let logs = self.logs.as_ref().filter(|_| self.page == Page::Logs);
        if let Some(logs) = logs {
            logs.update(cx, |logs, cx| logs.clear(window, cx));
        }
        logs.is_some()
    }

    fn show_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Logs && self.logs.is_none() {
            let only = self.about.container.clone();
            let logs = LogView::new;
            let logs =
                cx.new(|cx| logs(&self.shared.backend, &self.shared.cluster, only, window, cx));
            self.logs = Some(logs);
            if let Some(details) = &self.details {
                self.update_logs(details, window, cx);
            }
        }
        let (backend, cluster) = (&self.shared.backend, &self.shared.cluster);
        let about = &self.about.resource;
        if self.page == Page::Values && self.values.is_none() {
            let values = backend.watch_values(cluster, about);
            self.values = Some(self.yaml(values, window, cx));
        } else if self.page == Page::Yaml && self.yaml.is_none() {
            let manifests = backend.watch_manifest(cluster, about);
            self.yaml = Some(self.yaml(manifests, window, cx));
        }
        // What had the focus may be gone, and then shortcuts stop working. The
        // focus also decides what the shortcut to search is about.
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn yaml(&self, watch: Watch<Manifest>, window: &mut Window, cx: &mut Context<Self>) -> Yaml {
        let (backend, cluster) = (self.shared.backend.clone(), self.shared.cluster.clone());
        let actions = Actions::new(backend, cluster, self.shared.kinds.clone());
        let about = &self.about.resource;
        let view = cx.new(|cx| YamlView::new(actions, about, watch, window, cx));
        Yaml {
            _subscriptions: [
                cx.subscribe(&view, |_, _, _: &WantsEdit, cx| cx.emit(WantsEdit)),
                // The arrows depend on whether there are changes.
                cx.observe(&view, |_, _, cx| cx.notify()),
            ],
            view,
        }
    }

    /// Tells the logs whose they are.
    fn update_logs(&self, details: &Details, window: &mut Window, cx: &mut Context<Self>) {
        let Some(logs) = &self.logs else {
            return;
        };
        logs.update(cx, |logs, cx| match details {
            Details::Pod(pod) => logs.set_pods(vec![pod.clone()], window, cx),
            Details::Other(other) => {
                if let Some(filter) = &other.pods {
                    logs.read_workload(filter, window, cx);
                }
            }
        });
    }

    fn page_bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (page, all) = (self.page, Page::all(&self.about));
        TabBar::new("pages")
            .underline()
            .flex_shrink_0()
            .px_3()
            .children(all.iter().map(|page| {
                Tab::new().aria_label(page.name()).child(
                    div()
                        .id(page.name())
                        .test_support()
                        .aria_label(page.name())
                        .child(page.name()),
                )
            }))
            .selected_index(all.iter().position(|it| *it == page).unwrap_or(0))
            .on_click(cx.listener(|this, place: &usize, window, cx| {
                this.open(all[*place], window, cx);
            }))
    }

    fn watch_events(&mut self, uid: &str, cx: &Context<Self>) {
        if self.events.as_ref().is_some_and(|it| it.about == uid) {
            return;
        }
        // Someone may have put other values in it.
        self.revealed.clear();
        let watch =
            self.shared
                .backend
                .watch_events(&self.shared.cluster, &self.about.resource, uid);
        let change = |this: &mut Self, mut list: WatchedList<PodEvent>| {
            if this.about.container.is_some() {
                list.items.retain(|it| it.container == this.about.container);
            }
            list.items = newest_first(list.items);
            if let Some(events) = &mut this.events {
                events.list = list;
            }
        };
        self.events = Some(Related::new(uid.to_owned(), watch, change, cx));
    }

    fn watch_pods(&mut self, filter: Option<&PodFilter>, cx: &Context<Self>) {
        if self.pods.as_ref().map(|it| &it.about) == filter {
            return;
        }
        self.pods = filter.map(|filter| {
            let watch = self
                .shared
                .backend
                .watch_pods_of(&self.shared.cluster, filter);
            let change = |this: &mut Self, list| {
                if let Some(pods) = &mut this.pods {
                    pods.list = list;
                }
            };
            Related::new(filter.clone(), watch, change, cx)
        });
    }

    fn watch_jobs(&mut self, uid: &str, cx: &Context<Self>) {
        if self.jobs.as_ref().is_some_and(|it| it.about == uid) {
            return;
        }
        let namespace = Some(&*self.about.resource.namespace);
        let watch = self.shared.backend.watch_resources(
            &self.shared.cluster,
            &ResourceKind::job(),
            namespace,
        );
        let change = |this: &mut Self, mut list: WatchedList<ResourceRow>| {
            if let Some(jobs) = &mut this.jobs {
                list.items.retain(|job| job.is_made_by(&jobs.about));
                list.items.sort_by_key(|job| Reverse(job.created));
                jobs.list = list;
            }
        };
        self.jobs = Some(Related::new(uid.to_owned(), watch, change, cx));
    }

    fn watch_services(&mut self, cx: &Context<Self>) {
        if self.services.is_some() {
            return;
        }
        let kind = ResourceKind::service();
        let namespace = Some(&*self.about.resource.namespace);
        let watch = self
            .shared
            .backend
            .watch_resources(&self.shared.cluster, &kind, namespace);
        let change = |this: &mut Self, list| {
            if let Some(services) = &mut this.services {
                services.list = list;
            }
        };
        self.services = Some(Related::new((), watch, change, cx));
    }

    /// The release of Helm that it is part of, once that is known.
    pub fn release(&self) -> Option<&Link> {
        match self.details.as_ref()? {
            Details::Pod(pod) => pod.row.release.as_ref(),
            Details::Other(other) => other.row.release.as_ref(),
        }
    }

    /// Of a ConfigMap or a Secret.
    pub(crate) fn value_of(&self, name: &str) -> Option<String> {
        let Some(Details::Other(other)) = &self.details else {
            return None;
        };
        let Some(Content::Entries(entries)) = &other.content else {
            return None;
        };
        let entry = entries.iter().find(|entry| entry.name == name)?;
        entry.text().map(str::to_owned)
    }

    /// Says when the details can't be trusted.
    fn notice(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let known = self.details.is_some();
        let kind = self.about.resource.kind.singular();
        let (title, message) = match &self.state {
            _ if self.is_deleted && known => (
                format!("This {kind} was deleted"),
                "These are the last details before that.".to_owned(),
            ),
            _ if self.is_deleted => (
                format!("This {kind} does not exist anymore"),
                "It was deleted before its details could be loaded.".to_owned(),
            ),
            WatchState::Loading | WatchState::Live => return None,
            WatchState::Reconnecting { message }
            | WatchState::Stopped { message }
            | WatchState::Incomplete { message } => {
                let title = if known {
                    "These details may be out of date"
                } else {
                    "The details could not be loaded"
                };
                (title.to_owned(), format!("Reason: {message}"))
            }
        };
        let message = SharedString::from(message);
        Some(
            div()
                .id("details-problem")
                .role(Role::Group)
                .test_support()
                .aria_label(format!("{title}. {message}"))
                .child(
                    Alert::warning("details-problem-text", message)
                        .title(title)
                        .icon(Icon::new(IconName::TriangleAlert).text_color(cx.theme().yellow))
                        .text_color(cx.theme().foreground),
                ),
        )
    }

    fn overview_page(&self, is_loading: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("overview")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .vertical_scrollbar(&self.scroll)
            .child(
                div()
                    .v_flex()
                    .gap_4()
                    .p_3()
                    .line_height(LINE_HEIGHT)
                    .children(self.notice(cx))
                    .when(is_loading, |content| {
                        let color = cx.theme().muted_foreground;
                        content.child(div().text_color(color).child("Loading…"))
                    })
                    .children(self.details.as_ref().map(|details| {
                        let now = SystemTime::now();
                        let overview = div().v_flex().gap_5();
                        match details {
                            Details::Pod(pod) => match self.container(pod) {
                                Some(container) => {
                                    overview.child(self.container_overview(pod, container, now, cx))
                                }
                                None => overview.child(self.pod_overview(pod, cx)),
                            },
                            Details::Other(other) => {
                                overview.child(self.resource_overview(other, now, cx))
                            }
                        }
                        .children(self.events_section(now, cx))
                    })),
            )
    }

    /// The one that this is about.
    fn container<'a>(&self, pod: &'a PodDetails) -> Option<&'a Container> {
        pod.container(self.about.container.as_ref()?)
    }

    fn events_section(&self, now: SystemTime, cx: &App) -> Option<impl IntoElement + use<>> {
        let events = self.events.as_ref()?;
        let list = &events.list;
        let note = match &list.state {
            WatchState::Stopped { message } => Some(message.clone()),
            WatchState::Loading => Some("Loading…".to_owned()),
            _ if list.items.is_empty() => {
                Some("None. Kubernetes usually keeps events for only an hour.".to_owned())
            }
            _ => None,
        };
        let rows = list.items.iter().enumerate();
        Some(
            section("Events", cx)
                .children(note.map(|note| {
                    div()
                        .id("events-note")
                        .test_support()
                        .aria_label(note.clone())
                        .text_color(cx.theme().muted_foreground)
                        .child(note)
                }))
                .children(rows.map(|(place, event)| event_row(place, event, now, cx))),
        )
    }
}

/// Keeps the details up to date, as long as the task exists.
fn follow<T: Send + Sync + 'static>(
    mut watch: Watch<T>,
    details: fn(Arc<T>) -> Details,
    window: &Window,
    cx: &Context<DetailsView>,
) -> Task<()> {
    cx.spawn_in(window, async move |this, cx| {
        while let Some(list) = watch.next().await {
            let details = list.items.into_iter().next().map(details);
            let update = this.update_in(cx, |this, window, cx| {
                this.receive(list.state, details, window, cx);
            });
            if update.is_err() {
                return;
            }
        }
    })
}

impl Focusable for DetailsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DetailsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_loading = self.details.is_none() && self.state == WatchState::Loading;
        let page = match self.page {
            Page::Overview => None,
            Page::Logs => self.logs.clone().map(AnyView::from),
            Page::Values => self.values.as_ref().map(|it| it.view.clone().into()),
            Page::Yaml => self.yaml.as_ref().map(|it| it.view.clone().into()),
        };
        let page = match page {
            Some(page) => div()
                .v_flex()
                .children(
                    self.notice(cx)
                        .map(|notice| div().flex_shrink_0().px_3().pt_3().child(notice)),
                )
                .child(div().flex_1().min_h_0().child(page)),
            None => div().child(self.overview_page(is_loading, cx)),
        };
        div()
            .id("details-pages")
            .track_focus(&self.focus)
            .v_flex()
            .size_full()
            .child(self.page_bar(cx))
            .child(page.flex_1().min_h_0())
    }
}
