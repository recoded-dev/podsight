use std::{rc::Rc, sync::Arc, time::SystemTime};

use gpui_kit::{
    AnyView, App, AppContext, ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle,
    Focusable, IntoElement, ParentElement, Render, Role, ScrollHandle, SharedString, Styled, Task,
    Window,
    base::{History, TestSupportExt},
    component::{
        ActiveTheme, Disableable, Icon, IconName, Sizable, StyledExt,
        alert::Alert,
        button::{Button, ButtonVariants},
        label::Label,
        scroll::ScrollableElement,
        tab::{Tab, TabBar},
        tag::Tag,
    },
    div,
    prelude::*,
    rems,
};
use podsight_core::{
    Backend, Cluster, Container, ContainerRole, ContainerState, PodCondition, PodDetails, PodEvent,
    PodRow, WatchState, WatchedList, explain, newest_first,
};

use crate::{
    event_row::event_row,
    explanation_box::explanation_box,
    log_view::LogView,
    status::status_label,
    text::{LINE_HEIGHT, line_icon, text},
    yaml_view::YamlView,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Overview,
    Logs,
    Yaml,
}

impl Page {
    const ALL: [Self; 3] = [Self::Overview, Self::Logs, Self::Yaml];

    fn name(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Logs => "Logs",
            Self::Yaml => "YAML",
        }
    }
}

/// Everything about one pod.
pub struct PodView {
    backend: Rc<Backend>,
    cluster: Cluster,
    namespace: SharedString,
    name: SharedString,
    /// The last known ones, also after the pod was deleted.
    details: Option<Arc<PodDetails>>,
    is_deleted: bool,
    state: WatchState,
    /// Missing until it is known which pod has this name.
    events: Option<Events>,
    /// Every page that was opened, with the one on screen as the current one.
    history: History<Page>,
    /// Loaded when the user first opens them. They stay current after that.
    logs: Option<Entity<LogView>>,
    yaml: Option<Entity<YamlView>>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    /// A tab has its own button to close it.
    is_tab: bool,
    _watching: Task<()>,
}

struct Events {
    /// The pod they are about.
    uid: String,
    list: WatchedList<PodEvent>,
    _watching: Task<()>,
}

pub enum PodViewEvent {
    Close,
    /// Give it the whole page.
    OpenInTab,
}

impl EventEmitter<PodViewEvent> for PodView {}

impl PodView {
    pub fn new(
        backend: &Rc<Backend>,
        cluster: &Cluster,
        pod: &PodRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut history = History::new();
        history.push(Page::Overview);
        let mut pods = backend.watch_pod(cluster, &pod.namespace, &pod.name);
        Self {
            backend: backend.clone(),
            cluster: cluster.clone(),
            namespace: pod.namespace.clone().into(),
            name: pod.name.clone().into(),
            details: None,
            is_deleted: false,
            state: WatchState::Loading,
            events: None,
            history,
            logs: None,
            yaml: None,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            is_tab: false,
            _watching: cx.spawn_in(window, async move |this, cx| {
                while let Some(list) = pods.next().await {
                    let update = this.update_in(cx, |this, window, cx| {
                        // While loading, an empty list says nothing yet.
                        this.is_deleted = match list.state {
                            WatchState::Live => list.items.is_empty(),
                            _ => this.is_deleted && list.items.is_empty(),
                        };
                        let was_live = this.state == WatchState::Live;
                        this.state = list.state;
                        // After a sleep of the computer, a dead connection
                        // looks the same as a container that writes nothing.
                        if let Some(logs) = &this.logs
                            && !was_live
                            && this.state == WatchState::Live
                        {
                            logs.read(cx).resume();
                        }
                        if let Some(details) = list.items.into_iter().next() {
                            this.watch_events(&details.uid, cx);
                            if let Some(logs) = &this.logs {
                                logs.update(cx, |logs, cx| logs.set_pod(&details, window, cx));
                            }
                            this.details = Some(details);
                        }
                        cx.notify();
                    });
                    if update.is_err() {
                        return;
                    }
                }
            }),
        }
    }

