//! The details of everything but pods. Most of it works for every kind, also for
//! those that PodSight has never heard of.

use std::time::SystemTime;

use gpui_kit::{
    App, Context, IntoElement, ParentElement, Role, SharedString, Styled,
    base::TestSupportExt,
    component::{ActiveTheme, IconName, Sizable, StyledExt, tag::Tag},
    div,
    prelude::*,
};
use podsight_core::{Cell, Condition, Content, ForwardTarget, ResourceDetails, ServicePort};

use crate::{
    content_view::{Member, ingress_section, members_section, pods_section, service_sections},
    details_view::DetailsView,
    explanation_box::explanation_box,
    overview::{fact, section, status_fact},
    text::{line_icon, text},
};

impl DetailsView {
    pub(crate) fn resource_overview(
        &self,
        details: &ResourceDetails,
        now: SystemTime,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let row = &details.row;
        let status = row.status.as_ref();
        let cells = row.columns.iter().zip(&row.cells);
        // Ours says more.
        let cells = cells.filter(|(column, _)| status.is_none() || column.name != "Status");
        let cells = cells.map(|(column, cell)| {
            let value = cell.text(now);
            let value = if matches!(cell, Cell::Time(_)) {
                format!("{value} ago")
            } else {
                value
            };
            (column.name.clone(), value)
        });
        let age = row
            .age(now)
            .map(|age| ("Created".to_owned(), format!("{age} ago")));
        let facts = cells.filter(|(_, value)| !value.is_empty());
        let facts = facts.chain(age).enumerate();
        let pods = self.pods.as_ref();
        let services = self.services.as_ref().and_then(|it| it.known());
        let explanation = details.explanation(pods.and_then(|it| it.known()), services, now);
        div()
            .v_flex()
            .gap_5()
            .children(
                explanation.map(|explanation| explanation_box(&explanation, |_, _, _| {}, cx)),
            )
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .children(
                        status.map(|status| status_fact(status.health(now), &status.text, cx)),
                    )
                    .children(facts.map(|(place, (name, value))| {
                        let value = div()
                            .id(("fact", place))
                            .test_support()
                            .aria_label(format!("{name}: {value}"))
                            .child(text("value", value));
                        fact(name, value, cx)
                    }))
                    .children(row.release.as_ref().map(|release| {
                        self.link_fact("Helm release", std::slice::from_ref(release), cx)
                    }))
                    .when(!details.makers.is_empty(), |facts| {
                        facts.child(self.link_fact("Created by", &details.makers, cx))
                    })
                    .children(details.mentions.iter().map(|(title, link)| {
                        self.link_fact(title, std::slice::from_ref(link), cx)
                    })),
            )
            .children(details.content.as_ref().map(|content| match content {
                Content::Service(service) => {
                    let about = &self.about().resource;
                    let target = |port: &ServicePort| {
                        let pods = details.pods.as_ref().filter(|_| !self.is_deleted)?;
                        ForwardTarget::of_service(about, pods, port)
                    };
                    let forwards = &self.shared.forwards;
                    service_sections(service, target, forwards, cx).into_any_element()
                }
                Content::Ingress(ingress) => {
                    ingress_section(ingress, services, cx).into_any_element()
                }
                Content::Release(release) => {
                    self.release_sections(release, now, cx).into_any_element()
                }
                Content::Entries(entries) => self.entries_section(entries, cx).into_any_element(),
            }))
            .children(pods.map(|pods| pods_section(&pods.list, now, cx)))
            .children(self.jobs.as_ref().map(|jobs| {
                let members = jobs.list.items.iter();
                let members = members.map(|job| Member::job(job, now)).collect();
                members_section("job", "Jobs", &jobs.list.state, members, cx)
            }))
            .when(!details.conditions.is_empty(), |overview| {
                let conditions = details.conditions.iter().map(|it| condition_row(it, cx));
                overview.child(
                    section("Conditions", cx).child(div().v_flex().gap_1().children(conditions)),
                )
            })
            .when(!details.labels.is_empty(), |overview| {
                let labels = details.labels.iter().map(|(name, value)| {
                    let label = if value.is_empty() {
                        name.clone()
                    } else {
                        format!("{name}={value}")
                    };
                    Tag::secondary().small().max_w_full().child(label)
                });
                overview.child(
                    section("Labels", cx)
                        .child(div().h_flex().flex_wrap().gap_1().children(labels)),
                )
            })
            .when(!details.annotations.is_empty(), |overview| {
                let annotations = details.annotations.iter().enumerate();
                overview.child(section("Annotations", cx).children(annotations.map(
                    |(place, (name, value))| {
                        div()
                            .id(("annotation", place))
                            .v_flex()
                            .text_sm()
                            .child(
                                div()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(name.clone()),
                            )
                            .child(text("value", value.clone()))
                    },
                )))
            })
    }
}

/// Doesn't say whether it is good, because that depends on the condition.
fn condition_row(condition: &Condition, cx: &App) -> impl IntoElement + use<> {
    let (icon, answer) = match condition.is_true {
        Some(true) => (IconName::Check, "yes"),
        Some(false) => (IconName::Minus, "no"),
        None => (IconName::Info, "unknown"),
    };
    let muted = cx.theme().muted_foreground;
    div()
        .id(SharedString::from(format!("condition-{}", condition.name)))
        .role(Role::Group)
        .test_support()
        .aria_label(format!("{}: {answer}", condition.name))
        .h_flex()
        .items_start()
        .gap_2()
        .child(line_icon(icon).text_color(muted))
        .child(
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .child(format!("{}: {answer}", condition.name))
                .children(
                    condition
                        .message
                        .clone()
                        .map(|message| text("message", message).text_sm().text_color(muted)),
                ),
        )
}
