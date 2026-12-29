//! Drives several workspaces next to each other in a headless window.

mod support;

use gpui_kit::{AnyWindowHandle, TestAppContext, test::TestWindowExt};
use support::{
    click, contexts,
    fake_cluster::{CRASHING, FakeCluster, RUNNING},
    label, named_contexts, open, press, wait_for_label, with_window,
};

fn is_shown(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> bool {
    with_window(cx, window, |window, _| window.try_find(id).is_some())
}

/// The cluster on screen, or nothing on the start page.
fn cluster(cx: &mut TestAppContext, window: AnyWindowHandle) -> String {
    label(cx, window, "cluster")
}

/// Two workspaces: `kind-dev`, and `shop-staging` in front of it.
async fn open_two(
    cx: &mut TestAppContext,
    dev: &FakeCluster,
    staging: &FakeCluster,
) -> AnyWindowHandle {
    let servers = [("kind-dev", &*dev.url), ("shop-staging", &*staging.url)];
    let window = open(cx, named_contexts(&servers)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "status", "Live");
    click(cx, window, "new-workspace");
    click(cx, window, "context-shop-staging");
    wait_for_label(cx, window, "status", "Live");
    window
}

#[gpui_kit::test]
async fn workspaces_in_the_background_stay_current(cx: &mut TestAppContext) {
    let (dev, staging) = (FakeCluster::start(), FakeCluster::start());
    dev.put_pod("shop", "web", RUNNING);
    let window = open_two(cx, &dev, &staging).await;
    assert_eq!(cluster(cx, window), "shop-staging");
    assert_eq!(label(cx, window, ("workspace", 0_usize)), "kind-dev");

    dev.put_pod("shop", "api", CRASHING);
    wait_for_label(
        cx,
        window,
        ("workspace", 0_usize),
        "kind-dev, 1 needs attention",
    );

    click(cx, window, ("workspace", 0_usize));
    assert_eq!(cluster(cx, window), "kind-dev");
    assert_eq!(label(cx, window, "pod-count"), "2");
}

#[gpui_kit::test]
async fn a_workspace_keeps_its_filter(cx: &mut TestAppContext) {
    let (dev, staging) = (FakeCluster::start(), FakeCluster::start());
    staging.put_pod("shop", "web", RUNNING);
    staging.put_pod("shop", "api", RUNNING);
    let window = open_two(cx, &dev, &staging).await;
    click(cx, window, "filter");
    with_window(cx, window, |window, cx| window.input("web", cx));
    cx.run_until_parked();
    assert_eq!(label(cx, window, "pod-count"), "1 of 2");

    press(cx, window, &["secondary-1"]);
    assert_eq!(label(cx, window, "pod-count"), "0");
    press(cx, window, &["secondary-2"]);
    assert_eq!(label(cx, window, "pod-count"), "1 of 2");
}

#[gpui_kit::test]
async fn shortcuts_open_show_and_close_workspaces(cx: &mut TestAppContext) {
    let (dev, staging) = (FakeCluster::start(), FakeCluster::start());
    let window = open_two(cx, &dev, &staging).await;
    assert_eq!(cluster(cx, window), "shop-staging");

    press(cx, window, &["secondary-1"]);
    assert_eq!(cluster(cx, window), "kind-dev");
    // There is no ninth workspace.
    press(cx, window, &["secondary-9"]);
    assert_eq!(cluster(cx, window), "kind-dev");

    press(cx, window, &["secondary-t"]);
    assert_eq!(cluster(cx, window), "");
    assert!(is_shown(cx, window, "context-kind-dev"));
    press(cx, window, &["secondary-w"]);
    assert_eq!(cluster(cx, window), "shop-staging");
    press(cx, window, &["secondary-w"]);
    assert_eq!(cluster(cx, window), "kind-dev");

    // There is always one workspace.
    press(cx, window, &["secondary-w"]);
    assert_eq!(cluster(cx, window), "");
    assert!(is_shown(cx, window, "context-kind-dev"));
    press(cx, window, &["secondary-t"]);
    assert!(is_shown(cx, window, "context-kind-dev"));
}

#[gpui_kit::test]
async fn a_workspace_can_be_closed_with_the_mouse(cx: &mut TestAppContext) {
    let (dev, staging) = (FakeCluster::start(), FakeCluster::start());
    let window = open_two(cx, &dev, &staging).await;
    with_window(cx, window, |window, cx| {
        window.right_click(("workspace", 1_usize), cx);
    });
    cx.run_until_parked();
    press(cx, window, &["down", "enter"]);
    assert_eq!(cluster(cx, window), "kind-dev");

    // Closing it must not leave the keyboard without a place to go.
    press(cx, window, &["secondary-t"]);
    assert!(is_shown(cx, window, "context-kind-dev"));
}

#[gpui_kit::test]
async fn connecting_in_the_background_does_not_take_the_focus(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    with_window(cx, window, |window, cx| window.press("secondary-t", cx));
    wait_for_label(cx, window, ("workspace", 0_usize), "kind-dev");

    with_window(cx, window, |window, cx| window.input("nothing", cx));
    cx.run_until_parked();
    assert!(!is_shown(cx, window, "context-kind-dev"));
}
