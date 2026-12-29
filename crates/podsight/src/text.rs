use gpui_kit::{
    Rems, SharedString, Styled,
    component::{Icon, IconName, Sizable, label::Label},
    rems,
};

pub const LINE_HEIGHT: Rems = Rems(1.5);

/// Text that the user can select and copy. A label has a line height of its
/// own, which wouldn't line up with other text.
pub fn text(id: &'static str, text: impl Into<SharedString>) -> Label {
    Label::new(text)
        .id(id)
        .selectable(true)
        .line_height(LINE_HEIGHT)
}

/// An icon next to the first of several lines.
pub fn line_icon(icon: IconName) -> Icon {
    // Half of what the line is higher than the icon.
    Icon::new(icon).small().mt(rems(0.3125)).flex_shrink_0()
}
