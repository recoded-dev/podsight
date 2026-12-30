//! Shows more about a container, next to its pod and in a tab of its own.

mod support;

use gpui_kit::{
    AnyWindowHandle, Modifiers, Role, TestAppContext,
    test::{TestQueryExt, TestWindowExt},
};
use support::{
    click, contexts, fake_cluster::FakeCluster, label, open, press, wait_for_label, with_window,
};

const SPEC: &str = r#""containers":[
    {"name":"app","image":"shop/app:2","args":["serve"],
     "ports":[{"containerPort":8080}],
     "resources":{"requests":{"cpu":"100m"},"limits":{"cpu":"500m","memory":"256Mi"}},
     "readinessProbe":{"httpGet":{"path":"/ready","port":8080}},
     "env":[{"name":"MODE","value":"hunter2"},
            {"name":"PASSWORD","valueFrom":{"secretKeyRef":{"name":"login","key":"password"}}}],
     "volumeMounts":[{"name":"tmp","mountPath":"/tmp"}]},
    {"name":"proxy","image":"envoy:1"}],
    "volumes":[{"name":"tmp","emptyDir":{}}]"#;
const STATUS: &str = r#"{"phase":"Running","conditions":[{"type":"Ready","status":"True"}],"containerStatuses":[
    {"name":"app","image":"","imageID":"docker.io/shop/app@sha256:3f1c","ready":true,"restartCount":0,
     "state":{"running":{"startedAt":"2020-01-01T00:00:00Z"}}},
    {"name":"proxy","image":"","imageID":"","ready":false,"restartCount":0,
     "state":{"waiting":{"reason":"ImagePullBackOff","message":"not found"}}}]}"#;

async fn open_pod(cx: &mut TestAppContext) -> (FakeCluster, AnyWindowHandle) {
    let server = FakeCluster::start();
    server.put_pod_with_spec("shop", "web", SPEC, STATUS);
    server.set_usage("shop", "web", "250m", "64Mi");
    server.write_log("shop", "web", "from the app");
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "count", "1");
    click(cx, window, ("row", 1_usize));
    wait_for_label(
        cx,
        window,
        "container-app",
        "app, Running, Uses 0.25 of 0.5",
    );
    (server, window)
}

#[gpui_kit::test]
async fn a_container_can_show_more(cx: &mut TestAppContext) {
    let (_server, window) = open_pod(cx).await;
    assert_eq!(label(cx, window, "container-image-id"), "");
    click(cx, window, "more-app");
    assert_eq!(label(cx, window, "container-image-id"), "sha256:3f1c");
    let cpu = label(cx, window, "container-cpu-cores");
    assert_eq!(cpu, "0.25 in use, 0.1 reserved, at most 0.5");
    let memory = label(cx, window, "container-memory");
    assert_eq!(memory, "64 MiB in use, at most 256 MiB");
    assert!(label(cx, window, "container-started").ends_with("d ago"));
    assert_eq!(label(cx, window, "container-ports"), "8080/TCP");
    let check = label(cx, window, "container-ready-check");
    assert_eq!(check, "GET /ready on port 8080, every 10s");
    click(cx, window, "more-app");
    assert_eq!(label(cx, window, "container-image-id"), "");
}

#[gpui_kit::test]
async fn a_container_has_a_tab_of_its_own(cx: &mut TestAppContext) {
    let (server, window) = open_pod(cx).await;
    click(cx, window, "open-app");
    assert_eq!(label(cx, window, "tab-app"), "app, in web");
    wait_for_label(cx, window, "details-status", "Running");
    assert_eq!(label(cx, window, "details-of"), "app");
    // There is no explanation before the events are known.
    wait_for_label(cx, window, "events-note", "None.");
    assert_eq!(label(cx, window, "explanation"), "", "only proxy is broken");
    assert_eq!(
        label(cx, window, ("variable", 0_usize)),
        "MODE: Its value is in the pod's YAML"
    );
    assert_eq!(
        label(cx, window, ("variable", 1_usize)),
        "PASSWORD: password from Secret login"
    );
    assert_eq!(
        label(cx, window, ("mount", 0_usize)),
        "/tmp: Starts empty, and goes away with the pod"
    );

    // Only its own logs, so there is nothing to choose.
    click(cx, window, "Logs");
    wait_for_label(cx, window, "log-status", "1 line");
    assert_eq!(label(cx, window, "YAML"), "", "a container has none");
    let can_choose = with_window(cx, window, |window, _| {
        window.try_find("log-container").is_some()
    });
    assert!(!can_choose);

    // It leads to its pod, and back.
    click(cx, window, "Overview");
    click(cx, window, "link-Pod-web");
    assert_eq!(label(cx, window, "details-of"), "web");
    assert_eq!(label(cx, window, "path"), "Container app → web");
    press(cx, window, &["secondary-["]);
    assert_eq!(label(cx, window, "details-of"), "app");

    server.delete_pod("shop", "web");
    wait_for_label(cx, window, "details-problem", "This pod was deleted.");
}

#[gpui_kit::test]
async fn a_broken_container_is_explained_in_its_tab(cx: &mut TestAppContext) {
    let (_server, window) = open_pod(cx).await;
    // As in a browser, the list stays in front.
    with_window(cx, window, |window, cx| {
        let modifiers = Modifiers::secondary_key(cx);
        window.click_with_modifiers("open-proxy", modifiers, cx);
    });
    wait_for_label(cx, window, "tab-proxy", "proxy, in web, needs attention");
    assert_eq!(label(cx, window, "details-of"), "web");

    click(cx, window, "tab-proxy");
    assert_eq!(label(cx, window, "details-of"), "proxy");
    wait_for_label(cx, window, "explanation", "The image cannot be downloaded.");
    let explanation = label(cx, window, "explanation");
    assert!(explanation.contains("envoy:1"), "{explanation}");
    assert_eq!(label(cx, window, "container-message"), "not found");

    // The same container again is the same tab.
    click(cx, window, "tab-list");
    click(cx, window, "open-proxy");
    assert_eq!(label(cx, window, "details-of"), "proxy");
    let tabs = with_window(cx, window, |window, _| {
        let tabs = window.find_all_by_role(Role::Tab);
        let names = tabs.iter().filter_map(|tab| tab.label());
        names.filter(|name| name.starts_with("proxy")).count()
    });
    assert_eq!(tabs, 1);
}
