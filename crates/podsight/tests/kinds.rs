//! Browses kinds of resources, also ones that PodSight has no code for.

mod support;

use std::time::{Duration, Instant};

use gpui_kit::{AnyWindowHandle, ElementId, TestAppContext, px, size, test::TestWindowExt};
use support::{
    click, click_label, contexts,
    fake_cluster::{CRASHING, FakeCluster, RUNNING},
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

#[gpui_kit::test]
async fn a_service_is_explained_by_its_pods(cx: &mut TestAppContext) {
    let server = start();
    server.add_kind("v1", "services", "Service", true, &[("Name", "string")]);
    let spec = r#""spec":{"selector":{"app":"api"},"ports":[{"port":80,"targetPort":8080,"protocol":"TCP"}]}"#;
    server.put_object("services", "shop", "api", r#""api""#, "", spec);
    let window = open_cluster(cx, &server).await;
    server.put_pod_with_labels("blog", "elsewhere", r#""app":"api""#, RUNNING);
    click_label(cx, window, "Services");
    wait_for_label(cx, window, "count", "1");
    click(cx, window, ("row", 0_usize));
    wait_for_label(
        cx,
        window,
        "explanation",
        "No pods belong to this Service. ",
    );
    assert_eq!(label(cx, window, "pods-note"), "None.");
    assert_eq!(
        label(cx, window, ("port", 0_usize)),
        "80 → port 8080 of its pods, TCP"
    );

    server.put_pod_with_labels("shop", "api-1", r#""app":"api""#, CRASHING);
    wait_for_label(cx, window, ("pod", 0_usize), "api-1, CrashLoopBackOff");
    assert!(label(cx, window, "explanation").starts_with("None of its pods is ready. "));
    server.put_pod_with_labels("shop", "api-0", r#""app":"api""#, RUNNING);
    wait_for_label(cx, window, ("pod", 1_usize), "api-0, Running");
    assert_eq!(label(cx, window, "explanation"), "");
}

#[gpui_kit::test]
async fn an_ingress_shows_which_service_is_missing(cx: &mut TestAppContext) {
    let server = start();
    server.add_kind("v1", "services", "Service", true, &[("Name", "string")]);
    let (group, name) = ("networking.k8s.io/v1", [("Name", "string")]);
    server.add_kind(group, "ingresses", "Ingress", true, &name);
    let rules = r#""spec":{"rules":[{"host":"example.com","http":{"paths":[{"path":"/","backend":{"service":{"name":"web","port":{"number":80}}}}]}}]}"#;
    server.put_object("ingresses", "shop", "door", r#""door""#, "", rules);
    let window = open_cluster(cx, &server).await;
    click_label(cx, window, "Ingresses");
    wait_for_label(cx, window, "count", "1");
    click(cx, window, ("row", 0_usize));
    let title = "The Service “web” does not exist. ";
    wait_for_label(cx, window, "explanation", title);
    let route = "http://example.com/ → web, port 80";
    assert_eq!(
        label(cx, window, ("route", 0_usize)),
        format!("{route} (does not exist)")
    );
    server.put("services", "shop", "web", r#""web""#);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !label(cx, window, "explanation").is_empty() {
        assert!(Instant::now() < deadline, "it still says that");
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
    assert_eq!(label(cx, window, ("route", 0_usize)), route);
}

#[gpui_kit::test]
async fn secrets_are_revealed_one_value_at_a_time(cx: &mut TestAppContext) {
    let server = start();
    server.add_kind("v1", "secrets", "Secret", true, &[("Name", "string")]);
    // `hunter2` and `me`, in base64.
    let data = r#""data":{"password":"aHVudGVyMg==","user":"bWU="}"#;
    server.put_object("secrets", "shop", "login", r#""login""#, "", data);
    let window = open_cluster(cx, &server).await;
    click_label(cx, window, "Secrets");
    wait_for_label(cx, window, "count", "1");
    click(cx, window, ("row", 0_usize));
    wait_for_label(cx, window, "entry-password", "password: hidden");

    click(cx, window, "show-user");
    wait_for_label(cx, window, "entry-user", "user: me");
    assert_eq!(label(cx, window, "entry-password"), "password: hidden");
    click(cx, window, "show-user");
    wait_for_label(cx, window, "entry-user", "user: hidden");
    click(cx, window, "copy-password");
    let copied = cx.read_from_clipboard().and_then(|copied| copied.text());
    assert_eq!(copied.as_deref(), Some("hunter2"));
    assert_eq!(label(cx, window, "entry-password"), "password: hidden");
}

#[gpui_kit::test]
async fn namespaces_show_what_is_in_them(cx: &mut TestAppContext) {
    let server = start();
    let columns = [("Name", "string"), ("Status", "string"), ("Age", "string")];
    server.add_kind("v1", "namespaces", "Namespace", false, &columns);
    for name in ["blog", "empty", "shop"] {
        server.put(
            "namespaces",
            "",
            name,
            &format!(r#""{name}","Active","5h""#),
        );
    }
    server.set_usage("shop", "web", "250m", "64Mi");
    let window = open_cluster(cx, &server).await;
    click_label(cx, window, "Namespaces");
    let shop = "shop, 0, 1, 0.250, 64 MiB, Active";
    wait_for_label(cx, window, ("row", 3_usize), shop);
    assert_eq!(row(cx, window, 0), "Healthy, 3");
    assert!(row(cx, window, 2).starts_with("empty, 0, 0, –, –, Active"));

    server.put_pod("shop", "api", CRASHING);
    wait_for_label(cx, window, ("row", 0_usize), "Needs attention, 1");
    assert!(row(cx, window, 1).starts_with("shop, 1, 2, 0.250"));

    server.put_pod("blog", "web", RUNNING);
    click(cx, window, ("row", 1_usize));
    wait_for_label(cx, window, "namespace", "Namespace: shop");
    wait_for_label(cx, window, "count", "2");
    assert!(row(cx, window, 1).starts_with("api, shop, CrashLoopBackOff"));
}

#[gpui_kit::test]
async fn namespaces_are_listed_when_their_pods_are_not_known(cx: &mut TestAppContext) {
    let server = start();
    server.add_kind(
        "v1",
        "namespaces",
        "Namespace",
        false,
        &[("Name", "string")],
    );
    server.put("namespaces", "", "shop", r#""shop""#);
    let window = open_cluster(cx, &server).await;
    server.forbid("/api/v1/pods");
    click_label(cx, window, "Namespaces");
    wait_for_label(cx, window, ("row", 0_usize), "shop, –, –, –, –");
}

#[gpui_kit::test]
async fn a_long_title_leaves_space_for_the_filter(cx: &mut TestAppContext) {
    let server = start();
    let name = [("Name", "string")];
    let kind = "HorizontalPodAutoscaler";
    let plural = "horizontalpodautoscalers";
    server.add_kind("autoscaling/v2", plural, kind, true, &name);
    let window = open_cluster(cx, &server).await;
    click_label(cx, window, "HorizontalPodAutoscalers");
    wait_for_label(cx, window, "count", "0");
    // The smallest one that is allowed.
    cx.simulate_window_resize(window, size(px(880.), px(480.)));
    cx.run_until_parked();
    let filter = with_window(cx, window, |window, _| window.find("filter").bounds());
    assert!(filter.right() <= px(880.), "it ends at {}", filter.right());
    assert!(filter.size.width >= px(120.), "{}", filter.size.width);
}