    pub fn is_about(&self, pod: &PodRow) -> bool {
        self.namespace == pod.namespace && self.name == pod.name
    }

    pub fn become_tab(&mut self, cx: &mut Context<Self>) {
        self.is_tab = true;
        cx.notify();
    }

    pub fn name(&self) -> SharedString {
        self.name.clone()
    }

    pub fn namespace(&self) -> SharedString {
        self.namespace.clone()
    }

    pub fn state(&self) -> &WatchState {
        &self.state
    }

    pub fn needs_attention(&self) -> bool {
        let details = self.details.as_ref();
        !self.is_deleted
            && details.is_some_and(|details| details.row.needs_attention(SystemTime::now()))
    }

    fn page(&self) -> Page {
        self.history.current().copied().unwrap_or(Page::Overview)
    }

    /// Opens a page as the next step in the history.
    fn open(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if self.page() != page {
            self.history.push(page);
            self.show_page(window, cx);
        }
    }

    pub fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.history.back().is_some() {
            self.show_page(window, cx);
        }
    }

    pub fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.history.forward().is_some() {
            self.show_page(window, cx);
        }
    }

    /// Starts to search in the page on screen. Returns whether that is possible.
    pub fn search(&mut self, cx: &mut Context<Self>) -> bool {
        match (self.page(), &self.logs, &self.yaml) {
            (Page::Logs, Some(logs), _) => logs.update(cx, LogView::search),
            (Page::Yaml, _, Some(yaml)) => yaml.update(cx, YamlView::search),
            _ => return false,
        }
        true
    }

    fn show_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page() == Page::Logs && self.logs.is_none() {
            let logs = cx.new(|cx| {
                let mut logs = LogView::new(&self.backend, &self.cluster, window, cx);
                if let Some(details) = &self.details {
                    logs.set_pod(details, window, cx);
                }
                logs
            });
            self.logs = Some(logs);
        }
        if self.page() == Page::Yaml && self.yaml.is_none() {
            self.yaml = Some(cx.new(|cx| {
                let (namespace, name) = (&self.namespace, &self.name);
                YamlView::new(&self.backend, &self.cluster, namespace, name, window, cx)
            }));
        }
        // What had the focus may be gone, and then shortcuts stop working.
        if self.focus.contains_focused(window, cx) {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    fn page_bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let page = self.page();
        TabBar::new("pages")
            .underline()
            .flex_shrink_0()
            .px_3()
            .children(Page::ALL.map(|page| {
                Tab::new().aria_label(page.name()).child(
                    div()
                        .id(page.name())
                        .test_support()
                        .aria_label(page.name())
                        .child(page.name()),
                )
            }))
            .selected_index(Page::ALL.iter().position(|it| *it == page).unwrap_or(0))
            .on_click(cx.listener(|this, place: &usize, window, cx| {
                this.open(Page::ALL[*place], window, cx);
            }))
    }

    fn watch_events(&mut self, uid: &str, cx: &Context<Self>) {
        if self.events.as_ref().is_some_and(|events| events.uid == uid) {
            return;
        }
        let mut events = self
            .backend
            .watch_events(&self.cluster, &self.namespace, uid);
        self.events = Some(Events {
            uid: uid.to_owned(),
            list: WatchedList {
                items: Vec::new(),
                state: WatchState::Loading,
            },
            _watching: cx.spawn(async move |this, cx| {
                while let Some(mut list) = events.next().await {
                    list.items = newest_first(list.items);
                    let update = this.update(cx, |this, cx| {
                        if let Some(events) = &mut this.events {
                            events.list = list;
                            cx.notify();
                        }
                    });
                    if update.is_err() {
                        return;
                    }
                }
            }),
        });
    }

    fn header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        div()
            .h_flex()
            .flex_shrink_0()
            .gap_2()
            .px_3()
            .pt_2()
            .pb_1()
            .child(
                div()
                    .h_flex()
                    .flex_shrink_0()
                    .self_start()
                    .child(
                        Button::new("go-back")
                            .ghost()
                            .small()
                            .icon(IconName::ArrowLeft)
                            .accessibility_label("Back")
                            .tooltip("Back")
                            .disabled(!self.history.can_back())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.go_back(window, cx);
                            })),
                    )
                    .child(
                        Button::new("go-forward")
                            .ghost()
                            .small()
                            .icon(IconName::ArrowRight)
                            .accessibility_label("Forward")
                            .tooltip("Forward")
                            .disabled(!self.history.can_forward())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.go_forward(window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        // The end of a pod's name is what tells it apart, so
                        // show all of it.
                        div()
                            .id("details-of")
                            .role(Role::Heading)
                            .test_support()
                            .aria_label(self.name.clone())
                            .font_semibold()
                            .child(Label::new(self.name.clone()).selectable(true)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("Pod in namespace {}", self.namespace)),
                    ),
            )
            .when(!self.is_tab, |header| {
                header.child(
                    div()
                        .h_flex()
                        .flex_shrink_0()
                        .self_start()
                        .child(
                            Button::new("open-in-tab")
                                .ghost()
                                .small()
                                .icon(IconName::Maximize)
                                .accessibility_label("Open in tab")
                                .tooltip("Open in tab")
                                .on_click(
                                    cx.listener(|_, _, _, cx| cx.emit(PodViewEvent::OpenInTab)),
                                ),
                        )
                        .child(
                            Button::new("close-details")
                                .ghost()
                                .small()
                                .icon(IconName::Close)
                                .accessibility_label("Close details")
                                .tooltip("Close details")
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(PodViewEvent::Close))),
                        ),
                )
            })
    }

    /// Says when the details can't be trusted.
    fn notice(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let known = self.details.is_some();
        let (title, message) = match &self.state {
            _ if self.is_deleted && known => (
                "This pod was deleted",
                "These are the last details before that.".to_owned(),
            ),
            _ if self.is_deleted => (
                "This pod does not exist anymore",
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
                (title, format!("Reason: {message}"))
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
                    .children(
                        self.details
                            .as_ref()
                            .map(|details| self.overview(details, cx)),
                    ),
            )
    }

    fn overview(&self, details: &PodDetails, cx: &Context<Self>) -> impl IntoElement + use<> {
        let pod = &details.row;
        let now = SystemTime::now();
        let age = pod.age(now).map(|age| format!("{age} ago"));
        let facts = [
            ("Node", pod.node.clone()),
            ("Created", age),
            ("Created by", details.owner.clone()),
            ("IP address", details.ip.clone()),
        ];
        // Events can change the explanation, so wait until they are there.
        let events = self.events.as_ref().map(|events| &events.list);
        let explanation = events
            .filter(|events| events.state != WatchState::Loading)
            .and_then(|events| explain(details, &events.items, now));
        div()
            .v_flex()
            .gap_5()
            .children(explanation.map(|explanation| {
                let logs = explanation.logs.clone();
                let show_logs = cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.open(Page::Logs, window, cx);
                    if let (Some(view), Some(logs)) = (&this.logs, &logs) {
                        view.update(cx, |view, cx| view.show(logs.clone(), window, cx));
                    }
                });
                explanation_box(&explanation, show_logs, cx)
            }))
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .child(fact(
                        "Status",
                        div()
                            .id("details-status")
                            .test_support()
                            .aria_label(pod.status.clone())
                            .child(status_label(pod.health(now), pod.status.clone(), cx)),
                        cx,
                    ))
                    .children(facts.into_iter().filter_map(|(name, value)| {
                        let value = text(name, value?);
                        Some(fact(name, value, cx))
                    })),
            )
            .child(section("Containers", cx).children({
                let containers = details.containers.iter();
                containers.map(|container| container_card(container, cx))
            }))
            .when(!details.conditions.is_empty(), |overview| {
                overview.child(
                    section("Conditions", cx).child(div().v_flex().gap_1().children({
                        let conditions = details.conditions.iter();
                        conditions.map(|condition| condition_row(condition, cx))
                    })),
                )
            })
            .children(self.events.as_ref().map(|events| {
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
                section("Events", cx)
                    .children(note.map(|note| {
                        div()
                            .id("events-note")
                            .test_support()
                            .aria_label(note.clone())
                            .text_color(cx.theme().muted_foreground)
                            .child(note)
                    }))
                    .children(rows.map(|(place, event)| event_row(place, event, now, cx)))
            }))
    }
}

