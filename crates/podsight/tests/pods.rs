//! Drives the pod list in a headless window against a fake cluster.

mod support;

use gpui_kit::{AnyWindowHandle, TestAppContext, test::TestWindowExt};
use support::{
    click, contexts,
    fake_cluster::{CRASHING, FakeCluster, PENDING, RUNNING},
    label, open, wait_for_label, with_window,
};

async fn open_cluster(cx: &mut TestAppContext, server: &FakeCluster) -> AnyWindowHandle {
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "status", "Live");
    window
}

fn press(cx: &mut TestAppContext, window: AnyWindowHandle, keys: &[&str]) {
    for key in keys {
        with_window(cx, window, |window, cx| window.press(key, cx));
        cx.run_until_parked();
    }
}

/// The visible rows, shortened to the pod's name or the whole heading.
fn rows(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    let labels = (0_usize..).map(|row| label(cx, window, ("row", row)));
    labels
        .take_while(|label| !label.is_empty())
        .map(|label| match label.split(", ").collect::<Vec<_>>()[..] {
            [name, _, _, ..] => name.to_owned(),
            _ => label,
        })
        .collect()
}

fn selected(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<String> {
    let row = with_window(cx, window, |window, _| {
        (0_usize..100).find(|row| {
            let element = window.try_find(("row", *row));
            element.is_some_and(|element| element.selected() == Some(true))
        })
    });
    Some(rows(cx, window).swap_remove(row?))
}

#[gpui_kit::test]
async fn shows_pods_and_keeps_them_current(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    let window = open_cluster(cx, &server).await;
    assert_eq!(label(cx, window, "pod-count"), "1");
    assert!(label(cx, window, ("row", 1_usize)).starts_with("web, shop, Running, 0, "));

    server.put_pod("shop", "api", CRASHING);
    wait_for_label(cx, window, "pod-count", "2");
    assert!(label(cx, window, ("row", 1_usize)).starts_with("api, shop, CrashLoopBackOff, 14, "));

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
    assert_eq!(rows(cx, window), ["Healthy, 1", "web"]);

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
        "The pods could not be loaded. Reason: you are not allowed to list pods in all namespaces. Choose one namespace instead"
    );

    server.allow_all();
    click(cx, window, "reconnect");
    wait_for_label(cx, window, "status", "Live");
}

#[gpui_kit::test]
async fn pods_can_be_grouped(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    server.put_pod("shop", "stuck", PENDING);
    server.put_pod("blog", "api", CRASHING);
    let window = open_cluster(cx, &server).await;
    assert_eq!(
        rows(cx, window),
        ["Needs attention, 2", "api", "stuck", "Healthy, 1", "web"]
    );

    // The menu opens at the current option.
    click(cx, window, "group-by");
    press(cx, window, &["down", "enter"]);
    assert_eq!(
        rows(cx, window),
        ["blog, 1", "api", "shop, 2", "stuck", "web"]
    );

    click(cx, window, "group-by");
    press(cx, window, &["down", "enter"]);
    assert_eq!(
        rows(cx, window),
        ["No node yet, 1", "stuck", "worker, 2", "api", "web"]
    );

    click(cx, window, "group-by");
    press(cx, window, &["down", "enter"]);
    assert_eq!(rows(cx, window), ["api", "stuck", "web"]);
}

#[gpui_kit::test]
async fn the_filter_searches_names(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    server.put_pod("shop", "web-db", CRASHING);
    server.put_pod("shop", "api", RUNNING);
    let window = open_cluster(cx, &server).await;

    click(cx, window, "filter");
    with_window(cx, window, |window, cx| window.input(" WEB", cx));
    cx.run_until_parked();
    assert_eq!(label(cx, window, "pod-count"), "2 of 3");
    assert_eq!(
        rows(cx, window),
        ["Needs attention, 1", "web-db", "Healthy, 1", "web"]
    );

    // New pods are filtered too.
    server.put_pod("shop", "web-2", RUNNING);
    server.put_pod("shop", "api-2", RUNNING);
    wait_for_label(cx, window, "pod-count", "3 of 5");

    with_window(cx, window, |window, cx| window.input("x", cx));
    cx.run_until_parked();
    assert_eq!(label(cx, window, "pod-count"), "0 of 5");
}

