//! Drives the pod list in a headless window against a fake cluster.

mod support;

use gpui_kit::{
    AnyWindowHandle, Pixels, TestAppContext, point, px,
    test::{ClickOptions, TestWindowExt},
};
use support::{
    click, contexts,
    fake_cluster::{CRASHING, FakeCluster, PENDING, RUNNING},
    label, open, press, wait_for_label, with_window,
};

async fn open_cluster(cx: &mut TestAppContext, server: &FakeCluster) -> AnyWindowHandle {
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "status", "Live");
    window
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
async fn the_shortcut_searches_where_the_user_is(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod("shop", "api", RUNNING);
    server.put_pod("shop", "web", RUNNING);
    server.write_log("shop", "api", "ready");
    let window = open_cluster(cx, &server).await;
    search(cx, window, "x");
    assert_eq!(label(cx, window, "pod-count"), "0 of 2");
    search(cx, window, "a");
    assert_eq!(label(cx, window, "pod-count"), "1 of 2", "x was replaced");

    click(cx, window, ("row", 1_usize));
    wait_for_label(cx, window, "details-status", "Running");
    click(cx, window, "Logs");
    wait_for_label(cx, window, "log-status", "1 line");
    search(cx, window, "x");
    assert_eq!(
        label(cx, window, "pod-count"),
        "1 of 2",
        "it is for the logs"
    );

    click(cx, window, ("row", 1_usize));
    search(cx, window, "x");
    assert_eq!(label(cx, window, "pod-count"), "0 of 2");
}

