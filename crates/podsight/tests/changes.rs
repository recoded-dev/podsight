//! Changes things in a cluster through the real window.

mod support;

use std::time::Duration;

use gpui_kit::{AnyWindowHandle, TestAppContext, test::TestWindowExt};
use support::{
    click,
    fake_cluster::{FakeCluster, RUNNING},
    label, named_contexts, open, press, wait_for_label, with_window,
};

/// Opens a cluster whose context has this name.
async fn open_cluster(
    cx: &mut TestAppContext,
    server: &FakeCluster,
    context: &str,
) -> AnyWindowHandle {
    let other = ("kind-other", &*server.url);
    let window = open(cx, named_contexts(&[(context, &server.url), other])).await;
    click(
        cx,
        window,
        gpui_kit::SharedString::from(format!("context-{context}")),
    );
    wait_for_label(cx, window, "status", "Live");
    window
}

/// Clicks a button that closes the dialog, and waits until it is gone. Only
/// then does the window have the focus again.
fn close_with(cx: &mut TestAppContext, window: AnyWindowHandle, button: &'static str) {
    click(cx, window, button);
    cx.executor().advance_clock(Duration::from_secs(1));
    assert!(!has_dialog(cx, window));
}

fn has_dialog(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    cx.run_until_parked();
    with_window(cx, window, |window, _| window.try_find("ok").is_some())
}

#[gpui_kit::test]
async fn a_cluster_is_read_only_until_the_user_allows_changes(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    let window = open_cluster(cx, &server, "shop-production").await;
    assert_eq!(label(cx, window, "lock"), "Read-only");

    click(cx, window, "lock");
    assert!(has_dialog(cx, window));
    // Another cluster can't come to the front behind the question.
    press(cx, window, &["secondary-t"]);
    assert_eq!(label(cx, window, "cluster"), "shop-production");
    close_with(cx, window, "cancel");
    assert_eq!(label(cx, window, "lock"), "Read-only");

    click(cx, window, "lock");
    close_with(cx, window, "ok");
    assert_eq!(label(cx, window, "lock"), "Changes allowed");
    // Going back needs no question.
    click(cx, window, "lock");
    assert_eq!(label(cx, window, "lock"), "Read-only");
}

#[gpui_kit::test]
async fn allowing_changes_is_only_for_this_connection(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    let window = open_cluster(cx, &server, "shop-production").await;
    click(cx, window, "lock");
    close_with(cx, window, "ok");
    assert_eq!(label(cx, window, "lock"), "Changes allowed");

    // The same cluster in another workspace has a lock of its own.
    press(cx, window, &["secondary-t"]);
    click(cx, window, "context-shop-production");
    wait_for_label(cx, window, "status", "Live");
    assert_eq!(label(cx, window, "lock"), "Read-only");
    press(cx, window, &["secondary-1"]);
    assert_eq!(label(cx, window, "lock"), "Changes allowed");

    click(cx, window, "switch-cluster");
    click(cx, window, "context-shop-production");
    wait_for_label(cx, window, "status", "Live");
    assert_eq!(label(cx, window, "lock"), "Read-only");

    // Clusters that kind made are for trying things out.
    click(cx, window, "switch-cluster");
    click(cx, window, "context-kind-other");
    wait_for_label(cx, window, "status", "Live");
    assert_eq!(label(cx, window, "lock"), "Changes allowed");
}
