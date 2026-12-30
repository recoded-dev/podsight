//! Changes things in a cluster through the real window.

mod support;

use std::time::{Duration, Instant};

use gpui_kit::{AnyWindowHandle, ClipboardItem, TestAppContext, test::TestWindowExt};
use support::{
    click, click_label,
    fake_cluster::{APP, FakeCluster, RUNNING},
    label, named_contexts, open, press, wait_for_label, with_window,
};

/// Opens a cluster whose context has this name.
async fn open_cluster(
    cx: &mut TestAppContext,
    server: &FakeCluster,
    context: &str,
) -> AnyWindowHandle {
    let other = ("kind-other", &*server.url);
    let window = open(cx, named_contexts(&[(context, &server.url), other])).await;
    click(
        cx,
        window,
        gpui_kit::SharedString::from(format!("context-{context}")),
    );
    wait_for_label(cx, window, "status", "Live");
    window
}

/// Clicks a button that closes the dialog, and waits until it is gone. Only
/// then does the window have the focus again.
fn close_with(cx: &mut TestAppContext, window: AnyWindowHandle, button: &'static str) {
    click(cx, window, button);
    cx.executor().advance_clock(Duration::from_secs(1));
    assert!(!has_dialog(cx, window));
}

/// A cluster with the Deployment `web` in the namespace `shop`.
fn start() -> FakeCluster {
    let server = FakeCluster::start();
    let columns = [("Name", "string")];
    server.add_kind("apps/v1", "deployments", "Deployment", true, &columns);
    let spec = r#""spec":{"replicas":3}"#;
    server.put_object("deployments", "shop", "web", r#""web""#, "", spec);
    let owner = r#""ownerReferences":[{"apiVersion":"apps/v1","kind":"ReplicaSet","name":"web-7d","uid":"1","controller":true}],"#;
    server.put_pod_with_metadata("shop", "web-1", owner, APP, RUNNING);
    server.add_kind(
        "autoscaling/v1",
        "horizontalpodautoscalers",
        "HorizontalPodAutoscaler",
        true,
        &columns,
    );
    server.add_kind("v1", "namespaces", "Namespace", false, &columns);
    server.put("namespaces", "", "shop", r#""shop""#);
    server
}

/// Goes to the Deployments and opens the menu of `web`.
async fn open_row_menu(
    cx: &mut TestAppContext,
    server: &FakeCluster,
    context: &str,
) -> AnyWindowHandle {
    let window = open_cluster(cx, server, context).await;
    click_label(cx, window, "Deployments");
    wait_for_label(cx, window, "count", "1");
    with_window(cx, window, |window, cx| {
        window.right_click(("row", 1_usize), cx);
    });
    cx.run_until_parked();
    window
}

fn click_item(cx: &mut TestAppContext, window: AnyWindowHandle, item: &str) {
    with_window(cx, window, |window, cx| {
        let mut menu = window.within("popup-menu");
        let found = menu.find_by_label(item);
        let id = found.path().last().expect("an id").clone();
        menu.click(id, cx);
    });
    cx.run_until_parked();
}

/// Chooses something in a menu, and waits until the cluster has said what there
/// is now.
fn choose(cx: &mut TestAppContext, window: AnyWindowHandle, item: &str) {
    click_item(cx, window, item);
    wait_until_ready(cx, window);
}

/// Only what the cluster itself said has an age.
fn wait_until_ready(cx: &mut TestAppContext, window: AnyWindowHandle) {
    let start = Instant::now();
    while !label(cx, window, "change-resource").contains(", created ") {
        assert!(start.elapsed() < Duration::from_secs(20), "it isn't ready");
        std::thread::sleep(Duration::from_millis(5));
        cx.run_until_parked();
    }
}

/// After a yes, the dialog stays until the cluster answers.
fn wait_until_closed(cx: &mut TestAppContext, window: AnyWindowHandle) {
    let start = Instant::now();
    while has_dialog(cx, window) {
        assert!(start.elapsed() < Duration::from_secs(20), "it stays open");
        std::thread::sleep(Duration::from_millis(5));
        cx.executor().advance_clock(Duration::from_millis(100));
    }
}

fn has_dialog(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    cx.run_until_parked();
    with_window(cx, window, |window, _| window.try_find("ok").is_some())
}

#[gpui_kit::test]
async fn a_cluster_is_read_only_until_the_user_allows_changes(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    let window = open_cluster(cx, &server, "shop-production").await;
    assert_eq!(label(cx, window, "lock"), "Read-only");

    click(cx, window, "lock");
    assert!(has_dialog(cx, window));
    // Another cluster can't come to the front behind the question.
    press(cx, window, &["secondary-t"]);
    assert_eq!(label(cx, window, "cluster"), "shop-production");
    close_with(cx, window, "cancel");
    assert_eq!(label(cx, window, "lock"), "Read-only");

    click(cx, window, "lock");
    close_with(cx, window, "ok");
    assert_eq!(label(cx, window, "lock"), "Changes allowed");
    // Going back needs no question.
    click(cx, window, "lock");
    assert_eq!(label(cx, window, "lock"), "Read-only");
}

#[gpui_kit::test]
async fn allowing_changes_is_only_for_this_connection(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    let window = open_cluster(cx, &server, "shop-production").await;
    click(cx, window, "lock");
    close_with(cx, window, "ok");
    assert_eq!(label(cx, window, "lock"), "Changes allowed");

    // The same cluster in another workspace has a lock of its own.
    press(cx, window, &["secondary-t"]);
    click(cx, window, "context-shop-production");
    wait_for_label(cx, window, "status", "Live");
    assert_eq!(label(cx, window, "lock"), "Read-only");
    press(cx, window, &["secondary-1"]);
    assert_eq!(label(cx, window, "lock"), "Changes allowed");

    click(cx, window, "switch-cluster");
    click(cx, window, "context-shop-production");
    wait_for_label(cx, window, "status", "Live");
    assert_eq!(label(cx, window, "lock"), "Read-only");

    // Clusters that kind made are for trying things out.
    click(cx, window, "switch-cluster");
    click(cx, window, "context-kind-other");
    wait_for_label(cx, window, "status", "Live");
    assert_eq!(label(cx, window, "lock"), "Changes allowed");
}

#[gpui_kit::test]
async fn a_restart_is_only_sent_after_a_yes(cx: &mut TestAppContext) {
    let server = start();
    let window = open_row_menu(cx, &server, "kind-dev").await;
    choose(cx, window, "Restart…");
    let context = label(cx, window, "change-context");
    let namespace = label(cx, window, "change-namespace");
    assert_eq!((&*context, &*namespace), ("kind-dev", "shop"));

    // Neither the button, nor Escape, nor Enter, which presses Cancel.
    close_with(cx, window, "cancel");
    for key in ["escape", "enter"] {
        with_window(cx, window, |window, cx| {
            window.right_click(("row", 1_usize), cx);
        });
        choose(cx, window, "Restart…");
        press(cx, window, &[key]);
        cx.executor().advance_clock(Duration::from_secs(1));
        assert!(!has_dialog(cx, window), "{key}");
    }
    assert!(server.written().is_empty());

    // The arrow keys and the shortcuts work again.
    press(cx, window, &["down", "enter"]);
    assert_eq!(label(cx, window, "details-of"), "web");

    // The same from the details.
    click(cx, window, "actions");
    choose(cx, window, "Restart…");
    click(cx, window, "ok");
    wait_until_closed(cx, window);
    let written = server.written();
    assert_eq!(written.len(), 1, "{written:?}");
    let (method, path) = (&*written[0].method, &*written[0].path);
    assert_eq!(
        (method, path),
        ("PATCH", "/apis/apps/v1/namespaces/shop/deployments/web")
    );
    press(cx, window, &["secondary-t"]);
    assert_eq!(label(cx, window, "cluster"), "");
}

#[gpui_kit::test]
async fn a_failed_change_says_why_and_can_be_tried_again(cx: &mut TestAppContext) {
    let server = start();
    let window = open_row_menu(cx, &server, "kind-dev").await;
    choose(cx, window, "Restart…");
    server.refuse_next("403 Forbidden", "User \"me\" cannot patch deployments");
    click(cx, window, "ok");
    let problem = "You are not allowed to restart the deployments in namespace shop.";
    wait_for_label(cx, window, "change-problem", problem);
    assert_eq!(server.written().len(), 1);

    // The cluster hangs up, so nobody knows what happened. PodSight leaves
    // it at that.
    wait_until_ready(cx, window);
    server.hang_up_next();
    click(cx, window, "ok");
    wait_for_label(cx, window, "change-problem", "Kubernetes did not answer");
    assert_eq!(server.written().len(), 2);

    wait_until_ready(cx, window);
    click(cx, window, "ok");
    wait_until_closed(cx, window);
    assert_eq!(server.written().len(), 3);
}

#[gpui_kit::test]
async fn something_that_is_gone_can_not_be_changed(cx: &mut TestAppContext) {
    let server = start();
    let window = open_row_menu(cx, &server, "kind-dev").await;
    server.delete("deployments", "shop", "web");
    click_item(cx, window, "Restart…");
    wait_for_label(cx, window, "change-problem", "It does not exist anymore.");
    click(cx, window, "ok");
    assert!(has_dialog(cx, window));
    close_with(cx, window, "cancel");
    assert!(server.written().is_empty());
}

#[gpui_kit::test]
async fn a_read_only_cluster_shows_what_would_be_possible(cx: &mut TestAppContext) {
    let server = start();
    let window = open_row_menu(cx, &server, "shop-production").await;
    click_item(cx, window, "Restart…");
    assert!(!has_dialog(cx, window));
    // The way out is in the same menu.
    click_item(cx, window, "Allow changes…");
    assert!(has_dialog(cx, window));
    close_with(cx, window, "cancel");
    assert_eq!(label(cx, window, "lock"), "Read-only");

    with_window(cx, window, |window, cx| {
        window.right_click(("row", 1_usize), cx);
    });
    click_item(cx, window, "Allow changes…");
    close_with(cx, window, "ok");
    assert_eq!(label(cx, window, "lock"), "Changes allowed");
    with_window(cx, window, |window, cx| {
        window.right_click(("row", 1_usize), cx);
    });
    choose(cx, window, "Restart…");
    assert_eq!(label(cx, window, "change-context"), "shop-production");
}

#[gpui_kit::test]
async fn scaling_asks_for_another_number(cx: &mut TestAppContext) {
    let server = start();
    let window = open_row_menu(cx, &server, "kind-dev").await;
    choose(cx, window, "Scale…");
    let explanation = |cx: &mut TestAppContext| label(cx, window, "change-explanation");
    assert_eq!(explanation(cx), "It has 3 pods now. Choose another number.");
    // The same number, or none, is nothing to send.
    press(cx, window, &["enter", "backspace", "enter"]);
    assert_eq!(explanation(cx), "Choose how many there should be.");
    with_window(cx, window, |window, cx| window.input("-0x", cx));
    cx.run_until_parked();
    assert!(explanation(cx).starts_with("Kubernetes stops all 3 pods."));
    close_with(cx, window, "cancel");
    assert!(server.written().is_empty());

    with_window(cx, window, |window, cx| {
        window.right_click(("row", 1_usize), cx);
    });
    choose(cx, window, "Scale…");
    // Starts with everything selected.
    with_window(cx, window, |window, cx| window.input("5", cx));
    cx.run_until_parked();
    assert_eq!(explanation(cx), "Kubernetes starts 2 more.");
    server.refuse_next("409 Conflict", "too many pods");
    press(cx, window, &["enter"]);
    let problem = "Kubernetes refused it: too many pods.";
    wait_for_label(cx, window, "change-problem", problem);
    // It still says what the user chose.
    wait_until_ready(cx, window);
    assert_eq!(explanation(cx), "Kubernetes starts 2 more.");
    press(cx, window, &["enter"]);
    wait_until_closed(cx, window);

    let written = server.written();
    assert_eq!(written.len(), 2, "{written:?}");
    assert_eq!(
        written[1].path,
        "/apis/apps/v1/namespaces/shop/deployments/web/scale"
    );
    assert!(written[1].body.contains(r#""spec":{"replicas":5}"#));
}

#[gpui_kit::test]
async fn a_pod_is_only_deleted_after_a_yes(cx: &mut TestAppContext) {
    let server = start();
    let window = open_cluster(cx, &server, "kind-dev").await;
    wait_for_label(cx, window, "count", "1");
    for button in ["cancel", "ok"] {
        with_window(cx, window, |window, cx| {
            window.right_click(("row", 1_usize), cx);
        });
        cx.run_until_parked();
        choose(cx, window, "Delete…");
        assert_eq!(label(cx, window, "change-namespace"), "shop");
        let explanation = label(cx, window, "change-explanation");
        assert!(
            explanation.contains("ReplicaSet web-7d usually starts a new one"),
            "{explanation}"
        );
        // Cancel has the focus.
        press(cx, window, &["enter"]);
        cx.executor().advance_clock(Duration::from_secs(1));
        assert!(!has_dialog(cx, window));
        assert!(server.written().is_empty());

        with_window(cx, window, |window, cx| {
            window.right_click(("row", 1_usize), cx);
        });
        cx.run_until_parked();
        choose(cx, window, "Delete…");
        click(cx, window, button);
        wait_until_closed(cx, window);
    }
    wait_for_label(cx, window, "count", "0");
    let written = server.written();
    assert_eq!(written.len(), 1, "{written:?}");
    let (method, path) = (&*written[0].method, &*written[0].path);
    assert_eq!(
        (method, path),
        ("DELETE", "/api/v1/namespaces/shop/pods/web-1")
    );
    // A new pod with this name would have another one.
    assert!(written[0].body.contains("uid-of-web-1"));
}

#[gpui_kit::test]
async fn deleting_a_namespace_takes_its_name(cx: &mut TestAppContext) {
    let server = start();
    let window = open_cluster(cx, &server, "kind-dev").await;
    click_label(cx, window, "Namespaces");
    wait_for_label(cx, window, "count", "1");
    // One group of healthy ones, or no groups at all.
    let row = with_window(cx, window, |window, _| {
        usize::from(window.try_find(("row", 1_usize)).is_some())
    });
    with_window(cx, window, |window, cx| {
        window.right_click(("row", row), cx)
    });
    cx.run_until_parked();
    choose(cx, window, "Delete…");
    let explanation = label(cx, window, "change-explanation");
    assert!(explanation.starts_with("Everything in it is deleted too"));

    with_window(cx, window, |window, cx| window.input("sho", cx));
    cx.run_until_parked();
    press(cx, window, &["enter"]);
    click(cx, window, "ok");
    assert!(has_dialog(cx, window));
    assert!(server.written().is_empty());

    click(cx, window, "change-name");
    with_window(cx, window, |window, cx| window.input("p", cx));
    cx.run_until_parked();
    press(cx, window, &["enter"]);
    wait_until_closed(cx, window);
    let written = server.written();
    assert_eq!(written.len(), 1, "{written:?}");
    assert_eq!(written[0].path, "/api/v1/namespaces/shop");
}

#[gpui_kit::test]
async fn warns_when_something_else_chooses_the_number(cx: &mut TestAppContext) {
    let server = start();
    let target = r#""scaleTargetRef":{"apiVersion":"apps/v1","kind":"Deployment","name":"web"}"#;
    let spec = format!(r#""spec":{{{target},"minReplicas":2,"maxReplicas":9}}"#);
    let plural = "horizontalpodautoscalers";
    server.put_object(plural, "shop", "busy", r#""busy""#, "", &spec);
    let window = open_row_menu(cx, &server, "kind-dev").await;
    choose(cx, window, "Scale…");
    let warning = label(cx, window, ("change-warning", 0_usize));
    let expected = "HorizontalPodAutoscaler busy chooses this number by itself, between 2 and 9.";
    assert!(warning.starts_with(expected), "{warning}");
    close_with(cx, window, "cancel");

    // It is only a warning, so it doesn't stand in the way if the user may not
    // see autoscalers.
    server.forbid("/apis/autoscaling/v1/namespaces/shop/horizontalpodautoscalers");
    with_window(cx, window, |window, cx| {
        window.right_click(("row", 1_usize), cx);
    });
    cx.run_until_parked();
    choose(cx, window, "Scale…");
    assert_eq!(label(cx, window, ("change-warning", 0_usize)), "");
}

/// Changes the text in the editor, the way a user could with find and replace.
fn replace(cx: &mut TestAppContext, window: AnyWindowHandle, from: &str, to: &str) {
    click(cx, window, "yaml-editor");
    press(cx, window, &["secondary-a", "secondary-c"]);
    let copied = cx.read_from_clipboard().and_then(|copied| copied.text());
    let text = copied.expect("the YAML");
    assert!(text.contains(from), "{from} is missing in {text}");
    cx.write_to_clipboard(ClipboardItem::new_string(text.replace(from, to)));
    press(cx, window, &["secondary-v"]);
}

/// Opens the YAML of `web` in a tab, to edit it.
async fn start_editing(cx: &mut TestAppContext, server: &FakeCluster) -> AnyWindowHandle {
    let window = open_row_menu(cx, server, "kind-dev").await;
    click_item(cx, window, "Edit YAML");
    wait_for_label(cx, window, "yaml-review", "Review changes");
    assert!(label(cx, window, "tab-web").starts_with("web, Deployment"));
    window
}

/// Lets the cluster try it out, and waits for the question.
fn review(cx: &mut TestAppContext, window: AnyWindowHandle) {
    press(cx, window, &["secondary-s"]);
    wait_for_label(cx, window, "change-diff", "---");
    wait_until_ready(cx, window);
}

#[gpui_kit::test]
async fn editing_in_a_read_only_cluster_first_asks_to_allow_it(cx: &mut TestAppContext) {
    let server = start();
    let window = open_cluster(cx, &server, "shop-production").await;
    click_label(cx, window, "Deployments");
    wait_for_label(cx, window, "count", "1");
    click(cx, window, ("row", 1_usize));
    click(cx, window, "YAML");
    wait_for_label(cx, window, "yaml-edit", "Edit…");
    click(cx, window, "yaml-edit");
    close_with(cx, window, "cancel");
    assert_eq!(label(cx, window, "lock"), "Read-only");
    assert_eq!(label(cx, window, "yaml-edit"), "Edit…");

    // After a yes, it goes on with what the user wanted, and typing works.
    click(cx, window, "yaml-edit");
    close_with(cx, window, "ok");
    assert_eq!(label(cx, window, "lock"), "Changes allowed");
    wait_for_label(cx, window, "yaml-review", "Review changes");
    replace(cx, window, "replicas: 3", "replicas: 4");
    review(cx, window);
    assert_eq!(label(cx, window, "change-context"), "shop-production");
    assert!(server.written().is_empty());
}

#[gpui_kit::test]
async fn an_edit_is_only_made_after_a_yes(cx: &mut TestAppContext) {
    let server = start();
    let window = start_editing(cx, &server).await;
    replace(cx, window, "replicas: 3", "replicas: 4");
    review(cx, window);
    let diff = label(cx, window, "change-diff");
    assert!(
        diff.contains("\n-  replicas: 3\n+  replicas: 4\n"),
        "{diff}"
    );
    assert_eq!(label(cx, window, "change-context"), "kind-dev");
    assert_eq!(label(cx, window, "change-namespace"), "shop");
    close_with(cx, window, "cancel");
    assert!(server.written().is_empty());

    // What the user typed is still there.
    review(cx, window);
    click(cx, window, "ok");
    wait_until_closed(cx, window);
    let written = server.written();
    assert_eq!(written.len(), 1, "{written:?}");
    assert_eq!(written[0].method, "PUT");
    assert!(written[0].body.contains(r#""replicas":4"#), "{written:?}");

    // Back to the YAML of the cluster, which has it now.
    wait_for_label(cx, window, "yaml-edit", "Edit");
    let start = Instant::now();
    loop {
        click(cx, window, "yaml");
        press(cx, window, &["secondary-a", "secondary-c"]);
        let copied = cx.read_from_clipboard().and_then(|copied| copied.text());
        if copied.is_some_and(|text| text.contains("replicas: 4")) {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(20));
        // Without a selection, it follows the cluster again.
        press(cx, window, &["left"]);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui_kit::test]
async fn an_edit_starts_over_when_someone_else_was_first(cx: &mut TestAppContext) {
    let server = start();
    let window = start_editing(cx, &server).await;
    replace(cx, window, "replicas: 3", "replicas: 4");
    review(cx, window);
    let spec = r#""spec":{"paused":true,"replicas":3}"#;
    server.put_object("deployments", "shop", "web", r#""web""#, "", spec);
    click(cx, window, "ok");
    wait_for_label(cx, window, "change-problem", "Someone else changed it");
    assert!(server.written().is_empty());
    wait_for_label(cx, window, "change-explanation", "Someone else changed it");
    let diff = label(cx, window, "change-diff");
    assert!(
        diff.contains("\n   paused: true\n-  replicas: 3\n"),
        "{diff}"
    );

    click(cx, window, "ok");
    wait_until_closed(cx, window);
    let written = server.written();
    assert_eq!(written.len(), 1, "{written:?}");
    assert!(written[0].body.contains(r#""paused":true"#), "{written:?}");
}

#[gpui_kit::test]
async fn says_what_is_wrong_with_an_edit(cx: &mut TestAppContext) {
    let server = start();
    let window = start_editing(cx, &server).await;
    replace(cx, window, "replicas: 3", "replicas: [3");
    press(cx, window, &["secondary-s"]);
    let problem = label(cx, window, "yaml-problem");
    assert!(problem.starts_with("This is not valid YAML"), "{problem}");

    replace(cx, window, "replicas: [3", "replica: 3");
    server.refuse_next(
        "400 Bad Request",
        r#"strict decoding error: unknown field "spec.replica""#,
    );
    press(cx, window, &["secondary-s"]);
    let expected = r#"Kubernetes refused it: strict decoding error: unknown field "spec.replica"."#;
    wait_for_label(cx, window, "yaml-problem", expected);
    assert!(!has_dialog(cx, window));
    assert!(server.written().is_empty());
}

#[gpui_kit::test]
async fn an_edit_is_not_thrown_away_by_accident(cx: &mut TestAppContext) {
    let server = start();
    let window = start_editing(cx, &server).await;
    // Without changes, there is nothing to ask.
    click(cx, window, "yaml-cancel");
    wait_for_label(cx, window, "yaml-edit", "Edit");
    click(cx, window, "yaml-edit");
    wait_for_label(cx, window, "yaml-review", "Review changes");
    replace(cx, window, "replicas: 3", "replicas: 4");

    for leave in ["yaml-cancel", "switch-cluster"] {
        click(cx, window, leave);
        close_with(cx, window, "cancel");
        assert_ne!(label(cx, window, "yaml-review"), "", "{leave}");
    }
    for keys in ["secondary-w", "secondary-q"] {
        press(cx, window, &[keys]);
        close_with(cx, window, "cancel");
    }
    assert!(label(cx, window, "tab-web").starts_with("web, Deployment"));

    // Going to the list and back keeps it.
    click(cx, window, "tab-list");
    click(cx, window, "tab-web");
    press(cx, window, &["secondary-w"]);
    close_with(cx, window, "ok");
    assert_eq!(label(cx, window, "tab-web"), "");
    assert!(server.written().is_empty());
    // The shortcuts still work.
    press(cx, window, &["secondary-t"]);
    assert_eq!(label(cx, window, "cluster"), "");
}

#[gpui_kit::test]
async fn hidden_values_can_be_filled_in_while_editing(cx: &mut TestAppContext) {
    let server = start();
    let spec = r#""spec":{"replicas":3,"env":[{"name":"PASSWORD","value":"hunter2"}]}"#;
    server.put_object("deployments", "shop", "web", r#""web""#, "", spec);
    let window = start_editing(cx, &server).await;
    replace(cx, window, "name: PASSWORD", "name: SECRET");
    press(cx, window, &["secondary-s"]);
    let problem = label(cx, window, "yaml-problem");
    assert!(problem.contains("belongs to SECRET"), "{problem}");

    replace(cx, window, "name: SECRET", "name: PASSWORD");
    replace(cx, window, "replicas: 3", "replicas: 4");
    click(cx, window, "yaml-values");
    assert_eq!(label(cx, window, "yaml-values"), "");
    replace(cx, window, "value: hunter2", "value: swordfish");
    review(cx, window);
    let diff = label(cx, window, "change-diff");
    assert!(diff.contains("+    value: swordfish"), "{diff}");
    assert!(diff.contains("+  replicas: 4"), "{diff}");
}
