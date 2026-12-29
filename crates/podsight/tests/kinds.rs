//! Browses kinds of resources, also ones that PodSight has no code for.

mod support;

use gpui_kit::{AnyWindowHandle, ElementId, TestAppContext, test::TestWindowExt};
use support::{
    click, contexts,
    fake_cluster::{FakeCluster, RUNNING},
    label, open, press, wait_for_label, with_window,
};

fn start() -> FakeCluster {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    server.add_kind(
        "v1",
        "nodes",
        "Node",
        false,
        &[("Name", "string"), ("Version", "string"), ("Age", "string")],
    );
    let ready = r#""status":{"conditions":[{"type":"Ready","status":"True"}]}"#;
    server.put_object(
        "nodes",
        "",
        "worker",
        r#""worker","v1.37.0","5h""#,
        "",
        ready,
    );
    let columns = [
        ("Name", "string"),
        ("Ready", "string"),
        ("Up-to-date", "integer"),
    ];
    server.add_kind("apps/v1", "deployments", "Deployment", true, &columns);
    server.add_kind(
        "example.com/v1",
        "widgets",
        "Widget",
        true,
        &[
            ("Name", "string"),
            ("Size", "integer"),
            ("+Colour", "string"),
            ("Age", "string"),
        ],
    );
    server.put("widgets", "shop", "gear", r#""gear",9,"red","5h""#);
    server.put("widgets", "blog", "bolt", r#""bolt",12,"red","5h""#);
    server
}

/// The sidebar has no ids of its own, so this goes by what it says.
fn click_label(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        let is_done = with_window(cx, window, |window, cx| {
            let mut sidebar = window.within("sidebar");
            let found = sidebar
                .elements()
                .into_iter()
                .find(|it| it.label() == Some(text));
            if let Some(found) = &found {
                let id = found.path().last().expect("an id").clone();
                let parent = found.path()[found.path().len() - 2].clone();
                sidebar.within(parent).click(id, cx);
            }
            found.is_some()
        });
        if is_done {
            cx.run_until_parked();
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no {text:?} in the sidebar"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn copy_yaml(cx: &mut TestAppContext, window: AnyWindowHandle) -> String {
    click(cx, window, "yaml");
    press(cx, window, &["secondary-a", "secondary-c"]);
    let copied = cx.read_from_clipboard().and_then(|copied| copied.text());
    copied.unwrap_or_default()
}

fn row(cx: &mut TestAppContext, window: AnyWindowHandle, row: usize) -> String {
    label(cx, window, ElementId::from(("row", row)))
}

async fn open_cluster(cx: &mut TestAppContext, server: &FakeCluster) -> AnyWindowHandle {
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "count", "1");
    window
}

#[gpui_kit::test]
async fn every_kind_of_the_cluster_has_a_page(cx: &mut TestAppContext) {
    let server = start();
    let window = open_cluster(cx, &server).await;

    click_label(cx, window, "Nodes");
    wait_for_label(cx, window, "status", "Live");
    assert!(row(cx, window, 1).starts_with("worker, Ready, v1.37.0, "));
    assert_eq!(label(cx, window, "namespace"), "", "a node is not in one");
    assert_eq!(label(cx, window, "group-by"), "Group by: Health");

    // Kinds that someone added are sorted by who made them.
    click_label(cx, window, "example.com");
    click_label(cx, window, "Widgets");
    wait_for_label(cx, window, "count", "2");
    assert!(row(cx, window, 0).starts_with("bolt, blog, 12, "));
    assert_eq!(label(cx, window, "namespace"), "Namespace: All namespaces");
    server.put("widgets", "blog", "bolt", r#""bolt",13,"red","5h""#);
    wait_for_label(cx, window, ("row", 0_usize), "bolt, blog, 13, ");

    // The highest number comes first, which is not the first text.
    click(cx, window, ("icon-sort", 2_usize));
    assert!(row(cx, window, 0).starts_with("bolt, "));
    click(cx, window, ("icon-sort", 2_usize));
    assert!(row(cx, window, 0).starts_with("gear, "));
}

#[gpui_kit::test]
async fn only_the_list_on_screen_is_followed(cx: &mut TestAppContext) {
    let server = start();
    let window = open_cluster(cx, &server).await;
    click_label(cx, window, "example.com");
    click_label(cx, window, "Widgets");
    wait_for_label(cx, window, "count", "2");

    // The page remembers what it showed, and then catches up.
    click_label(cx, window, "Pods");
    assert_eq!(label(cx, window, "count"), "1");
    server.delete("widgets", "blog", "bolt");
    server.put_pod("shop", "api", RUNNING);
    wait_for_label(cx, window, "count", "2");
    server.stop();
    click_label(cx, window, "Widgets");
    let problem = "These Widgets may be out of date";
    wait_for_label(cx, window, "problem", problem);
    assert_eq!(label(cx, window, "count"), "2");
    server.start_again();
    wait_for_label(cx, window, "count", "1");
}

#[gpui_kit::test]
async fn all_pages_share_the_chosen_namespaces(cx: &mut TestAppContext) {
    let server = start();
    let window = open_cluster(cx, &server).await;
    click_label(cx, window, "example.com");
    click_label(cx, window, "Widgets");
    wait_for_label(cx, window, "count", "2");
    click_label(cx, window, "Pods");
    click(cx, window, "namespace");
    cx.run_until_parked();
    with_window(cx, window, |window, cx| window.input("shop", cx));
    press(cx, window, &["enter"]);
    wait_for_label(cx, window, "namespace", "Namespace: shop");

    click_label(cx, window, "Widgets");
    wait_for_label(cx, window, "count", "1");
    assert!(row(cx, window, 0).starts_with("gear, shop, "));
}

#[gpui_kit::test]
async fn other_kinds_can_be_looked_up_again(cx: &mut TestAppContext) {
    let server = start();
    server.forbid("/api");
    server.forbid("/apis");
    let window = open_cluster(cx, &server).await;
    wait_for_label(cx, window, "kinds-problem", "Kubernetes request failed");

    server.allow_all();
    click(cx, window, "find-kinds");
    click_label(cx, window, "Nodes");
    wait_for_label(cx, window, "count", "1");
    assert_eq!(label(cx, window, "kinds-problem"), "");
}

#[gpui_kit::test]
async fn reconnecting_goes_back_to_the_same_page(cx: &mut TestAppContext) {
    let server = start();
    let window = open_cluster(cx, &server).await;
    server.forbid("/api/v1/nodes");
    click_label(cx, window, "Nodes");
    wait_for_label(
        cx,
        window,
        "problem",
        "The nodes could not be loaded. Reason: you are not allowed to list nodes",
    );
    server.allow_all();
    click(cx, window, "reconnect");
    wait_for_label(cx, window, "count", "1");
    assert!(row(cx, window, 1).starts_with("worker, "));
}

#[gpui_kit::test]
async fn a_custom_resource_can_be_inspected(cx: &mut TestAppContext) {
    let server = start();
    let put = |size: u8, ready: &str| {
        let status = format!(
            r#""status":{{"conditions":[{{"type":"Ready","status":"{ready}","message":"Oil it"}}]}}"#
        );
        let cells = format!(r#""gear",{size},"red","5h""#);
        server.put_object("widgets", "shop", "gear", &cells, "", &status);
    };
    put(9, "False");
    server.add_event("shop", "gear", "Turned", "It turned", 1);
    let window = open_cluster(cx, &server).await;
    click_label(cx, window, "example.com");
    click_label(cx, window, "Widgets");
    wait_for_label(cx, window, "count", "2");

    click(cx, window, ("row", 1_usize));
    wait_for_label(cx, window, ("fact", 0_usize), "Size: 9");
    assert_eq!(label(cx, window, "details-of"), "gear");
    // The list leaves this one out.
    assert_eq!(label(cx, window, ("fact", 1_usize)), "Colour: red");
    assert_eq!(label(cx, window, "condition-Ready"), "Ready: no");
    wait_for_label(cx, window, ("event", 0_usize), "Turned, ");
    assert_eq!(label(cx, window, "Logs"), "", "only pods have logs");
    assert_eq!(row(cx, window, 1), "gear", "the list makes room");

    put(10, "True");
    wait_for_label(cx, window, ("fact", 0_usize), "Size: 10");
    assert_eq!(label(cx, window, "condition-Ready"), "Ready: yes");

    click(cx, window, "YAML");
    wait_for_label(cx, window, "yaml-search", "Search in this YAML");
    assert_eq!(label(cx, window, "yaml-values"), "", "nothing is hidden");
    click(cx, window, "open-in-tab");
    wait_for_label(cx, window, "tab-gear", "gear, Widget");

    server.delete("widgets", "shop", "gear");
    let problem = "This Widget was deleted.";
    wait_for_label(cx, window, "details-problem", problem);
}

#[gpui_kit::test]
async fn values_of_secrets_are_hidden(cx: &mut TestAppContext) {
    let server = start();
    server.add_kind(
        "v1",
        "secrets",
        "Secret",
        true,
        &[("Name", "string"), ("Type", "string"), ("Data", "integer")],
    );
    let data = r#""type":"Opaque","data":{"password":"aHVudGVyMg=="}"#;
    server.put_object(
        "secrets",
        "shop",
        "login",
        r#""login","Opaque",1"#,
        "",
        data,
    );
    let window = open_cluster(cx, &server).await;
    click_label(cx, window, "Secrets");
    wait_for_label(cx, window, "count", "1");
    click(cx, window, ("row", 0_usize));
    wait_for_label(cx, window, ("fact", 1_usize), "Data: 1");

    click(cx, window, "YAML");
    wait_for_label(cx, window, "yaml-values", "Show values");
    let yaml = copy_yaml(cx, window);
    assert!(yaml.contains("password"), "{yaml}");
    assert!(!yaml.contains("aHVudGVyMg"), "{yaml}");
    click(cx, window, "yaml-values");
    wait_for_label(cx, window, "yaml-values", "Hide values");
    assert!(copy_yaml(cx, window).contains("aHVudGVyMg"));
}

#[gpui_kit::test]
async fn deployments_that_need_attention_come_first(cx: &mut TestAppContext) {
    let server = start();
    let put = |name: &str, ready: u8, progressing: &str| {
        let cells = format!(r#""{name}","{ready}/3",3"#);
        let rest = format!(
            r#""spec":{{"replicas":3}},"status":{{"replicas":3,"updatedReplicas":3,"readyReplicas":{ready},"conditions":[{{"type":"Progressing","status":"{progressing}"}}]}}"#
        );
        server.put_object("deployments", "shop", name, &cells, "", &rest);
    };
    put("api", 3, "True");
    put("web", 2, "False");
    let window = open_cluster(cx, &server).await;
    click_label(cx, window, "Deployments");
    wait_for_label(cx, window, "count", "2");
    assert_eq!(row(cx, window, 0), "Needs attention, 1");
    assert!(row(cx, window, 1).starts_with("web, shop, Partly ready, 2/3"));
    assert_eq!(row(cx, window, 2), "Healthy, 1");

    click(cx, window, ("row", 1_usize));
    wait_for_label(cx, window, "details-status", "Partly ready");
    assert!(label(cx, window, "explanation").starts_with("1 of 3 pods is not ready. "));
    assert_eq!(row(cx, window, 1), "web, Partly ready");
    put("web", 3, "True");
    wait_for_label(cx, window, "details-status", "Ready");
    assert_eq!(label(cx, window, "explanation"), "");
}
