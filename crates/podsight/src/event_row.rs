use std::time::SystemTime;

use gpui_kit::{
    App, IntoElement, ParentElement, Role, Styled,
    base::TestSupportExt,
    component::{ActiveTheme, IconName, StyledExt},
    div,
    prelude::*,
};
use podsight_core::PodEvent;

use crate::text::{line_icon, text};

pub fn event_row(
    place: usize,
    event: &PodEvent,
    now: SystemTime,
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (icon, color) = if event.is_warning {
        (IconName::TriangleAlert, theme.yellow)
    } else {
        (IconName::Info, theme.muted_foreground)
    };
    let count = (event.count > 1).then(|| format!("{} times", event.count));
    let age = event.age(now).map(|age| format!("{age} ago"));
    let when = [count, age].into_iter().flatten().collect::<Vec<_>>();
    let when = when.join(", ");
    let small = theme.muted_foreground;
    div()
        .id(("event", place))
        .role(Role::Group)
        .test_support()
        .aria_label(format!("{}, {when}: {}", event.reason, event.message))
        .h_flex()
        .items_start()
        .gap_2()
        .child(line_icon(icon).text_color(color))
        .child(
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .h_flex()
                        .gap_2()
                        .justify_between()
                        .child(div().min_w_0().truncate().child(event.reason.clone()))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_sm()
                                .text_color(small)
                                .child(when),
                        ),
                )
                .child(
                    text("message", event.message.clone())
                        .text_sm()
                        .text_color(small),
                ),
        )
}
