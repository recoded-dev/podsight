//! Says why nothing can be changed in a cluster, right where the user runs into
//! it, and how to allow it.

use std::time::Duration;

use gpui_kit::{
    Anchor, App, Div, IntoElement, ParentElement, Styled, Window,
    component::{
        ActiveTheme, Sizable, StyledExt,
        button::{Button, ButtonVariants},
        hover_card::HoverCard,
    },
    div, rems,
};
use podsight_core::Cluster;

/// This needs no question of its own: nothing changes yet, and PodSight asks
/// before each change.
pub fn allow_changes(cluster: &Cluster, window: &mut Window) {
    cluster.set_read_only(false);
    // The lock, and everything that was locked.
    window.refresh();
}

/// `then` happens after the user allowed it.
pub fn explanation(
    cluster: &Cluster,
    then: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let title = format!("{} is read-only", cluster.context());
    let cluster = cluster.clone();
    div()
        .v_flex()
        .items_start()
        .gap_2()
        .w(rems(17.))
        .text_sm()
        .child(div().w_full().font_semibold().child(title))
        .child(
            div()
                .w_full()
                .text_color(cx.theme().muted_foreground)
                .child(
                    "So nothing changes by accident. You can allow changes until you switch to \
                     another cluster or quit. PodSight still asks before each change.",
                ),
        )
        .child(
            Button::new("allow-changes")
                .primary()
                .small()
                .label("Allow changes")
                .on_click(move |_, window, cx| {
                    allow_changes(&cluster, window);
                    then(window, cx);
                }),
        )
}

/// Explains it when the mouse is on something that is disabled because of it.
pub fn explained(cluster: &Cluster, disabled: impl IntoElement + 'static) -> HoverCard {
    let cluster = cluster.clone();
    HoverCard::new("read-only")
        .anchor(Anchor::TopLeft)
        .open_delay(Duration::from_millis(200))
        .trigger(disabled)
        .content(move |_, _, cx| explanation(&cluster, |_, _| {}, cx))
}