fn section(title: &'static str, cx: &App) -> Div {
    div().v_flex().gap_2().child(
        div()
            .text_sm()
            .font_semibold()
            .text_color(cx.theme().muted_foreground)
            .child(title),
    )
}

fn fact(name: &'static str, value: impl IntoElement, cx: &App) -> Div {
    div()
        .h_flex()
        .items_start()
        .gap_3()
        .child(
            div()
                .flex_shrink_0()
                .w(rems(6.))
                .text_color(cx.theme().muted_foreground)
                .child(name),
        )
        .child(div().flex_1().min_w_0().child(value))
}

fn container_card(container: &Container, cx: &App) -> impl IntoElement + use<> {
    let (health, status) = container.status();
    let role = match container.role {
        ContainerRole::Main => None,
        ContainerRole::Setup => Some("Setup"),
        ContainerRole::Sidecar => Some("Sidecar"),
    };
    let restarts = match (container.restarts, &container.last_exit) {
        (0, _) => None,
        (count, last) => {
            let times = if count == 1 {
                "once".to_owned()
            } else {
                format!("{count} times")
            };
            Some(match last {
                Some(exit) => format!("Restarted {times}. Last time: {}.", lower(&exit.summary())),
                None => format!("Restarted {times}."),
            })
        }
    };
    let message = match &container.state {
        ContainerState::Waiting { message, .. } => message.clone(),
        ContainerState::Stopped(exit) => exit.message.clone(),
        ContainerState::NotStarted | ContainerState::Running => None,
    };
    let label = [Some(container.name.clone()), Some(status.clone())]
        .into_iter()
        .chain([restarts.clone()])
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
    div()
        .id(SharedString::from(format!("container-{}", container.name)))
        .role(Role::Group)
        .test_support()
        .aria_label(label)
        .v_flex()
        .gap_1()
        .p_3()
        .rounded(cx.theme().radius)
        .border_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .h_flex()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .font_semibold()
                        .child(container.name.clone()),
                )
                .children(role.map(|role| Tag::secondary().small().child(role))),
        )
        .child(status_label(health, status, cx))
        .children(restarts)
        .children(message.map(|message| {
            text("message", message)
                .text_sm()
                .text_color(cx.theme().muted_foreground)
        }))
        .child(
            text("image", container.image.clone())
                .text_sm()
                .text_color(cx.theme().muted_foreground),
        )
}

