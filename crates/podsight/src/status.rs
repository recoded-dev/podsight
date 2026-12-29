use gpui_kit::{
    App, Div, ParentElement, Rems, SharedString, Styled,
    component::{ActiveTheme, Icon, IconName, StyledExt},
    div,
};
use podsight_core::Health;

pub const STATUS_ICON: Rems = Rems(0.875);
pub const STATUS_GAP: Rems = Rems(0.5);

/// The icons differ in shape too, because not everyone can tell the colours
/// apart.
pub fn status_label(health: Health, status: impl Into<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    let (icon, color) = match health {
        Health::NeedsAttention => (IconName::TriangleAlert, theme.red),
        Health::Changing => (IconName::LoaderCircle, theme.muted_foreground),
        Health::Healthy => (IconName::CircleCheck, theme.green),
    };
    div()
        .h_flex()
        .gap(STATUS_GAP)
        .child(
            Icon::new(icon)
                .size(STATUS_ICON)
                .flex_shrink_0()
                .text_color(color),
        )
        .child(div().min_w_0().truncate().child(status.into()))
}
