use std::{rc::Rc, sync::Arc, time::SystemTime};

use gpui_kit::{
    App, Context, Div, EventEmitter, FocusHandle, Focusable, IntoElement, ParentElement, Render,
    Role, ScrollHandle, SharedString, Styled, Task, Window,
    base::TestSupportExt,
    component::{
        ActiveTheme, Icon, IconName, Sizable, StyledExt,
        alert::Alert,
        button::{Button, ButtonVariants},
        label::Label,
        scroll::ScrollableElement,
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
    status::status_label,
    text::{LINE_HEIGHT, line_icon, text},
};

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
        cx: &mut Context<Self>,
    ) -> Self {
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
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            is_tab: false,
            _watching: cx.spawn(async move |this, cx| {
                while let Some(list) = pods.next().await {
                    let update = this.update(cx, |this, cx| {
                        // While loading, an empty list says nothing yet.
                        this.is_deleted = match list.state {
                            WatchState::Live => list.items.is_empty(),
                            _ => this.is_deleted && list.items.is_empty(),
                        };
                        this.state = list.state;
                        if let Some(details) = list.items.into_iter().next() {
                            this.watch_events(&details.uid, cx);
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
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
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

    fn overview(&self, details: &PodDetails, cx: &App) -> impl IntoElement + use<> {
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
            .children(explanation.map(|explanation| explanation_box(&explanation, cx)))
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
        div()
            .id("details")
            .track_focus(&self.focus)
            .v_flex()
            .size_full()
            .child(self.header(cx))
            .child(
                div()
                    .id("overview")
                    .flex_1()
                    .min_h_0()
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
                    ),
            )
    }
}
