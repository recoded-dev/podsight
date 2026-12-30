use std::rc::Rc;

use gpui_kit::{App, component::Theme, rgb};

/// Makes the dark theme dark gray. gpui-kit's own is almost black, which is
/// harsh next to other apps.
///
/// Its colours are layers on top of each other, so they all move up together.
/// What is not named here, such as text and the colours of a status, stays.
pub fn init(cx: &mut App) {
    const PAGE: &str = "#1e1e1e";
    const BAR: &str = "#262626";
    const RAISED: &str = "#303030";
    const HOVERED: &str = "#383838";
    const BORDER: &str = "#3a3a3a";

    Theme::update(cx, |theme| {
        let mut dark = (*theme.dark_theme).clone();
        let colors = &mut dark.colors;
        let layers = [
            (
                PAGE,
                vec![
                    &mut colors.background,
                    &mut colors.accordion,
                    &mut colors.group_box,
                    &mut colors.list,
                    &mut colors.sidebar,
                    &mut colors.tab_active,
                    &mut colors.table,
                ],
            ),
            (
                BAR,
                vec![
                    &mut colors.description_list_label,
                    &mut colors.list_even,
                    &mut colors.list_head,
                    &mut colors.popover,
                    &mut colors.secondary_active,
                    &mut colors.status_bar,
                    &mut colors.tab_bar,
                    &mut colors.tab_bar_segmented,
                    &mut colors.title_bar,
                ],
            ),
            (
                RAISED,
                vec![
                    &mut colors.accent,
                    &mut colors.muted,
                    &mut colors.secondary,
                    &mut colors.sidebar_accent,
                    &mut colors.skeleton,
                ],
            ),
            (HOVERED, vec![&mut colors.secondary_hover]),
            (
                BORDER,
                vec![
                    &mut colors.border,
                    &mut colors.input,
                    &mut colors.sidebar_border,
                    &mut colors.status_bar_border,
                    &mut colors.table_row_border,
                    &mut colors.title_bar_border,
                    &mut colors.window_border,
                ],
            ),
        ];
        for (color, places) in layers {
            for place in places {
                *place = Some(color.into());
            }
        }
        // Text that can be edited has its own colours, next to the line numbers.
        if let Some(editor) = &mut dark.highlight {
            editor.editor_background = Some(rgb(0x1e1e1e).into());
            editor.editor_active_line = Some(rgb(0x262626).into());
        }
        theme.dark_theme = Rc::new(dark);
    });
}
