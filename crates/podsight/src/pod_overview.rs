//! What is special about the details of a pod.

use std::time::SystemTime;

use gpui_kit::{
    AnyElement, App, ClickEvent, Context, IntoElement, ParentElement, Role, SharedString, Styled,
    base::TestSupportExt,
    component::{ActiveTheme, IconName, StyledExt},
    div,
    prelude::*,
};
use podsight_core::{
    Container, ContainerState, Link, PodCondition, PodDetails, WatchState, explain,
};

use crate::{
    amount,
    details_view::{DetailsView, Page},
    explanation_box::explanation_box,
    overview::{fact, section, status_fact},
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
        let problem = self.usage_problem();
        problem.map(|it| ("Usage", it)).into_iter().collect()
    }

    /// Why it is not known what something uses.
    pub(crate) fn usage_problem(&self) -> Option<String> {
        Some(match &self.usage.state {
            WatchState::Loading => return None,
            WatchState::Live => {
                "Not measured yet. That can take a minute after a pod starts.".to_owned()
            }
            WatchState::Reconnecting { message }
            | WatchState::Stopped { message }
            | WatchState::Incomplete { message } => upper(message),
        })
    }

    /// What is wrong with this pod, or with the only container in it.
    pub(crate) fn explanation(
        &self,
        details: &PodDetails,
        now: SystemTime,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        // Events can change the explanation, so wait until they are there.
        let events = &self.events.as_ref()?.list;
        if events.state == WatchState::Loading {
            return None;
        }
        let explanation = explain(details, &events.items, now)?;
        let logs = explanation.logs.clone();
        let show_logs = cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.open(Page::Logs, window, cx);
            if let (Some(view), Some(logs)) = (&this.logs, &logs) {
                view.update(cx, |view, cx| view.show(logs.clone(), window, cx));
            }
        });
        Some(explanation_box(&explanation, show_logs, cx).into_any_element())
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
            ("Helm release", pod.release.iter().cloned().collect()),
            ("Created by", details.makers.clone()),
            ("Uses", details.needs.clone()),
        ];
        div()
            .v_flex()
            .gap_5()
            .children(self.explanation(details, now, cx))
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
                containers.map(|container| self.container_card(container, now, cx))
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
