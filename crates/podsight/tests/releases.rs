//! Shows what Helm installed.

mod support;

use gpui_kit::{AnyWindowHandle, TestAppContext};
use support::{
    click, click_label, contexts, fake_cluster::FakeCluster, label, open, press, wait_for_label,
};

const MORE: &str = r#""config":{"password":"hunter2"},"manifest":"{apiVersion: v1, kind: Service, metadata: {name: web}}""#;

async fn start(cx: &mut TestAppContext) -> (FakeCluster, AnyWindowHandle) {
    let server = FakeCluster::start();
    server.add_kind("v1", "secrets", "Secret", true, &[("Name", "string")]);
    server.add_kind("v1", "services", "Service", true, &[("Name", "string")]);
    let made_by = r#""annotations":{"meta.helm.sh/release-name":"web","meta.helm.sh/release-namespace":"shop"}"#;
    server.put_object(
        "services",
        "shop",
        "web",
        r#""web""#,
        made_by,
        r#""spec":{}"#,
    );
    server.put_release("shop", "web", 1, "deployed", MORE);
    server.put_release("shop", "web", 2, "failed", MORE);
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "status", "Live");
    click_label(cx, window, "Releases");
    wait_for_label(cx, window, "count", "1");
    // Row 0 is the group of those that need attention.
    click(cx, window, ("row", 1_usize));
    wait_for_label(cx, window, "details-status", "Failed");
    (server, window)
}

fn copy_all(cx: &mut TestAppContext, window: AnyWindowHandle) -> String {
    click(cx, window, "yaml");
    press(cx, window, &["secondary-a", "secondary-c"]);
    let copied = cx.read_from_clipboard().and_then(|copied| copied.text());
    copied.unwrap_or_default()
}

#[gpui_kit::test]
async fn a_release_says_what_went_wrong(cx: &mut TestAppContext) {
    let (_server, window) = start(cx).await;
    let explanation = label(cx, window, "explanation");
    assert!(
        explanation.contains("Helm could not finish an upgrade"),
        "{explanation}"
    );
    assert!(explanation.contains("helm rollback web 1 -n shop"));
    let newest = label(cx, window, ("revision", 2_usize));
    assert_eq!(newest, "2: Failed, web 1.2.0");
    let first = label(cx, window, ("revision", 1_usize));
    assert_eq!(first, "1: Deployed, web 1.1.0");
    // Kubernetes has none about a release.
    assert_eq!(label(cx, window, "events-note"), "");
}

#[gpui_kit::test]
async fn a_release_and_what_it_made_lead_to_each_other(cx: &mut TestAppContext) {
    let (_server, window) = start(cx).await;
    assert_eq!(label(cx, window, ("resource", 0_usize)), "Service web");
    click(cx, window, "link-Service-web");
    wait_for_label(cx, window, ("link", 0_usize), "web");
    click(cx, window, "link-Release-web");
    wait_for_label(cx, window, "details-status", "Failed");
}

#[gpui_kit::test]
async fn a_badge_marks_what_helm_made(cx: &mut TestAppContext) {
    let (server, window) = start(cx).await;
    server.put("services", "shop", "by-hand", r#""by-hand""#);
    click_label(cx, window, "Services");
    wait_for_label(cx, window, "count", "2");
    let by_hand = label(cx, window, ("row", 0_usize));
    assert!(by_hand.starts_with("by-hand, shop"), "{by_hand}");
    let web = label(cx, window, ("row", 1_usize));
    let badge = "Part of the Helm release web";
    assert!(web.starts_with(&format!("web, {badge}, shop")), "{web}");

    click(cx, window, ("row", 0_usize));
    wait_for_label(cx, window, ("fact", 0_usize), "Created");
    assert_eq!(label(cx, window, "helm"), "");
    click(cx, window, ("row", 1_usize));
    wait_for_label(cx, window, "helm", badge);
    // It is there on every page of the details, and leads to the release.
    click(cx, window, "YAML");
    wait_for_label(cx, window, "helm", badge);
    click(cx, window, "helm");
    wait_for_label(cx, window, "details-status", "Failed");
    // A tab has the same header.
    press(cx, window, &["secondary-["]);
    wait_for_label(cx, window, "helm", badge);
    click(cx, window, "open-in-tab");
    wait_for_label(cx, window, "details-of", "web");
    wait_for_label(cx, window, "helm", badge);
}

#[gpui_kit::test]
async fn values_stay_hidden_until_the_user_asks(cx: &mut TestAppContext) {
    let (_server, window) = start(cx).await;
    click(cx, window, "Values");
    wait_for_label(cx, window, "yaml-values", "Show values");
    assert_eq!(copy_all(cx, window), "password: ••••••••\n");
    click(cx, window, "yaml-values");
    wait_for_label(cx, window, "yaml-values", "Hide values");
    assert_eq!(copy_all(cx, window), "password: hunter2\n");
    // Helm has to do that, so there is nothing to change here.
    assert_eq!(label(cx, window, "yaml-edit"), "");
}
