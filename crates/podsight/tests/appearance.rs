//! Looks light or dark, like the rest of the system.

mod support;

use gpui_kit::{
    TestAppContext,
    component::{ActiveTheme, Theme, ThemeMode},
};
use support::{contexts, open_with, with_window};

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
