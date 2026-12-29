//! Opens the details of a pod in a headless window against a fake cluster.

mod support;

use gpui_kit::{
    AnyWindowHandle, InputEvent, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels,
    Point, TestAppContext, point, px, size,
    test::{ClickOptions, TestEventExt, TestWindowExt},
};
use support::{
    click, contexts,
    fake_cluster::{CRASHING, FakeCluster, RUNNING},
    label, open, press, wait_for_label, with_window,
};

/// Rows: a heading, then `api` and `web`.
async fn open_cluster(cx: &mut TestAppContext) -> (FakeCluster, AnyWindowHandle) {
    let server = FakeCluster::start();
    server.put_pod("shop", "api", RUNNING);
    server.put_pod("shop", "web", RUNNING);
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "pod-count", "2");
    (server, window)
}

#[gpui_kit::test]
async fn a_click_opens_the_details_and_they_stay_current(cx: &mut TestAppContext) {
    let (server, window) = open_cluster(cx).await;
    click(cx, window, ("row", 2_usize));
    wait_for_label(cx, window, "details-status", "Running");
    assert_eq!(label(cx, window, "details-of"), "web");
    assert_eq!(label(cx, window, "container-app"), "app, Running");
    assert_eq!(label(cx, window, "explanation"), "", "nothing is wrong");
    // The list makes room for them.
    assert_eq!(label(cx, window, ("row", 2_usize)), "web, Running");

    server.put_pod("shop", "web", CRASHING);
    wait_for_label(cx, window, "details-status", "CrashLoopBackOff");
    assert!(
        label(cx, window, "container-app")
            .starts_with("app, Waiting before it starts again, Restarted 14 times.")
    );

    assert_eq!(
        label(cx, window, "explanation"),
        "The program keeps crashing. The container app stopped with exit code 1. \
        Only the program itself knows why. \
        Next step: Read the logs from before the crash. The reason is usually in the last lines."
    );

    server.delete_pod("shop", "web");
    wait_for_label(cx, window, "details-problem", "This pod was deleted.");
    assert_eq!(
        label(cx, window, "details-status"),
        "CrashLoopBackOff",
        "the last details stay"
    );

    click(cx, window, "close-details");
    cx.run_until_parked();
    assert_eq!(label(cx, window, "details-of"), "");
    assert!(label(cx, window, ("row", 1_usize)).starts_with("api, shop, Running, 0, "));
}

#[gpui_kit::test]
async fn events_are_listed_from_new_to_old(cx: &mut TestAppContext) {
    let (server, window) = open_cluster(cx).await;
    server.add_event("shop", "api", "Pulled", "about another pod", 1);
    click(cx, window, ("row", 2_usize));
    wait_for_label(cx, window, "events-note", "None. Kubernetes usually keeps");

    server.add_event("shop", "web", "BackOff", "Back-off restarting", 9);
    server.add_event("shop", "web", "Started", "Container started", 2);
    wait_for_label(cx, window, ("event", 1_usize), "Started, 2 times, ");
    assert!(label(cx, window, ("event", 0_usize)).starts_with("BackOff, 9 times, "));
    assert_eq!(label(cx, window, ("event", 2_usize)), "");
    assert_eq!(label(cx, window, "events-note"), "");
}

#[gpui_kit::test]
async fn details_work_without_permission_for_events(cx: &mut TestAppContext) {
    let (server, window) = open_cluster(cx).await;
    server.forbid("/api/v1/namespaces/shop/events");
    click(cx, window, ("row", 2_usize));
    wait_for_label(
        cx,
        window,
        "events-note",
        "you are not allowed to see the events",
    );
    assert_eq!(label(cx, window, "container-app"), "app, Running");
}

