//! What the details show about a release of Helm.

use std::time::SystemTime;

use gpui_kit::{
    App, Context, IntoElement, ParentElement, Role, Styled,
    base::TestSupportExt,
    component::{ActiveTheme, StyledExt},
    div,
    prelude::*,
};
use podsight_core::{Link, Release, Revision, age};

use crate::{details_view::DetailsView, link::link, overview::section, text::text};

/// Some releases make hundreds of resources.
const MOST_RESOURCES: usize = 100;

impl DetailsView {
    pub(crate) fn release_sections(
        &self,
        release: &Release,
        now: SystemTime,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let revisions = release.revisions.iter();
        let revisions = revisions.map(|revision| revision_row(revision, now, cx));
        let count = release.resources.len();
        let resources = release.resources.iter().take(MOST_RESOURCES).enumerate();
        let resources = resources.map(|(place, to)| self.resource_row(place, to, cx));
        let more = |count: usize| {
            let more = (count > 0).then(|| format!("And {count} more."));
            more.map(|more| div().text_color(muted).child(more))
        };
        div()
            .v_flex()
            .gap_5()
            .child(
                section("Revisions", cx)
                    .child(div().v_flex().gap_2().children(revisions))
                    .children(more(release.older)),
            )
            .child(
                section(format!("Resources ({count})"), cx)
                    .child(div().v_flex().children(resources))
                    .children(more(count.saturating_sub(MOST_RESOURCES))),
            )
    }

    /// Leads to the resource, if the cluster has such a kind.
    fn resource_row(
        &self,
        place: usize,
        to: &Link,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let label = format!("{} {}", to.kind, to.name);
        div()
            .id(("resource", place))
            .test_support()
            .aria_label(label.clone())
            .h_flex()
            .child(match self.shared.kinds.read(cx).find(to) {
                Some(to) => link(label, to, cx).into_any_element(),
                None => text("value", label).into_any_element(),
            })
    }
}

fn revision_row(revision: &Revision, now: SystemTime, cx: &App) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    let Revision {
        number,
        status,
        chart,
        ..
    } = revision;
    let ago = revision.changed.map(|at| format!("{} ago", age(at, now)));
    div()
        .id(("revision", usize::try_from(*number).unwrap_or(usize::MAX)))
        .role(Role::Group)
        .test_support()
        .aria_label(format!("{number}: {status}, {chart}"))
        .v_flex()
        .child(
            div()
                .h_flex()
                .gap_3()
                .child(div().font_semibold().child(number.to_string()))
                .child(status.clone())
                .child(div().flex_1().min_w_0().truncate().child(chart.clone()))
                .children(ago.map(|ago| div().flex_shrink_0().text_color(muted).child(ago))),
        )
        .when(!revision.description.is_empty(), |row| {
            let description = text("description", revision.description.clone());
            row.child(description.text_sm().text_color(muted))
        })
}
