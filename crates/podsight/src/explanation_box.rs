use gpui_kit::{
    App, ClickEvent, IntoElement, ParentElement, Role, Styled, Window,
    base::TestSupportExt,
    component::{ActiveTheme, IconName, Sizable, StyledExt, button::Button},
    div,
    prelude::*,
};
use podsight_core::Explanation;

use crate::text::{line_icon, text};

/// What is wrong with a pod and what to do about it. `show_logs` opens the logs
/// that the explanation is about, if it is about any.
pub fn explanation_box<F>(
    explanation: &Explanation,
    show_logs: F,
    cx: &App,
) -> impl IntoElement + use<F>
where
    F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
{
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
                .child(text("next-step", next_step))
                .children(explanation.logs.as_ref().map(|logs| {
                    let label = if logs.is_previous {
                        "Show the logs from before the restart"
                    } else {
                        "Show the logs"
                    };
                    Button::new("show-logs")
                        .outline()
                        .small()
                        .self_start()
                        .label(label)
                        .on_click(show_logs)
                })),
        )
}
