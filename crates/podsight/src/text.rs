use gpui_kit::{
    Context, Rems, SharedString, Styled, Window,
    component::{Icon, IconName, Sizable, input::EditorState, label::Label},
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

/// Many lines of text to read, select, copy and search.
pub fn read_only_editor(window: &mut Window, cx: &mut Context<EditorState>) -> EditorState {
    let mut editor = EditorState::new(window, cx)
        .line_number(false)
        .folding(false)
        .soft_wrap(true)
        .scroll_beyond_last_line(Some(0))
        .active_line_only_when_focused(true);
    // Also keeps the editor from remembering every change to undo it.
    editor.set_readonly(true, cx);
    editor
}

/// Many lines of text to change.
pub fn edit_text(window: &mut Window, cx: &mut Context<EditorState>) -> EditorState {
    EditorState::new(window, cx)
        // Errors mention them.
        .line_number(true)
        .folding(true)
        .soft_wrap(true)
        .scroll_beyond_last_line(Some(0))
}

/// For the start of a sentence.
pub fn upper(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().map(|first| first.to_uppercase());
    first.into_iter().flatten().chain(letters).collect()
}

/// An icon next to the first of several lines.
pub fn line_icon(icon: IconName) -> Icon {
    // Half of what the line is higher than the icon.
    Icon::new(icon).small().mt(rems(0.3125)).flex_shrink_0()
}
