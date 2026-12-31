//! Reads the logs of a pod or a workload, in the panel next to the list.

mod support;

use gpui_kit::{AnyWindowHandle, ScrollDelta, TestAppContext, point, px, test::TestWindowExt};
use support::{
    click, click_label, contexts,
    fake_cluster::{APP, FakeCluster, PENDING, RUNNING},
    label, open, press, wait_for_label, with_window,
};

async fn open_logs(cx: &mut TestAppContext, server: &FakeCluster) -> AnyWindowHandle {
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "count", "1");
    click(cx, window, ("row", 1_usize));
    wait_for_label(cx, window, "details-status", "");
    click(cx, window, "Logs");
    cx.run_until_parked();
    window
}

const TWO_CONTAINERS: &str =
    r#""containers":[{"name":"app","image":"shop/app:2"},{"name":"proxy","image":"shop/proxy:1"}]"#;

/// Crashed, and runs again since a moment ago.
const RESTARTED: &str = r#"{"phase":"Running","containerStatuses":[{"name":"app","image":"","imageID":"","ready":false,"restartCount":3,"state":{"running":{}},"lastState":{"terminated":{"exitCode":1,"reason":"Error"}}}]}"#;

fn running() -> FakeCluster {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    server
}

/// Reads the logs like a user would take them somewhere else.
fn copy_all(cx: &mut TestAppContext, window: AnyWindowHandle) -> String {
    click(cx, window, "log");
    press(cx, window, &["secondary-a", "secondary-c"]);
    let copied = cx.read_from_clipboard().and_then(|copied| copied.text());
    copied.unwrap_or_default()
}