#[gpui_kit::test]
async fn the_keyboard_opens_moves_and_closes(cx: &mut TestAppContext) {
    let (_server, window) = open_cluster(cx).await;
    press(cx, window, &["down"]);
    assert_eq!(label(cx, window, "details-of"), "", "only looking around");

    press(cx, window, &["enter"]);
    assert_eq!(label(cx, window, "details-of"), "api");
    press(cx, window, &["down"]);
    assert_eq!(label(cx, window, "details-of"), "web");

    press(cx, window, &["escape"]);
    assert_eq!(label(cx, window, "details-of"), "");
    let is_selected = with_window(cx, window, |window, _| {
        window.find(("row", 2_usize)).selected()
    });
    assert_eq!(is_selected, Some(true), "the pod stays selected");
    press(cx, window, &["up", "enter"]);
    assert_eq!(label(cx, window, "details-of"), "api");
}

#[gpui_kit::test]
async fn escape_also_works_after_a_click_in_the_details(cx: &mut TestAppContext) {
    let (_server, window) = open_cluster(cx).await;
    click(cx, window, ("row", 1_usize));
    wait_for_label(cx, window, "details-status", "Running");
    click(cx, window, "container-app");
    press(cx, window, &["escape"]);
    assert_eq!(label(cx, window, "details-of"), "");
    press(cx, window, &["down", "enter"]);
    assert_eq!(label(cx, window, "details-of"), "web");
}

#[gpui_kit::test]
async fn details_can_move_to_a_tab_and_stay_current_there(cx: &mut TestAppContext) {
    let (server, window) = open_cluster(cx).await;
    click(cx, window, ("row", 2_usize));
    wait_for_label(cx, window, "details-status", "Running");
    click(cx, window, "open-in-tab");
    cx.run_until_parked();
    assert_eq!(label(cx, window, "tab-web"), "web");
    assert_eq!(label(cx, window, "details-of"), "web");
    assert_eq!(label(cx, window, "pod-count"), "", "it has the whole page");
    let has_button = with_window(cx, window, |window, _| {
        window.try_find("close-details").is_some()
    });
    assert!(!has_button, "the tab has its own");

    click(cx, window, "tab-pods");
    cx.run_until_parked();
    assert_eq!(label(cx, window, "pod-count"), "2");
    assert_eq!(
        label(cx, window, "details-of"),
        "",
        "it is not in two places"
    );

    server.put_pod("shop", "web", CRASHING);
    wait_for_label(cx, window, "tab-web", "web, needs attention");
    click(cx, window, "tab-web");
    wait_for_label(cx, window, "details-status", "CrashLoopBackOff");
}

