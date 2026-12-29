use gpui_kit::{
    App, IntoElement, ParentElement, Role, Styled,
    base::TestSupportExt,
    component::{ActiveTheme, IconName, StyledExt},
    div,
    prelude::*,
};
use podsight_core::Explanation;

use crate::text::{line_icon, text};

/// What is wrong with a pod and what to do about it.
pub fn explanation_box(explanation: &Explanation, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let next_step = format!("Next step: {}", explanation.next_step);
    div()
        .id("explanation")
        .role(Role::Group)
        .test_support()
        .aria_label(format!(
            "{}. {} {next_step}",
            explanation.title, explanation.cause
        ))
        .h_flex()
        .items_start()
        .gap_2()
        .p_3()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted)
        .child(line_icon(IconName::TriangleAlert).text_color(theme.red))
        .child(
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(div().font_semibold().child(explanation.title.clone()))
                .child(text("cause", explanation.cause.clone()))
                .child(text("next-step", next_step)),
        )
}