fn search(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    press(cx, window, &["secondary-f"]);
    with_window(cx, window, |window, cx| window.input(text, cx));
    cx.run_until_parked();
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

/// Where the divider on the right of a column is.
fn divider(cx: &mut TestAppContext, window: AnyWindowHandle, column: usize) -> Pixels {
    with_window(cx, window, |window, _| {
        window.find(("col-header", column)).bounds().right()
    })
}

/// Drags the divider on the right of a column, and returns where it was and
/// where it is now.
fn drag_divider(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    column: usize,
    distance: Pixels,
) -> (Pixels, Pixels) {
    let before = divider(cx, window, column);
    with_window(cx, window, |window, cx| {
        let header = window.find(("col-header", column)).bounds();
        let from = point(header.right() - px(1.), header.center().y);
        window.drag(from, from + point(distance, px(0.)), cx);
    });
    cx.run_until_parked();
    (before, divider(cx, window, column))
}

#[gpui_kit::test]
async fn a_divider_follows_the_pointer(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    let window = open_cluster(cx, &server).await;

    // The name column, the first one after it, and one in the middle.
    for column in [0, 1, 3] {
        let before_it = (0..column).map(|other| divider(cx, window, other));
        let others: Vec<_> = before_it.collect();
        for distance in [px(40.), px(-30.)] {
            let (before, after) = drag_divider(cx, window, column, distance);
            assert!(
                (after - before - distance).abs() < px(1.),
                "divider {column} went from {before} to {after}, the pointer moved {distance}"
            );
        }
        for (other, before) in others.into_iter().enumerate() {
            assert_eq!(divider(cx, window, other), before, "divider {other} moved");
        }
    }

    // An update asks for the columns again, which keeps the widths.
    let widths: Vec<_> = (0..5).map(|column| divider(cx, window, column)).collect();
    server.put_pod("shop", "api", RUNNING);
    wait_for_label(cx, window, "pod-count", "2");
    let after: Vec<_> = (0..5).map(|column| divider(cx, window, column)).collect();
    assert_eq!(after, widths);
}

#[gpui_kit::test]
async fn a_double_click_on_a_divider_fits_the_column(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod("shop", "a-pod-with-quite-a-long-name-0", RUNNING);
    let window = open_cluster(cx, &server).await;

    let mut fit = |column| {
        with_window(cx, window, |window, cx| {
            let id = ("col-header", column);
            let header = window.find(id).bounds().size;
            let edge = point(header.width - px(1.), header.height / 2.);
            let twice = ClickOptions::new().with_count(2).with_offset(edge);
            window.click_with_options(id, twice, cx);
        });
        cx.run_until_parked();
        with_window(cx, window, |window, _| {
            window.find(("col-header", column)).bounds().size.width
        })
    };
    let (name, namespace) = (fit(0_usize), fit(1));
    assert!(namespace < px(120.), "{namespace} for a short text");
    assert!(name > namespace * 1.5, "{name} for a long text");
    assert!(name < px(500.), "{name} is more than the text needs");
}

#[gpui_kit::test]
async fn a_click_on_a_header_sorts_within_the_groups(cx: &mut TestAppContext) {
    let restarted =
        |count: u32| RUNNING.replace(r#""restartCount":0"#, &format!(r#""restartCount":{count}"#));
    let server = FakeCluster::start();
    server.put_pod("shop", "a", &restarted(9));
    server.put_pod("shop", "b", &restarted(10));
    server.put_pod("blog", "c", &restarted(0));
    server.put_pod("shop", "z", CRASHING);
    let window = open_cluster(cx, &server).await;
    let usual = ["Needs attention, 1", "z", "Healthy, 3", "c", "a", "b"];
    assert_eq!(rows(cx, window), usual);
    press(cx, window, &["down", "down", "down"]);
    assert_eq!(selected(cx, window).as_deref(), Some("a"));

    let mut sort = |column: usize| {
        click(cx, window, ("col-header", column));
        cx.run_until_parked();
        assert_eq!(selected(cx, window).as_deref(), Some("a"));
        let rows = rows(cx, window);
        assert_eq!(rows[..3], usual[..3], "the groups stay in place");
        rows[3..].join(" ")
    };
    let (name, restarts) = (0, 3);
    assert_eq!(sort(name), "a b c");
    assert_eq!(sort(name), "c b a");
    assert_eq!(sort(name), "c a b", "the usual order is back");
    assert_eq!(sort(name), "a b c");
    assert_eq!(sort(restarts), "b a c", "the most restarts come first");
    assert_eq!(sort(restarts), "c a b");

    // The icon next to the title does the same.
    click(cx, window, ("icon-sort", 0_usize));
    cx.run_until_parked();
    assert_eq!(rows(cx, window)[3..], ["a", "b", "c"]);
    // New pods end up in the right place, and headings are still skipped.
    server.put_pod("shop", "aa", &restarted(0));
    wait_for_label(cx, window, "pod-count", "5");
    assert_eq!(rows(cx, window)[3..], ["a", "aa", "b", "c"]);
    press(cx, window, &["up"]);
    assert_eq!(selected(cx, window).as_deref(), Some("z"));
}

#[gpui_kit::test]
async fn cpu_and_memory_are_shown_and_sorted(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    for name in ["a", "b", "c"] {
        server.put_pod("shop", name, RUNNING);
    }
    server.set_usage("shop", "a", "50m", "1536Mi");
    server.set_usage("shop", "b", "250m", "64Mi");
    let window = open_cluster(cx, &server).await;
    let a = "a, shop, Running, 0, 0.050, 1.5 GiB, ";
    wait_for_label(cx, window, ("row", 1_usize), a);
    let b = "b, shop, Running, 0, 0.250, 64 MiB, ";
    assert!(label(cx, window, ("row", 2_usize)).starts_with(b));
    let c = "c, shop, Running, 0, –, –, ";
    assert!(label(cx, window, ("row", 3_usize)).starts_with(c));

    let mut sort = |column: usize| {
        click(cx, window, ("col-header", column));
        cx.run_until_parked();
        rows(cx, window)[1..].join(" ")
    };
    let (cpu, memory) = (4, 5);
    assert_eq!(sort(cpu), "b a c", "the busiest comes first");
    assert_eq!(sort(memory), "a b c");
    assert_eq!(sort(memory), "c b a");
}

#[gpui_kit::test]
async fn several_namespaces_can_be_combined(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod("blog", "api", RUNNING);
    server.put_pod("shop", "web", RUNNING);
    server.put_pod("test", "job", RUNNING);
    let window = open_cluster(cx, &server).await;
    // The names of the namespaces arrive separately.
    click(cx, window, "namespace");
    wait_for_label(cx, window, ("namespace", 3_usize), "test");
    press(cx, window, &["escape"]);

    pick_namespace(cx, window, "shop");
    wait_for_label(cx, window, "pod-count", "1");
    let lists_of_shop = || {
        let requests = server.requests();
        let is_shop = |path: &&String| *path == "/api/v1/namespaces/shop/pods";
        requests.iter().filter(is_shop).count()
    };
    let before = lists_of_shop();

    // The chosen one comes first: all, shop, blog, test.
    click(cx, window, "namespace");
    cx.run_until_parked();
    assert_eq!(label(cx, window, ("namespace", 1_usize)), "shop");
    click(cx, window, ("tick", 3_usize));
    wait_for_label(cx, window, "pod-count", "2");
    assert_eq!(rows(cx, window), ["Healthy, 2", "web", "job"]);
    assert_eq!(label(cx, window, "namespace"), "Namespace: shop, test");
    // The list is still open.
    click(cx, window, ("tick", 2_usize));
    wait_for_label(cx, window, "pod-count", "3");
    click(cx, window, ("tick", 1_usize));
    wait_for_label(cx, window, "pod-count", "2");
    assert_eq!(rows(cx, window), ["Healthy, 2", "api", "job"]);
    assert!(
        lists_of_shop() <= before + 1,
        "shop was watched all the time, so it was not listed again"
    );

    // They can be grouped, and are followed.
    press(cx, window, &["escape"]);
    click(cx, window, "group-by");
    press(cx, window, &["down", "enter"]);
    server.put_pod("test", "job-2", RUNNING);
    wait_for_label(cx, window, "pod-count", "3");
    assert_eq!(
        rows(cx, window),
        ["blog, 1", "api", "test, 2", "job", "job-2"]
    );

    // The first choice is all of them again.
    click(cx, window, "namespace");
    click(cx, window, ("namespace", 0_usize));
    wait_for_label(cx, window, "pod-count", "4");
    assert_eq!(label(cx, window, "namespace"), "Namespace: All namespaces");
    press(cx, window, &["down"]);
    assert_eq!(selected(cx, window).as_deref(), Some("api"));
}

#[gpui_kit::test]
async fn one_refused_namespace_does_not_hide_the_others(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    server.put_pod("secret", "api", RUNNING);
    server.forbid("/api/v1/namespaces");
    server.forbid("/api/v1/namespaces/secret/pods");
    let window = open_cluster(cx, &server).await;
    pick_namespace(cx, window, "shop");

    // With the keyboard, and a name that is not in the list.
    click(cx, window, "namespace");
    cx.run_until_parked();
    with_window(cx, window, |window, cx| window.input("secret", cx));
    press(cx, window, &["secondary-enter"]);
    wait_for_label(cx, window, "status", "Partly live");
    assert_eq!(
        label(cx, window, "problem"),
        "Some pods are missing or out of date. Reason: you are not allowed to list pods in namespace secret"
    );
    assert_eq!(rows(cx, window), ["Healthy, 1", "web"]);

    // Both are still chosen after reconnecting.
    server.allow_all();
    press(cx, window, &["escape"]);
    click(cx, window, "reconnect");
    wait_for_label(cx, window, "status", "Live");
    assert_eq!(label(cx, window, "pod-count"), "2");
}
