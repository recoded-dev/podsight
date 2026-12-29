//! The details of a resource that PodSight has no special code for.

use std::time::SystemTime;

use gpui_kit::{
    App, IntoElement, ParentElement, Role, SharedString, Styled,
    base::TestSupportExt,
    component::{ActiveTheme, IconName, Sizable, StyledExt, tag::Tag},
    div,
    prelude::*,
};
use podsight_core::{Condition, ResourceDetails};

use crate::{
    overview::{fact, section},
    text::{line_icon, text},
};

pub fn resource_overview(
    details: &ResourceDetails,
    now: SystemTime,
    cx: &App,
) -> impl IntoElement + use<> {
    let row = &details.row;
    let cells = row.columns.iter().zip(&row.cells).map(|(column, cell)| {
        let value = cell.text(now);
        let value = if matches!(cell, podsight_core::Cell::Time(_)) {
            format!("{value} ago")
        } else {
            value
        };
        (column.name.clone(), value)
    });
    let age = row
        .age(now)
        .map(|age| ("Created".to_owned(), format!("{age} ago")));
    let owner = details.owner.clone();
    let owner = owner.map(|owner| ("Created by".to_owned(), owner));
    let facts = cells.filter(|(_, value)| !value.is_empty());
    let facts = facts.chain(age).chain(owner).enumerate();
    div()
        .v_flex()
        .gap_5()
        .child(
            div()
                .v_flex()
                .gap_1()
                .children(facts.map(|(place, (name, value))| {
                    let value = div()
                        .id(("fact", place))
                        .test_support()
                        .aria_label(format!("{name}: {value}"))
                        .child(text("value", value));
                    fact(name, value, cx)
                })),
        )
        .when(!details.conditions.is_empty(), |overview| {
            let conditions = details.conditions.iter().map(|it| condition_row(it, cx));
            overview
                .child(section("Conditions", cx).child(div().v_flex().gap_1().children(conditions)))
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
                section("Labels", cx).child(div().h_flex().flex_wrap().gap_1().children(labels)),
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
