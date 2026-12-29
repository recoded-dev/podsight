//! Drives the pod list in a headless window against a fake cluster.

mod support;

use gpui_kit::{AnyWindowHandle, TestAppContext};
use support::{
    click, contexts,
    fake_cluster::{CRASHING, FakeCluster, RUNNING},
    label, open, wait_for_label,
};

async fn open_cluster(cx: &mut TestAppContext, server: &FakeCluster) -> AnyWindowHandle {
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "status", "Live");
    window
}

#[gpui_kit::test]
async fn shows_pods_and_keeps_them_current(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    let window = open_cluster(cx, &server).await;
    assert_eq!(label(cx, window, "pod-count"), "1");
    assert!(label(cx, window, ("row", 0_usize)).starts_with("web, shop, Running, 0, "));

    server.put_pod("shop", "api", CRASHING);
    wait_for_label(cx, window, "pod-count", "2");
    assert!(label(cx, window, ("row", 0_usize)).starts_with("api, shop, CrashLoopBackOff, 14, "));

    server.delete_pod("shop", "api");
    wait_for_label(cx, window, "pod-count", "1");
}

#[gpui_kit::test]
async fn old_pods_stay_visible_while_reconnecting(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    let window = open_cluster(cx, &server).await;

    server.stop();
    wait_for_label(cx, window, "status", "Reconnecting");
    assert!(label(cx, window, "problem").starts_with("These pods may be out of date."));
    assert!(label(cx, window, ("row", 0_usize)).starts_with("web, "));

    server.start_again();
    wait_for_label(cx, window, "status", "Live");
    assert_eq!(label(cx, window, "problem"), "");
}

#[gpui_kit::test]
async fn missing_permission_is_explained(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.forbid("/api/v1/pods");
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "status", "Not updating");
    assert_eq!(
        label(cx, window, "problem"),
        "The pods could not be loaded. Reason: you are not allowed to list pods in all namespaces"
    );

    server.allow_all();
    click(cx, window, "reconnect");
    wait_for_label(cx, window, "status", "Live");
}
