//! Reads a pod as YAML, in the panel next to the list.

mod support;

use gpui_kit::{AnyWindowHandle, TestAppContext};
use support::{
    click, contexts,
    fake_cluster::{FakeCluster, PENDING, RUNNING},
    label, open, press, wait_for_label,
};

const SPEC: &str = r#""containers":[{"name":"app","image":"example.com/web:1","env":[{"name":"PASSWORD","value":"hunter2"}]}]"#;

fn copy_all(cx: &mut TestAppContext, window: AnyWindowHandle) -> String {
    click(cx, window, "yaml");
    press(cx, window, &["secondary-a"]);
    copy(cx, window)
}

fn copy(cx: &mut TestAppContext, window: AnyWindowHandle) -> String {
    press(cx, window, &["secondary-c"]);
    let copied = cx.read_from_clipboard().and_then(|copied| copied.text());
    copied.unwrap_or_default()
}

#[gpui_kit::test]
async fn yaml_hides_values_and_stays_current(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod_with_spec("shop", "web", SPEC, PENDING);
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "pod-count", "1");
    click(cx, window, ("row", 1_usize));
    wait_for_label(cx, window, "details-status", "");
    click(cx, window, "YAML");
    wait_for_label(cx, window, "yaml-values", "Show values");

    let yaml = copy_all(cx, window);
    assert!(yaml.starts_with("apiVersion: v1\nkind: Pod\n"), "{yaml}");
    assert!(yaml.contains("name: PASSWORD"), "{yaml}");
    assert!(!yaml.contains("hunter2"), "{yaml}");

    // Everything is selected, so a new version has to wait.
    server.put_pod_with_spec("shop", "web", SPEC, RUNNING);
    wait_for_label(cx, window, "yaml-newest", "Show the newest version");
    assert!(copy(cx, window).contains("phase: Pending"));
    click(cx, window, "yaml-newest");
    cx.run_until_parked();
    assert_eq!(label(cx, window, "yaml-newest"), "");
    assert!(copy_all(cx, window).contains("phase: Running"));

    click(cx, window, "yaml-values");
    wait_for_label(cx, window, "yaml-values", "Hide values");
    assert!(copy_all(cx, window).contains("value: hunter2"));

    click(cx, window, "go-back");
    click(cx, window, "go-forward");
    wait_for_label(cx, window, "yaml-values", "Hide values");
    click(cx, window, "yaml-values");
    wait_for_label(cx, window, "yaml-values", "Show values");
    assert!(!copy_all(cx, window).contains("hunter2"));
}
