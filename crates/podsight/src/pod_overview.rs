//! What is special about the details of a pod.

use std::time::SystemTime;

use gpui_kit::{
    App, ClickEvent, Context, IntoElement, ParentElement, Role, SharedString, Styled,
    base::TestSupportExt,
    component::{ActiveTheme, IconName, Sizable, StyledExt, tag::Tag},
    div,
    prelude::*,
};
use podsight_core::{
    Container, ContainerRole, ContainerState, Limits, Link, PodCondition, PodDetails, Usage,
    WatchState, explain,
};

use crate::{
    amount,
    details_view::{DetailsView, Page},
    explanation_box::explanation_box,
    overview::{fact, section, status_fact},
    status::status_label,
    text::{line_icon, text, upper},
};

impl DetailsView {
    /// What the pod uses, or why that is not known.
    fn usage_facts(&self, details: &PodDetails) -> Vec<(&'static str, String)> {
        let is_running = |container: &Container| container.state == ContainerState::Running;
        if self.is_deleted || !details.containers.iter().any(is_running) {
            return Vec::new();
        }
        if let Some(usage) = self.usage.items.first().and_then(|usage| usage.total()) {
            let cores = amount::short_cores(usage.cpu);
            let unit = if cores == "1" { "core" } else { "cores" };
            return vec![
                ("CPU", format!("{cores} {unit}")),
                ("Memory", amount::memory(usage.memory)),
            ];
        }
        let reason = match &self.usage.state {
            WatchState::Loading => return Vec::new(),
            WatchState::Live => {
                "Not measured yet. That can take a minute after a pod starts.".to_owned()
            }
            WatchState::Reconnecting { message }
            | WatchState::Stopped { message }
            | WatchState::Incomplete { message } => upper(message),
        };
        vec![("Usage", reason)]
    }

    pub(crate) fn pod_overview(
        &self,
        details: &PodDetails,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let pod = &details.row;
        let now = SystemTime::now();
        let age = pod.age(now).map(|age| format!("{age} ago"));
        let facts = [("Created", age), ("IP address", details.ip.clone())];
        let links = [
            (
                "Node",
                pod.node.iter().map(|node| Link::node(node)).collect(),
            ),
            ("Created by", details.makers.clone()),
            ("Uses", details.needs.clone()),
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
                    .child(status_fact(pod.health(now), &pod.status, cx))
                    .children(self.usage_facts(details).into_iter().map(|(name, value)| {
                        let value = div()
                            .id(SharedString::from(format!(
                                "details-{}",
                                name.to_lowercase()
                            )))
                            .test_support()
                            .aria_label(value.clone())
                            .child(text(name, value));
                        fact(name, value, cx)
                    }))
                    .children(facts.into_iter().filter_map(|(name, value)| {
                        let value = text(name, value?);
                        Some(fact(name, value, cx))
                    }))
                    .children(
                        links
                            .into_iter()
                            .filter(|(_, links)| !links.is_empty())
                            .map(|(name, links)| self.link_fact(name, &links, cx)),
                    ),
            )
            .child(section("Containers", cx).children({
                let containers = details.containers.iter();
                containers.map(|container| {
                    let usage = self.usage.items.first();
                    let usage = usage.and_then(|usage| usage.container(&container.name));
                    container_card(container, usage.filter(|_| !self.is_deleted), cx)
                })
            }))
            .when(!details.conditions.is_empty(), |overview| {
                overview.child(
                    section("Conditions", cx).child(div().v_flex().gap_1().children({
                        let conditions = details.conditions.iter();
                        conditions.map(|condition| condition_row(condition, cx))
                    })),
                )
            })
    }
}

/// Such as `Uses 0.25 of 0.5 CPU cores and 64 MiB of 256 MiB memory.`
fn usage_text(usage: Usage, limits: Limits) -> String {
    let of = |used: f64, limit: Option<f64>, text: fn(f64) -> String| match limit {
        Some(limit) => format!("{} of {}", text(used), text(limit)),
        None => text(used),
    };
    format!(
        "Uses {} CPU cores and {} memory.",
        of(usage.cpu, limits.cpu, amount::short_cores),
        of(usage.memory, limits.memory, amount::memory)
    )
}

fn container_card(
    container: &Container,
    usage: Option<Usage>,
    cx: &App,
) -> impl IntoElement + use<> {
    let usage = usage.map(|usage| usage_text(usage, container.limits));
    let (health, status) = container.status();
    let role = match container.role {
        ContainerRole::Main => None,
        ContainerRole::Init => Some("Init"),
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
        .chain([restarts.clone(), usage.clone()])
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
        .children(usage)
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