fn condition_row(condition: &PodCondition, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (icon, color) = if condition.is_met {
        (IconName::Check, theme.green)
    } else {
        (IconName::Minus, theme.muted_foreground)
    };
    let answer = if condition.is_met { "yes" } else { "no" };
    let label = SharedString::from(format!("{}: {answer}", condition.name));
    div()
        .id(SharedString::from(format!("condition-{}", condition.name)))
        .role(Role::Group)
        .test_support()
        .aria_label(label)
        .h_flex()
        .items_start()
        .gap_2()
        .child(line_icon(icon).text_color(color))
        .child(
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .child(condition.name.clone())
                .children(condition.message.clone().map(|message| {
                    text("message", message)
                        .text_sm()
                        .text_color(theme.muted_foreground)
                })),
        )
}

/// For the middle of a sentence.
fn lower(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().map(|first| first.to_lowercase());
    first.into_iter().flatten().chain(letters).collect()
}

impl Focusable for PodView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PodView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_loading = self.details.is_none() && self.state == WatchState::Loading;
        let page = match self.page() {
            Page::Overview => None,
            Page::Logs => self.logs.clone().map(AnyView::from),
            Page::Yaml => self.yaml.clone().map(AnyView::from),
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
            .id("details")
            .track_focus(&self.focus)
            .v_flex()
            .size_full()
            .child(self.header(cx))
            .child(self.page_bar(cx))
            .child(page.flex_1().min_h_0())
    }
}
