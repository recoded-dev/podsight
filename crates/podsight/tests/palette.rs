//! Goes to things by name.

mod support;

use gpui_kit::{AnyWindowHandle, Role, TestAppContext, test::TestWindowExt};
use support::{
    click, click_label, contexts,
    fake_cluster::{FakeCluster, RUNNING},
    label, open, press, wait_for_label, with_window,
};

fn start() -> FakeCluster {
    let server = FakeCluster::start();
    let name = [("Name", "string")];
    server.add_kind("apps/v1", "deployments", "Deployment", true, &name);
    server.put("deployments", "shop", "web", r#""web""#);
    server.put_pod("shop", "web-1", RUNNING);
    server.put_pod("blog", "web-1", RUNNING);
    server
}

async fn open_cluster(cx: &mut TestAppContext, server: &FakeCluster) -> AnyWindowHandle {
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "count", "2");
    window
}

/// Opens the palette and types something. Returns what it offers.
fn look_for(cx: &mut TestAppContext, window: AnyWindowHandle, query: &str) -> Vec<String> {
    press(cx, window, &["secondary-p"]);
    with_window(cx, window, |window, cx| window.input(query, cx));
    cx.run_until_parked();
    offered(cx, window)
}

fn offered(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    with_window(cx, window, |window, _| {
        let options = window
            .within("palette")
            .find_all_by_role(Role::ListBoxOption);
        let labels = options.iter().filter_map(|option| option.label());
        labels.map(str::to_owned).collect()
    })
}

fn is_open(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    cx.run_until_parked();
    with_window(cx, window, |window, _| window.try_find("command").is_some())
}

#[gpui_kit::test]
async fn a_resource_can_be_found(cx: &mut TestAppContext) {
    let server = start();
    let window = open_cluster(cx, &server).await;
    let offered = look_for(cx, window, "web");
    assert_eq!(
        offered,
        [
            "web-1, Pod in namespace blog",
            "web-1, Pod in namespace shop"
        ]
    );
    press(cx, window, &["escape", "escape"]);
    assert!(!is_open(cx, window));

    // Its page was never opened, so nobody knows about the Deployment yet.
    click_label(cx, window, "Deployments");
    wait_for_label(cx, window, "count", "1");
    let offered = look_for(cx, window, "shop web");
    assert_eq!(
        offered,
        [
            "web, Deployment in namespace shop",
            "web-1, Pod in namespace shop"
        ]
    );
    press(cx, window, &["down", "enter"]);
    assert!(!is_open(cx, window));
    wait_for_label(cx, window, "details-of", "web-1");
    wait_for_label(cx, window, "details-status", "Running");
    // The arrow keys go on from there, so the list has the focus.
    press(cx, window, &["up"]);
    assert_eq!(label(cx, window, "details-of"), "web-1");
    wait_for_label(cx, window, "count", "2");
}

#[gpui_kit::test]
async fn pages_tabs_and_namespaces_can_be_found(cx: &mut TestAppContext) {
    let server = start();
    let window = open_cluster(cx, &server).await;
    // The answer about the kinds may take a moment.
    click_label(cx, window, "Deployments");
    wait_for_label(cx, window, "count", "1");
    click(cx, window, ("row", 1_usize));
    click(cx, window, "open-in-tab");
    wait_for_label(cx, window, "tab-web", "web, Deployment");

    assert_eq!(look_for(cx, window, "pods"), ["Pods"]);
    press(cx, window, &["enter"]);
    wait_for_label(cx, window, "tab-list", "Pods");
    wait_for_label(cx, window, "count", "2");

    assert_eq!(look_for(cx, window, "blog"), ["blog"]);
    press(cx, window, &["enter"]);
    wait_for_label(cx, window, "namespace", "Namespace: blog");
    wait_for_label(cx, window, "count", "1");

    let offered = look_for(cx, window, "web");
    assert_eq!(offered[0], "web, Deployment in namespace shop", "the tab");
    press(cx, window, &["enter"]);
    assert_eq!(label(cx, window, "details-of"), "web");
    assert_eq!(label(cx, window, "count"), "", "the list is behind the tab");
}

#[gpui_kit::test]
async fn the_shortcut_opens_and_closes_it(cx: &mut TestAppContext) {
    let server = start();
    let window = open_cluster(cx, &server).await;
    // A text field uses the same keys on some systems.
    press(cx, window, &["secondary-f", "secondary-p"]);
    assert!(is_open(cx, window));
    let all = offered(cx, window);
    assert!(all.contains(&"Pods".to_owned()), "{all:?}");
    assert!(all.contains(&"All namespaces".to_owned()), "{all:?}");
    press(cx, window, &["secondary-p"]);
    assert!(!is_open(cx, window));

    // Another workspace.
    press(cx, window, &["secondary-t"]);
    click(cx, window, "open-palette");
    assert_eq!(offered(cx, window), ["kind-dev"]);
    press(cx, window, &["enter"]);
    assert_eq!(label(cx, window, "count"), "2");
}