fn scroll(cx: &mut TestAppContext, window: AnyWindowHandle, lines: f32) {
    with_window(cx, window, |window, cx| {
        window.scroll(
            "log",
            ScrollDelta::Pixels(point(px(0.), px(20. * lines))),
            cx,
        );
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
async fn logs_appear_while_the_container_writes_them(cx: &mut TestAppContext) {
    let server = running();
    let window = open_logs(cx, &server).await;
    wait_for_label(cx, window, "log-empty", "The container has not written");
    server.write_log("shop", "web", "\u{1b}[32mstarted\u{1b}[0m");
    wait_for_label(cx, window, "log-status", "1 line");
    server.write_log("shop", "web", "ready");
    wait_for_label(cx, window, "log-status", "2 lines");
    assert_eq!(copy_all(cx, window), "started\nready");
}

#[gpui_kit::test]
async fn logs_continue_after_the_container_starts_again(cx: &mut TestAppContext) {
    let server = running();
    server.write_log("shop", "web", "one");
    server.close_log("shop", "web");
    let window = open_logs(cx, &server).await;
    wait_for_label(cx, window, "log-status", "The container stopped. 1 line");
    server.write_log("shop", "web", "two");
    server.put_pod("shop", "web", RUNNING);
    wait_for_label(cx, window, "log-status", "2 lines");
}

#[gpui_kit::test]
async fn says_why_there_are_no_logs(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", PENDING);
    let window = open_logs(cx, &server).await;
    wait_for_label(
        cx,
        window,
        "log-empty",
        "There are no logs yet. Kubernetes says: container app in pod web is waiting to start",
    );

    let server = running();
    server.forbid("/api/v1/namespaces/shop/pods/web/log");
    let window = open_logs(cx, &server).await;
    wait_for_label(
        cx,
        window,
        "log-problem",
        "The logs could not be loaded. Reason: you are not allowed to read the logs",
    );
}

#[gpui_kit::test]
async fn the_text_keeps_still_while_the_user_reads(cx: &mut TestAppContext) {
    let server = running();
    for number in 0..300 {
        server.write_log("shop", "web", &format!("line {number}"));
    }
    let window = open_logs(cx, &server).await;
    wait_for_label(cx, window, "log-status", "300 lines");
    assert_eq!(label(cx, window, "log-end"), "", "it shows the end");

    scroll(cx, window, 10.);
    assert_eq!(label(cx, window, "log-end"), "Go to the end");
    server.write_log("shop", "web", "new");
    wait_for_label(cx, window, "log-end", "1 new line");
    assert_eq!(label(cx, window, "log-status"), "300 lines");

    // Scrolling back to the end works as well as the button.
    scroll(cx, window, -20.);
    wait_for_label(cx, window, "log-status", "301 lines");
    assert_eq!(label(cx, window, "log-end"), "");

    // Selected text would move, or be lost.
    assert!(copy_all(cx, window).ends_with("line 299\nnew"));
    server.write_log("shop", "web", "newer");
    wait_for_label(cx, window, "log-end", "1 new line");
    click(cx, window, "log-end");
    wait_for_label(cx, window, "log-status", "302 lines");
    assert_eq!(label(cx, window, "log-end"), "");
}

#[gpui_kit::test]
async fn an_explanation_leads_to_the_logs_from_before_the_crash(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RESTARTED);
    server.write_log("shop", "web", "cannot read config.json");
    server.restart_log("shop", "web");
    server.write_log("shop", "web", "starting");
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "count", "1");
    click(cx, window, ("row", 1_usize));
    wait_for_label(cx, window, "explanation", "The program keeps crashing");
    click(cx, window, "show-logs");
    wait_for_label(cx, window, "log-run", "Before the last restart");
    wait_for_label(cx, window, "log-status", "1 line");
    assert_eq!(copy_all(cx, window), "cannot read config.json");

    click(cx, window, "Overview");
    cx.run_until_parked();
    assert!(label(cx, window, "explanation").starts_with("The program keeps crashing"));
}

#[gpui_kit::test]
async fn the_logs_can_be_searched(cx: &mut TestAppContext) {
    let server = running();
    server.write_log("shop", "web", "one error");
    let window = open_logs(cx, &server).await;
    wait_for_label(cx, window, "log-status", "1 line");
    press(cx, window, &["secondary-f"]);
    with_window(cx, window, |window, cx| window.input("error", cx));
    cx.run_until_parked();
    press(cx, window, &["enter"]);
    server.write_log("shop", "web", "another error");
    // It waits, because it would move the match that the user looks at.
    wait_for_label(cx, window, "log-end", "1 new line");

    press(cx, window, &["escape"]);
    wait_for_label(cx, window, "log-status", "2 lines");
    assert_eq!(label(cx, window, "log-end"), "");
    press(cx, window, &["escape"]);
    assert_eq!(label(cx, window, "details-of"), "");
}

#[gpui_kit::test]
async fn all_containers_can_be_read_together(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod_with_spec("shop", "web", TWO_CONTAINERS, RUNNING);
    server.write_log("shop", "web/proxy", "listening");
    server.write_log("shop", "web", "started");
    let window = open_logs(cx, &server).await;
    wait_for_label(cx, window, "log-container", "Container: ");
    click(cx, window, "log-container");
    cx.run_until_parked();
    press(cx, window, &["up", "enter"]);
    wait_for_label(cx, window, "log-container", "All containers");
    wait_for_label(cx, window, "log-status", "2 lines");
    assert_eq!(copy_all(cx, window), "proxy | listening\napp   | started");
}

#[gpui_kit::test]
async fn new_lines_appear_after_clearing_a_long_log(cx: &mut TestAppContext) {
    let server = running();
    for n in 0..200 {
        server.write_log("shop", "web", &format!("line {n}"));
    }
    let window = open_logs(cx, &server).await;
    wait_for_label(cx, window, "log-status", "200 lines");
    click(cx, window, "log-clear");
    server.write_log("shop", "web", "new");
    wait_for_label(cx, window, "log-status", "1 line");
    assert_eq!(copy_all(cx, window), "new");
}

#[gpui_kit::test]
async fn another_container_appears_after_a_long_log(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod_with_spec("shop", "web", TWO_CONTAINERS, RUNNING);
    for n in 0..200 {
        server.write_log("shop", "web", &format!("line {n}"));
    }
    server.write_log("shop", "web/proxy", "listening");
    let window = open_logs(cx, &server).await;
    wait_for_label(cx, window, "log-status", "200 lines");
    click(cx, window, "log-container");
    cx.run_until_parked();
    press(cx, window, &["down", "enter"]);
    wait_for_label(cx, window, "log-container", "Container: proxy");
    wait_for_label(cx, window, "log-status", "1 line");
}

#[gpui_kit::test]
async fn logs_can_be_cleared(cx: &mut TestAppContext) {
    let server = running();
    server.write_log("shop", "web", "old");
    let window = open_logs(cx, &server).await;
    wait_for_label(cx, window, "log-status", "1 line");
    // Also from within the text, while searching.
    click(cx, window, "log");
    press(cx, window, &["secondary-f", "secondary-k"]);
    assert_eq!(
        label(cx, window, "log-empty"),
        "Cleared. New lines appear here."
    );
    server.write_log("shop", "web", "new");
    wait_for_label(cx, window, "log-status", "1 line");
    assert_eq!(copy_all(cx, window), "new");

    click(cx, window, "log-clear");
    click(cx, window, "log-earlier");
    wait_for_label(cx, window, "log-status", "2 lines");
    assert_eq!(copy_all(cx, window), "old\nnew");
    press(cx, window, &["secondary-k", "escape"]);
    assert_eq!(label(cx, window, "details-of"), "", "shortcuts still work");
}

#[gpui_kit::test]
async fn a_page_stays_as_it_was_behind_another(cx: &mut TestAppContext) {
    let server = running();
    server.write_log("shop", "web", "one");
    let window = open_logs(cx, &server).await;
    wait_for_label(cx, window, "log-status", "1 line");

    // The focus is in the log, which goes away.
    click(cx, window, "log");
    click(cx, window, "Overview");
    wait_for_label(cx, window, "details-status", "Running");
    assert_eq!(label(cx, window, "log-status"), "");
    click(cx, window, "Logs");
    cx.run_until_parked();
    assert_eq!(label(cx, window, "log-status"), "1 line", "still there");
    press(cx, window, &["escape"]);
    assert_eq!(label(cx, window, "details-of"), "", "closed at once");
}

fn put_pod_of_deployment(server: &FakeCluster, name: &str) {
    let metadata = r#""labels":{"app":"web"},"ownerReferences":[{"apiVersion":"apps/v1","kind":"ReplicaSet","name":"web-7d","uid":"1","controller":true}],"#;
    server.put_pod_with_metadata("shop", name, metadata, APP, RUNNING);
}

/// Opens the logs of the Deployment `web`, whose pods have the label.
async fn open_logs_of_deployment(cx: &mut TestAppContext, server: &FakeCluster) -> AnyWindowHandle {
    let name = [("Name", "string")];
    server.add_kind("apps/v1", "deployments", "Deployment", true, &name);
    let spec = r#""spec":{"selector":{"matchLabels":{"app":"web"}}}"#;
    server.put_object("deployments", "shop", "web", r#""web""#, "", spec);
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "cluster", "kind-dev");
    click_label(cx, window, "Deployments");
    wait_for_label(cx, window, "count", "1");
    click(cx, window, ("row", 1_usize));
    wait_for_label(cx, window, "details-of", "web");
    click(cx, window, "Logs");
    cx.run_until_parked();
    window
}

#[gpui_kit::test]
async fn the_pods_of_a_deployment_are_read_together(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    for (pod, line) in [("web-7d-aaaaa", "one"), ("web-7d-bbbbb", "two")] {
        put_pod_of_deployment(&server, pod);
        server.write_log("shop", pod, line);
    }
    // It has nothing to do with the Deployment.
    server.put_pod("shop", "other", RUNNING);
    server.write_log("shop", "other", "not this");
    let window = open_logs_of_deployment(cx, &server).await;
    wait_for_label(cx, window, "log-status", "2 lines");
    assert_eq!(copy_all(cx, window), "aaaaa | one\nbbbbb | two");
    press(cx, window, &["down"]);

    // A new version takes over.
    put_pod_of_deployment(&server, "web-8f-ccccc");
    server.write_log("shop", "web-8f-ccccc", "three");
    wait_for_label(cx, window, "log-status", "3 lines");
    server.close_log("shop", "web-7d-aaaaa");
    server.delete_pod("shop", "web-7d-aaaaa");
    server.write_log("shop", "web-8f-ccccc", "four");
    wait_for_label(cx, window, "log-status", "4 lines");
    assert_eq!(
        copy_all(cx, window),
        "aaaaa | one\nbbbbb | two\nccccc | three\nccccc | four"
    );
}

#[gpui_kit::test]
async fn a_deployment_without_pods_says_so(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    let window = open_logs_of_deployment(cx, &server).await;
    wait_for_label(cx, window, "log-empty", "There are no pods now");
    put_pod_of_deployment(&server, "web-7d-aaaaa");
    server.write_log("shop", "web-7d-aaaaa", "started");
    wait_for_label(cx, window, "log-status", "1 line");
}

#[gpui_kit::test]
async fn a_large_deployment_says_which_logs_are_missing(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    for number in 0..21 {
        put_pod_of_deployment(&server, &format!("web-7d-{number}"));
    }
    server.write_log("shop", "web-7d-0", "one");
    let window = open_logs_of_deployment(cx, &server).await;
    wait_for_label(cx, window, "log-status", "Only 20 of 21 pods");
}
