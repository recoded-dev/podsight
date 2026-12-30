use std::rc::Rc;

use gpui_kit::{Action, App, KeyBinding, KeyBindingContextPredicate, Menu, MenuItem, actions};

use crate::{
    cluster_view::{self, GoBack, GoForward},
    palette::OpenPalette,
    workspaces::{self, Close, NewWorkspace},
};

actions!(podsight, [Quit, Hide, HideOthers, ShowAll]);

/// Sets up the keyboard shortcuts and the menu bar. GPUI adds nothing by
/// itself, not even ⌘Q.
pub fn init(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());

    bind(cx, "secondary-q", Quit);
    if cfg!(target_os = "macos") {
        bind(cx, "cmd-h", Hide);
        bind(cx, "alt-cmd-h", HideOthers);
    }
    cluster_view::bind_keys(cx);
    workspaces::bind_keys(cx);

    // The menu shows the shortcuts that are known at this moment.
    cx.set_menus([
        Menu::new("PodSight").items([
            MenuItem::action("Hide PodSight", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit PodSight", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("New Workspace", NewWorkspace),
            MenuItem::action("Close Tab or Workspace", Close),
        ]),
        Menu::new("Go").items([
            MenuItem::action("Go to…", OpenPalette),
            MenuItem::separator(),
            MenuItem::action("Back", GoBack),
            MenuItem::action("Forward", GoForward),
        ]),
        // macOS adds its own items to a menu with this name.
        Menu::new("Window"),
    ]);
}

/// `secondary` in `keys` is ⌘ on macOS and Ctrl elsewhere.
pub fn bind(cx: &mut App, keys: &str, action: impl Action) {
    bind_in(cx, None, keys, action);
}

/// Only where `context` has the focus.
pub fn bind_in(cx: &mut App, context: Option<&str>, keys: &str, action: impl Action) {
    let context = context.map(|context| {
        let context = KeyBindingContextPredicate::parse(context);
        Rc::new(context.expect("a valid context"))
    });
    let binding = KeyBinding::load(keys, Box::new(action), context, false, None, cx);
    cx.bind_keys([binding.expect("a valid shortcut")]);
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Keystroke, TestAppContext};

    use super::*;

    #[gpui_kit::test]
    fn there_is_a_shortcut_to_quit(cx: &mut TestAppContext) {
        cx.update(|cx| {
            init(cx);
            let key = Keystroke::parse_with_os("secondary-q", cx.platform_info().os);
            let bindings = cx.all_bindings_for_input(&[key.expect("a valid shortcut")]);
            assert!(bindings.iter().any(|it| it.action().partial_eq(&Quit)));
        });
    }
}
