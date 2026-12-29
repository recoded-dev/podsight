//! Pieces that the overviews of all kinds have in common.

use gpui_kit::{
    App, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled,
    base::TestSupportExt,
    component::{ActiveTheme, StyledExt},
    div, rems,
};
use podsight_core::Health;

use crate::status::status_label;

pub fn section(title: impl Into<SharedString>, cx: &App) -> Div {
    div().v_flex().gap_2().child(
        div()
            .text_sm()
            .font_semibold()
            .text_color(cx.theme().muted_foreground)
            .child(title.into()),
    )
}

pub fn status_fact(health: Health, status: &str, cx: &App) -> Div {
    let status = SharedString::from(status.to_owned());
    let label = div()
        .id("details-status")
        .test_support()
        .aria_label(status.clone())
        .child(status_label(health, status, cx));
    fact("Status", label, cx)
}

pub fn fact(name: impl Into<SharedString>, value: impl IntoElement, cx: &App) -> Div {
    div()
        .h_flex()
        .items_start()
        .gap_3()
        .child(
            div()
                .flex_shrink_0()
                .w(rems(6.))
                .text_color(cx.theme().muted_foreground)
                .child(name.into()),
        )
        .child(div().flex_1().min_w_0().child(value))
}