#[gpui_kit::test]
async fn the_selection_skips_headings_and_follows_its_pod(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod("shop", "a", CRASHING);
    server.put_pod("shop", "b", RUNNING);
    server.put_pod("shop", "c", RUNNING);
    let window = open_cluster(cx, &server).await;

    // The keyboard works without clicking the table first.
    press(cx, window, &["down"]);
    assert_eq!(selected(cx, window).as_deref(), Some("a"));
    press(cx, window, &["down"]);
    assert_eq!(selected(cx, window).as_deref(), Some("b"));
    press(cx, window, &["up"]);
    assert_eq!(selected(cx, window).as_deref(), Some("a"));
    press(cx, window, &["up"]);
    assert_eq!(selected(cx, window).as_deref(), Some("a"));
    click(cx, window, ("row", 2_usize));
    cx.run_until_parked();
    assert_eq!(selected(cx, window).as_deref(), Some("b"));

    // The pod moves to another group, and stays selected.
    server.put_pod("shop", "b", CRASHING);
    wait_for_label(cx, window, ("row", 0_usize), "Needs attention, 2");
    assert_eq!(selected(cx, window).as_deref(), Some("b"));
    press(cx, window, &["down"]);
    assert_eq!(selected(cx, window).as_deref(), Some("c"));
    press(cx, window, &["up"]);
    assert_eq!(selected(cx, window).as_deref(), Some("b"));
}

#[gpui_kit::test]
async fn thousands_of_pods_draw_only_the_visible_ones(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    for index in 0..5000 {
        server.put_pod("shop", &format!("web-{index:04}"), RUNNING);
    }
    let window = open_cluster(cx, &server).await;
    assert_eq!(label(cx, window, "pod-count"), "5000");

    press(cx, window, &["down", "end"]);
    let last = label(cx, window, ("row", 5000_usize));
    assert!(last.starts_with("web-4999, "), "{last:?}");
    let drawn = with_window(cx, window, |window, _| {
        let is_drawn = |row: &usize| window.try_find(("row", *row)).is_some();
        (0..=5000).filter(is_drawn).count()
    });
    assert!((1..200).contains(&drawn), "{drawn} rows are drawn");
}

/// Opens the switcher, types into its search field and picks the first match.
fn pick_namespace(cx: &mut TestAppContext, window: AnyWindowHandle, name: &str) {
    click(cx, window, "namespace");
    cx.run_until_parked();
    with_window(cx, window, |window, cx| window.input(name, cx));
    cx.run_until_parked();
    press(cx, window, &["enter"]);
}

#[gpui_kit::test]
async fn the_namespace_can_be_switched(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    server.put_pod("blog", "api", RUNNING);
    let window = open_cluster(cx, &server).await;
    assert_eq!(rows(cx, window), ["Healthy, 2", "api", "web"]);

    pick_namespace(cx, window, "shop");
    wait_for_label(cx, window, "pod-count", "1");
    assert_eq!(rows(cx, window), ["Healthy, 1", "web"]);
    // The keyboard is back on the pods.
    press(cx, window, &["down"]);
    assert_eq!(selected(cx, window).as_deref(), Some("web"));

    pick_namespace(cx, window, "all name");
    wait_for_label(cx, window, "pod-count", "2");
}

#[gpui_kit::test]
async fn a_namespace_can_be_typed_when_listing_is_forbidden(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    server.put_pod("blog", "api", RUNNING);
    server.forbid("/api/v1/namespaces");
    server.forbid("/api/v1/pods");
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "status", "Not updating");

    pick_namespace(cx, window, "shop");
    wait_for_label(cx, window, "status", "Live");
    assert_eq!(rows(cx, window), ["Healthy, 1", "web"]);
    assert_eq!(label(cx, window, "problem"), "");
}

#[gpui_kit::test]
async fn reconnecting_keeps_the_namespace(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    server.put_pod("blog", "api", RUNNING);
    server.forbid("/api/v1/namespaces/shop/pods");
    let window = open_cluster(cx, &server).await;
    pick_namespace(cx, window, "shop");
    wait_for_label(cx, window, "status", "Not updating");

    server.allow_all();
    click(cx, window, "reconnect");
    wait_for_label(cx, window, "status", "Live");
    assert_eq!(rows(cx, window), ["Healthy, 1", "web"]);
}
