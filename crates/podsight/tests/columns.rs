//! Hides, resizes and remembers columns.

mod support;

use std::{fs, path::PathBuf};

use gpui_kit::{
    AnyWindowHandle, Pixels, Role, TestAppContext, point, px,
    test::{TestQueryExt, TestWindowExt},
};
use support::{
    click, contexts,
    fake_cluster::{FakeCluster, RUNNING},
    label, open, press, wait_for_label, with_window,
};

/// A file for one test, which goes away with it.
struct File(PathBuf);

impl File {
    fn new(name: &str) -> Self {
        let name = format!("podsight-{name}-{}", std::process::id());
        Self(std::env::temp_dir().join(name).join("settings.json"))
    }

    fn text(&self) -> String {
        fs::read_to_string(&self.0).unwrap_or_default()
    }
}

impl Drop for File {
    fn drop(&mut self) {
        if let Some(folder) = self.0.parent() {
            fs::remove_dir_all(folder).ok();
        }
    }
}

fn start() -> FakeCluster {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    server.put_pod("blog", "api", RUNNING);
    server
}

/// Starts the app, as if for the first time.
async fn start_app(
    cx: &mut TestAppContext,
    server: &FakeCluster,
    file: Option<&File>,
) -> AnyWindowHandle {
    let file = file.map(|file| file.0.clone());
    cx.update(|cx| podsight::load_settings(file, cx));
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "count", "2");
    window
}

fn headers(cx: &mut TestAppContext, window: AnyWindowHandle) -> String {
    with_window(cx, window, |window, _| {
        let headers = window.find_all_by_role(Role::ColumnHeader);
        let titles = headers.iter().filter_map(|header| header.label());
        titles.collect::<Vec<_>>().join(" ")
    })
}

fn width(cx: &mut TestAppContext, window: AnyWindowHandle, column: usize) -> Pixels {
    with_window(cx, window, |window, _| {
        window.find(("col-header", column)).bounds().size.width
    })
}

fn widen(cx: &mut TestAppContext, window: AnyWindowHandle, column: usize, by: Pixels) {
    with_window(cx, window, |window, cx| {
        let header = window.find(("col-header", column)).bounds();
        let from = point(header.right() - px(1.), header.center().y);
        window.drag(from, from + point(by, px(0.)), cx);
    });
    cx.run_until_parked();
}

const ALL: &str = "Name Namespace Status Restarts CPU Memory Age Node";
const NAMESPACE: usize = 0;
const NODE: usize = 6;

#[gpui_kit::test]
async fn columns_can_be_hidden(cx: &mut TestAppContext) {
    let server = start();
    let window = start_app(cx, &server, None).await;
    assert_eq!(headers(cx, window), ALL);
    let name = width(cx, window, 0);

    // The choice stays open for the next one.
    click(cx, window, "choose-columns");
    click(cx, window, ("column", NODE));
    click(cx, window, ("column", NAMESPACE));
    assert_eq!(
        headers(cx, window),
        "Name Status Restarts CPU Memory Age",
        "the name can't be hidden, so it is not in the choice"
    );
    assert!(width(cx, window, 0) > name, "the name takes the space");

    click(cx, window, ("column", NODE));
    assert!(headers(cx, window).ends_with("Age Node"));
    click(cx, window, "reset-columns");
    assert_eq!(headers(cx, window), ALL);
    assert_eq!(width(cx, window, 0), name);
}

#[gpui_kit::test]
async fn a_hidden_column_does_not_sort(cx: &mut TestAppContext) {
    let server = start();
    let window = start_app(cx, &server, None).await;
    let first = |cx: &mut TestAppContext| {
        // Under the heading.
        press(cx, window, &["home", "down"]);
        with_window(cx, window, |window, _| {
            let row = window.find(("row", 1_usize));
            let columns = row.label().unwrap_or_default();
            columns.split(',').next().unwrap_or_default().to_owned()
        })
    };
    let usual = first(cx);
    click(cx, window, ("col-header", 1_usize));
    click(cx, window, ("col-header", 1_usize));
    assert_ne!(first(cx), usual, "sorted by namespace, the last one first");
    click(cx, window, "choose-columns");
    click(cx, window, ("column", NAMESPACE));
    assert_eq!(headers(cx, window).split(' ').nth(1), Some("Status"));
    press(cx, window, &["escape"]);
    assert_eq!(first(cx), usual);
}

#[gpui_kit::test]
async fn a_list_looks_the_same_after_a_restart(cx: &mut TestAppContext) {
    let server = start();
    let file = File::new("restart");
    let window = start_app(cx, &server, Some(&file)).await;
    assert_eq!(file.text(), "", "nothing was changed yet");

    click(cx, window, "choose-columns");
    click(cx, window, ("column", NODE));
    press(cx, window, &["escape"]);
    let status = width(cx, window, 2);
    widen(cx, window, 2, px(60.));
    // The restarts, the most first.
    click(cx, window, ("col-header", 3_usize));
    click(cx, window, "group-by");
    press(cx, window, &["down", "enter"]);
    assert_eq!(label(cx, window, "group-by"), "Group by: Namespace");
    cx.run_until_parked();

    let saved = file.text();
    for private in ["kind-dev", "127.0.0.1", "shop", "blog", "web"] {
        assert!(!saved.contains(private), "{private} is in {saved}");
    }

    let window = start_app(cx, &server, Some(&file)).await;
    assert_eq!(headers(cx, window), ALL.trim_end_matches(" Node"));
    let now = width(cx, window, 2);
    assert!((now - status - px(60.)).abs() < px(1.), "{status}, {now}");
    assert_eq!(label(cx, window, "group-by"), "Group by: Namespace");
    assert_eq!(file.text(), saved);

    // A file that can't be read is no reason not to start.
    fs::write(&file.0, "{ oops").expect("written");
    let window = start_app(cx, &server, Some(&file)).await;
    assert_eq!(headers(cx, window), ALL);
}
