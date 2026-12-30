//! Looks light or dark, like the rest of the system.

mod support;

use gpui_kit::{
    TestAppContext,
    component::{ActiveTheme, Theme, ThemeMode},
    rgb,
};
use support::{contexts, open, open_with, with_window};

/// The system is light in tests, and gpui-kit has no way to change that here.
/// So this starts with the other one.
#[gpui_kit::test]
async fn the_window_looks_like_the_system(cx: &mut TestAppContext) {
    let contexts = contexts("http://127.0.0.1:1");
    let window = open_with(cx, contexts, |cx| {
        Theme::change(ThemeMode::Dark, None, cx);
    })
    .await;
    let is_dark = with_window(cx, window, |_, cx| cx.theme().is_dark());
    assert!(!is_dark);
}

/// Windows and Linux use it to find the icon and to group the windows. The
/// packages in `script` name it too.
#[gpui_kit::test]
async fn the_system_knows_which_app_it_is(cx: &mut TestAppContext) {
    open(cx, contexts("http://127.0.0.1:1")).await;
    let identity = Some(("app.podsight.desktop".into(), "PodSight".into()));
    assert_eq!(cx.app_identity(), identity);
}

#[gpui_kit::test]
async fn dark_is_gray_and_not_black(cx: &mut TestAppContext) {
    let window = open(cx, contexts("http://127.0.0.1:1")).await;
    for mode in [ThemeMode::Dark, ThemeMode::Light, ThemeMode::Dark] {
        cx.update(|cx| Theme::change(mode, None, cx));
    }
    let background = with_window(cx, window, |_, cx| cx.theme().background);
    assert_eq!(background, rgb(0x1e1e1e).into());
    let editor = with_window(cx, window, |_, cx| {
        cx.theme().highlight_theme.style.editor_background
    });
    assert_eq!(editor, Some(background));
}
