//! Follows links from one resource to another, and back.

mod support;

use gpui_kit::{AnyWindowHandle, Modifiers, TestAppContext, test::TestWindowExt};
use support::{
    click, click_label, contexts,
    fake_cluster::{APP, CRASHING, FakeCluster, RUNNING},
    label, open, press, wait_for_label, with_window,
};

const POD: &str = "web-7d-1";

/// A Deployment with one pod, on a node, and a Secret that the pod needs.
fn start() -> FakeCluster {
    let server = FakeCluster::start();
    let name = [("Name", "string")];
    server.add_kind("v1", "nodes", "Node", false, &name);
    server.add_kind("v1", "secrets", "Secret", true, &name);
    server.add_kind("apps/v1", "deployments", "Deployment", true, &name);
    server.add_kind("batch/v1", "cronjobs", "CronJob", true, &name);
    server.add_kind("batch/v1", "jobs", "Job", true, &name);
    server.put("nodes", "", "worker", r#""worker""#);
    let data = r#""data":{"password":"aHVudGVyMg=="}"#;
    server.put_object("secrets", "shop", "login", r#""login""#, "", data);
    let spec = r#""spec":{"selector":{"matchLabels":{"app":"web"}}}"#;
    server.put_object("deployments", "shop", "web", r#""web""#, "", spec);
    let metadata = r#""labels":{"app":"web","pod-template-hash":"7d"},"ownerReferences":[{"apiVersion":"apps/v1","kind":"ReplicaSet","name":"web-7d","uid":"1","controller":true}],"#;
    let spec = format!(r#""volumes":[{{"name":"a","secret":{{"secretName":"login"}}}}],{APP}"#);
    server.put_pod_with_metadata("shop", POD, metadata, &spec, RUNNING);
    server
}

/// Opens the panel with the details of the pod.
async fn open_pod(cx: &mut TestAppContext, server: &FakeCluster) -> AnyWindowHandle {
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "count", "1");
    click(cx, window, ("row", 1_usize));
    wait_for_label(cx, window, "details-status", "Running");
    window
}

/// Waits until the link is there, and goes to what it is about.
fn follow(cx: &mut TestAppContext, window: AnyWindowHandle, link: &str, name: &str) {
    let id = gpui_kit::SharedString::from(link.to_owned());
    wait_for_label(cx, window, id.clone(), name);
    click(cx, window, id);
    cx.run_until_parked();
    assert_eq!(
        label(cx, window, "details-of"),
        name.rsplit(' ').next().unwrap_or_default()
    );
}

fn shown(cx: &mut TestAppContext, window: AnyWindowHandle) -> (String, String) {
    cx.run_until_parked();
    (label(cx, window, "details-of"), label(cx, window, "path"))
}

#[gpui_kit::test]
async fn links_can_be_followed_and_walked_back(cx: &mut TestAppContext) {
    let server = start();
    let window = open_pod(cx, &server).await;
    assert_eq!(
        label(cx, window, "path"),
        "",
        "there is nothing to go back to"
    );

    follow(cx, window, "link-Deployment-web", "Deployment web");
    let to_deployment = format!("{POD} → Deployment web");
    assert_eq!(label(cx, window, "path"), to_deployment);
    follow(cx, window, &format!("link-Pod-{POD}"), POD);
    follow(cx, window, "link-Node-worker", "worker");
    let all = format!("{to_deployment} → {POD} → Node worker");
    assert_eq!(label(cx, window, "path"), all);

    press(cx, window, &["secondary-[", "secondary-["]);
    assert_eq!(shown(cx, window), ("web".into(), to_deployment.clone()));
    press(cx, window, &["secondary-]"]);
    click(cx, window, "go-forward");
    assert_eq!(shown(cx, window), ("worker".into(), all));
    for _ in 0..3 {
        click(cx, window, "go-back");
    }
    assert_eq!(shown(cx, window), (POD.into(), String::new()));
    // Nothing happens at the end.
    press(cx, window, &["secondary-["]);
    assert_eq!(shown(cx, window), (POD.into(), String::new()));

    // Another link makes another way.
    follow(cx, window, "link-Secret-login", "Secret login");
    assert_eq!(label(cx, window, "path"), format!("{POD} → Secret login"));
    press(cx, window, &["secondary-]"]);
    assert_eq!(shown(cx, window).0, "login");
}

#[gpui_kit::test]
async fn pages_are_not_steps(cx: &mut TestAppContext) {
    let server = start();
    let window = open_pod(cx, &server).await;
    follow(cx, window, "link-Deployment-web", "Deployment web");
    click(cx, window, "YAML");
    wait_for_label(cx, window, "yaml-search", "Search in this YAML");
    click(cx, window, "yaml");
    // The text has the focus here, and uses the same keys to indent.
    press(cx, window, &["secondary-["]);
    assert_eq!(shown(cx, window).0, POD);
    press(cx, window, &["secondary-]"]);
    assert_eq!(shown(cx, window).0, "web");
    let search = label(cx, window, "yaml-search");
    assert_eq!(search, "Search in this YAML", "the page is still open");
}

#[gpui_kit::test]
async fn the_way_back_moves_along_to_a_tab(cx: &mut TestAppContext) {
    let server = start();
    let window = open_pod(cx, &server).await;
    follow(cx, window, "link-Deployment-web", "Deployment web");
    click(cx, window, "open-in-tab");
    wait_for_label(cx, window, "tab-web", "web, Deployment");
    click(cx, window, "go-back");
    assert_eq!(shown(cx, window).0, POD);
    wait_for_label(
        cx,
        window,
        gpui_kit::SharedString::from(format!("tab-{POD}")),
        POD,
    );
}

#[gpui_kit::test]
async fn the_header_leads_to_the_pod_and_the_namespace(cx: &mut TestAppContext) {
    let server = start();
    server.add_kind(
        "v1",
        "namespaces",
        "Namespace",
        false,
        &[("Name", "string")],
    );
    server.put("namespaces", "", "shop", r#""shop""#);
    let window = open_pod(cx, &server).await;
    follow(cx, window, "in-namespace", "shop");
    assert_eq!(label(cx, window, "path"), format!("{POD} → Namespace shop"));
    assert_eq!(label(cx, window, "what-and-where"), "Namespace");
    click(cx, window, "go-back");

    // The same for a container, which opens in a tab.
    click(cx, window, "open-app");
    assert_eq!(
        label(cx, window, "what-and-where"),
        format!("Container in pod {POD} in namespace shop")
    );
    with_window(cx, window, |window, cx| {
        let modifiers = Modifiers::secondary_key(cx);
        window.click_with_modifiers("in-namespace", modifiers, cx);
    });
    wait_for_label(cx, window, "tab-shop", "shop, Namespace");
    assert_eq!(label(cx, window, "details-of"), "app");
    follow(cx, window, "in-pod", POD);
}

#[gpui_kit::test]
async fn a_namespace_that_leads_nowhere_is_only_text(cx: &mut TestAppContext) {
    let server = start();
    let window = open_pod(cx, &server).await;
    // By now, the cluster has said which kinds it has.
    wait_for_label(cx, window, "link-Node-worker", "worker");
    assert_eq!(label(cx, window, "what-and-where"), "Pod in namespace shop");
    assert_eq!(label(cx, window, "in-namespace"), "");
}

#[gpui_kit::test]
async fn a_link_can_open_in_the_background(cx: &mut TestAppContext) {
    let server = start();
    let window = open_pod(cx, &server).await;
    wait_for_label(cx, window, "link-Node-worker", "worker");
    with_window(cx, window, |window, cx| {
        let modifiers = Modifiers::secondary_key(cx);
        window.click_with_modifiers("link-Node-worker", modifiers, cx);
    });
    wait_for_label(cx, window, "tab-worker", "worker, Node");
    assert_eq!(shown(cx, window), (POD.into(), String::new()));
    assert!(
        !label(cx, window, "count").is_empty(),
        "the list is on screen"
    );
}

#[gpui_kit::test]
async fn a_long_way_back_still_works(cx: &mut TestAppContext) {
    let server = start();
    let window = open_pod(cx, &server).await;
    for _ in 0..5 {
        follow(cx, window, "link-Deployment-web", "Deployment web");
        follow(cx, window, &format!("link-Pod-{POD}"), POD);
    }
    for _ in 0..10 {
        press(cx, window, &["secondary-["]);
    }
    assert_eq!(shown(cx, window), (POD.into(), String::new()));
    wait_for_label(cx, window, "details-status", "Running");
}

#[gpui_kit::test]
async fn an_update_of_the_list_leaves_the_panel_alone(cx: &mut TestAppContext) {
    let server = start();
    let window = open_pod(cx, &server).await;
    follow(cx, window, "link-Node-worker", "worker");
    // This one comes first, so the row of the pod moves down.
    server.put_pod("blog", "another", CRASHING);
    wait_for_label(cx, window, "count", "2");
    assert_eq!(shown(cx, window).0, "worker");
}

#[gpui_kit::test]
async fn a_cron_job_lists_what_it_started(cx: &mut TestAppContext) {
    let server = start();
    server.put("cronjobs", "shop", "backup", r#""backup""#);
    let owner = |uid: &str| {
        format!(
            r#""ownerReferences":[{{"apiVersion":"batch/v1","kind":"CronJob","name":"backup","uid":"{uid}","controller":true}}]"#
        )
    };
    let put = |name: &str, metadata: &str| {
        let cells = format!(r#""{name}""#);
        let status = r#""status":{"conditions":[{"type":"Complete","status":"True"}]}"#;
        server.put_object("jobs", "shop", name, &cells, metadata, status);
    };
    put("backup-1", &owner("uid-of-backup"));
    put("other-1", &owner("uid-of-other"));
    let window = open_pod(cx, &server).await;
    click_label(cx, window, "CronJobs");
    wait_for_label(cx, window, "count", "1");
    click(cx, window, ("row", 1_usize));
    wait_for_label(cx, window, ("job", 0_usize), "backup-1, Finished");
    assert_eq!(label(cx, window, ("job", 1_usize)), "");
    follow(cx, window, "link-Job-backup-1", "backup-1");
    wait_for_label(cx, window, ("link", 0_usize), "CronJob backup");
}

#[gpui_kit::test]
async fn a_link_to_an_unknown_kind_is_only_text(cx: &mut TestAppContext) {
    let server = start();
    let window = open_pod(cx, &server).await;
    wait_for_label(cx, window, "link-Deployment-web", "Deployment web");
    let is_there = |cx: &mut TestAppContext, id: &'static str| {
        with_window(cx, window, |window, _| window.try_find(id).is_some())
    };
    // The cluster has none of these.
    assert!(!is_there(cx, "link-ReplicaSet-web-7d"));
}