/// Each step is an update of its own, as with a real mouse. So the first click
/// has opened the panel before the second one arrives.
fn click_at(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    position: Point<Pixels>,
    click_count: usize,
) {
    let button = MouseButton::Left;
    let modifiers = with_window(cx, window, |window, _| window.modifiers());
    let down = MouseDownEvent {
        button,
        position,
        modifiers,
        click_count,
        ..Default::default()
    };
    let up = MouseUpEvent {
        button,
        position,
        modifiers,
        click_count,
    };
    for event in [down.to_platform_input(), up.to_platform_input()] {
        with_window(cx, window, |window, cx| window.dispatch_event(event, cx));
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
async fn a_double_click_opens_a_tab(cx: &mut TestAppContext) {
    let (_server, window) = open_cluster(cx).await;
    for is_right in [false, true] {
        let position = with_window(cx, window, |window, _| {
            let row = window.find(("row", 2_usize)).bounds();
            let x = if is_right {
                row.right() - px(30.)
            } else {
                row.left() + px(30.)
            };
            point(x, row.center().y)
        });
        click_at(cx, window, position, 1);
        assert_eq!(label(cx, window, "details-of"), "web");
        assert_eq!(label(cx, window, "pod-count"), "2", "next to the list");
        if is_right {
            let panel = with_window(cx, window, |window, _| {
                window.find("details-of").bounds().left()
            });
            assert!(panel < position.x, "the panel is under the pointer");
        }
        click_at(cx, window, position, 2);
        assert_eq!(label(cx, window, "tab-web"), "web");
        assert_eq!(label(cx, window, "details-of"), "web");
        assert_eq!(label(cx, window, "pod-count"), "", "it has the whole page");

        // The next time, it goes back to the tab that is there.
        click(cx, window, "tab-pods");
        cx.run_until_parked();
        assert_eq!(label(cx, window, "details-of"), "", "the panel is gone");
    }
}

#[gpui_kit::test]
async fn only_a_double_click_on_a_pod_opens_a_tab(cx: &mut TestAppContext) {
    let (_server, window) = open_cluster(cx).await;
    let center = |cx: &mut TestAppContext, row: usize| {
        with_window(cx, window, |window, _| {
            window.find(("row", row)).bounds().center()
        })
    };
    // Two slow clicks, and a double-click on something in the panel.
    let web = center(cx, 2);
    click_at(cx, window, web, 1);
    click_at(cx, window, web, 1);
    assert_eq!(label(cx, window, "pod-count"), "2");
    let name = with_window(cx, window, |window, _| {
        window.find("details-of").bounds().center()
    });
    click_at(cx, window, name, 1);
    click_at(cx, window, name, 2);
    assert_eq!(label(cx, window, "pod-count"), "2");
    // On a heading.
    let heading = center(cx, 0);
    click_at(cx, window, heading, 1);
    click_at(cx, window, heading, 2);
    assert_eq!(label(cx, window, "pod-count"), "2");
    assert_eq!(label(cx, window, "tab-web"), "");
}

fn click_with_modifier(cx: &mut TestAppContext, window: AnyWindowHandle, row: usize) {
    with_window(cx, window, |window, cx| {
        let options = ClickOptions::new().with_modifiers(Modifiers::secondary_key(cx));
        window.click_with_options(("row", row), options, cx);
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
async fn a_click_with_the_modifier_opens_a_tab_in_the_background(cx: &mut TestAppContext) {
    let (server, window) = open_cluster(cx).await;
    click_with_modifier(cx, window, 2);
    assert_eq!(label(cx, window, "tab-web"), "web");
    assert_eq!(label(cx, window, "pod-count"), "2", "the list stays");
    assert_eq!(label(cx, window, "details-of"), "", "without a panel");
    click_with_modifier(cx, window, 1);
    assert_eq!(label(cx, window, "tab-api"), "api");
    assert_eq!(label(cx, window, "pod-count"), "2");

    // It already follows its pod, before anyone looked at it.
    server.put_pod("shop", "web", CRASHING);
    wait_for_label(cx, window, "tab-web", "web, needs attention");
    click(cx, window, "tab-web");
    wait_for_label(cx, window, "details-status", "CrashLoopBackOff");
}

/// The first tab moves the rows down, so the second click is on another row.
#[gpui_kit::test]
async fn a_double_click_with_the_modifier_opens_one_tab(cx: &mut TestAppContext) {
    let (_server, window) = open_cluster(cx).await;
    let held = cx.update(|cx| Modifiers::secondary_key(cx));
    let position = with_window(cx, window, |window, cx| {
        window.change_modifiers(held, cx);
        window.find(("row", 2_usize)).bounds().center()
    });
    click_at(cx, window, position, 1);
    assert_eq!(label(cx, window, "tab-web"), "web");
    click_at(cx, window, position, 2);
    assert_eq!(label(cx, window, "tab-api"), "");
    assert_eq!(label(cx, window, "pod-count"), "2");
}

#[gpui_kit::test]
async fn a_pod_never_has_two_tabs(cx: &mut TestAppContext) {
    let (_server, window) = open_cluster(cx).await;
    click_with_modifier(cx, window, 2);
    click_with_modifier(cx, window, 1);
    click_with_modifier(cx, window, 2);

    // Both ways to open it lead to the tab that is there.
    click(cx, window, ("row", 2_usize));
    cx.run_until_parked();
    click(cx, window, "open-in-tab");
    cx.run_until_parked();
    assert_eq!(label(cx, window, "details-of"), "web");
    press(cx, window, &["ctrl-tab"]);
    assert_eq!(label(cx, window, "details-of"), "api");
    press(cx, window, &["ctrl-tab"]);
    assert_eq!(label(cx, window, "pod-count"), "2");
    press(cx, window, &["ctrl-shift-tab"]);
    assert_eq!(label(cx, window, "details-of"), "api");

    // What the keyboard sends for ] and [ with Shift. They also work in text.
    press(cx, window, &["secondary-}"]);
    assert_eq!(label(cx, window, "pod-count"), "2");
    click(cx, window, "filter");
    press(cx, window, &["secondary-{"]);
    assert_eq!(label(cx, window, "details-of"), "api");
}

#[gpui_kit::test]
async fn closing_goes_from_tab_to_tab_to_workspace(cx: &mut TestAppContext) {
    let (_server, window) = open_cluster(cx).await;
    let close = "secondary-w";
    for row in [1_usize, 2] {
        click(cx, window, ("row", row));
        cx.run_until_parked();
        click(cx, window, "open-in-tab");
        cx.run_until_parked();
        click(cx, window, "tab-pods");
        cx.run_until_parked();
    }
    click(cx, window, "tab-web");
    cx.run_until_parked();
    press(cx, window, &[close]);
    assert_eq!(label(cx, window, "tab-web"), "");
    assert_eq!(label(cx, window, "details-of"), "api");
    press(cx, window, &[close]);
    assert_eq!(label(cx, window, "tab-pods"), "", "no tabs, no bar");
    assert_eq!(label(cx, window, "pod-count"), "2");
    press(cx, window, &["enter"]);
    assert_eq!(
        label(cx, window, "details-of"),
        "web",
        "the list has the focus, and the same pod selected"
    );
    press(cx, window, &[close]);
    assert_eq!(
        label(cx, window, "pod-count"),
        "",
        "the workspace is closed"
    );
}

#[gpui_kit::test]
async fn everything_fits_in_the_smallest_window(cx: &mut TestAppContext) {
    let (_server, window) = open_cluster(cx).await;
    cx.simulate_window_resize(window, size(px(880.), px(480.)));
    click(cx, window, ("row", 1_usize));
    wait_for_label(cx, window, "details-status", "Running");
    for _ in 0..3 {
        with_window(cx, window, |_, _| {});
        cx.run_until_parked();
    }
    let (list, close) = with_window(cx, window, |window, _| {
        let status = window.find(("col-header", 1_usize)).bounds();
        (status, window.find("close-details").bounds())
    });
    assert!(
        close.right() <= px(880.),
        "the close button is at {close:?}"
    );
    assert!(list.right() <= close.left(), "the status is at {list:?}");
}

#[gpui_kit::test]
async fn details_show_cpu_and_memory(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    let spec = r#""containers":[{"name":"app","image":"shop/app:2","resources":{"limits":{"cpu":"500m","memory":"256Mi"}}}]"#;
    server.put_pod_with_spec("shop", "api", spec, RUNNING);
    server.put_pod("shop", "new", RUNNING);
    server.set_usage("shop", "api", "250m", "64Mi");
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "pod-count", "2");

    click(cx, window, ("row", 1_usize));
    wait_for_label(cx, window, "details-cpu", "0.25 cores");
    assert_eq!(label(cx, window, "details-memory"), "64 MiB");
    wait_for_label(
        cx,
        window,
        "container-app",
        "app, Running, Uses 0.25 of 0.5 CPU cores and 64 MiB of 256 MiB memory.",
    );

    click(cx, window, ("row", 2_usize));
    wait_for_label(cx, window, "details-usage", "Not measured yet.");
}

#[gpui_kit::test]
async fn details_explain_why_nothing_is_measured(cx: &mut TestAppContext) {
    let (_server, window) = open_cluster(cx).await;
    click(cx, window, ("row", 1_usize));
    wait_for_label(
        cx,
        window,
        "details-usage",
        "This cluster does not measure CPU and memory.",
    );
}
