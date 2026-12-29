//! Pieces that the overviews of all kinds have in common.

use gpui_kit::{
    App, Div, IntoElement, ParentElement, SharedString, Styled,
    component::{ActiveTheme, StyledExt},
    div, rems,
};

pub fn section(title: impl Into<SharedString>, cx: &App) -> Div {
    div().v_flex().gap_2().child(
        div()
            .text_sm()
            .font_semibold()
            .text_color(cx.theme().muted_foreground)
            .child(title.into()),
    )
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
