//! Drives the choice of a cluster in a headless window.

mod support;

use std::{
    io::Read,
    net::TcpListener,
    sync::mpsc::{Receiver, channel},
    time::Duration,
};

use gpui_kit::{TestAppContext, test::TestWindowExt};
use support::{
    click, contexts, fake_cluster::FakeCluster, label, named_contexts, open, wait_for_label,
    with_window,
};

const PROMPT: &str = "From your kubeconfig. PodSight connects only to the one you pick.";

#[derive(Debug, PartialEq)]
enum SilentServerEvent {
    RequestReceived,
    ConnectionClosed,
}

/// Accepts one request and never answers it, like a cluster that hangs.
fn silent_api_server() -> (String, Receiver<SilentServerEvent>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("address");
    let (events, received) = channel();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("connection");
        let mut buffer = [0; 1024];
        assert!(stream.read(&mut buffer).expect("request") > 0);
        events.send(SilentServerEvent::RequestReceived).ok();
        // Ends with zero bytes or an error once the client hangs up.
        while stream.read(&mut buffer).is_ok_and(|count| count > 0) {}
        events.send(SilentServerEvent::ConnectionClosed).ok();
    });
    (format!("http://{address}"), received)
}

#[gpui_kit::test]
async fn does_not_connect_until_a_context_is_picked(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    let window = open(cx, contexts(&server.url)).await;

    assert_eq!(label(cx, window, "status"), PROMPT);
    assert_eq!(
        label(cx, window, "context-kind-dev"),
        "kind-dev, kubectl's current"
    );
    assert!(server.requests().is_empty());
}

#[gpui_kit::test]
async fn picking_a_context_opens_the_cluster(cx: &mut TestAppContext) {
    let server = FakeCluster::start();
    let window = open(cx, contexts(&server.url)).await;

    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "status", "Live");
    with_window(cx, window, |window, _| {
        assert!(window.try_find("context-kind-dev").is_none());
    });
    assert_eq!(label(cx, window, "pod-count"), "0");
}

#[gpui_kit::test]
async fn an_unreachable_cluster_shows_an_error(cx: &mut TestAppContext) {
    // Bind and drop, so the port is known to refuse connections.
    let address = TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("address");
    let window = open(cx, contexts(&format!("http://{address}"))).await;

    click(cx, window, "context-kind-dev");
    wait_for_label(
        cx,
        window,
        "status",
        "Could not connect to kind-dev: the cluster cannot be reached.",
    );
}

#[gpui_kit::test]
async fn cancelling_stops_the_connection_attempt(cx: &mut TestAppContext) {
    let (server, events) = silent_api_server();
    let window = open(cx, contexts(&server)).await;

    with_window(cx, window, |window, _| {
        assert!(window.try_find("cancel-connection").is_none());
    });
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "status", "Connecting to kind-dev");
    assert_eq!(
        events.recv_timeout(Duration::from_secs(20)),
        Ok(SilentServerEvent::RequestReceived)
    );

    click(cx, window, "cancel-connection");
    assert_eq!(label(cx, window, "status"), PROMPT);
    with_window(cx, window, |window, _| {
        assert!(window.try_find("cancel-connection").is_none());
    });
    cx.run_until_parked();
    assert_eq!(
        events.recv_timeout(Duration::from_secs(5)),
        Ok(SilentServerEvent::ConnectionClosed)
    );
}

#[gpui_kit::test]
async fn another_cluster_is_chosen_on_the_start_page(cx: &mut TestAppContext) {
    let dev = FakeCluster::start();
    let staging = FakeCluster::start();
    let servers = [("kind-dev", &*dev.url), ("shop-staging", &*staging.url)];
    let window = open(cx, named_contexts(&servers)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "status", "Live");
    assert_eq!(label(cx, window, "cluster"), "kind-dev");

    click(cx, window, "switch-cluster");
    assert_eq!(label(cx, window, "status"), PROMPT);
    cx.run_until_parked();
    assert!(staging.requests().is_empty());

    // The search field has the focus.
    with_window(cx, window, |window, cx| window.input("STAG", cx));
    cx.run_until_parked();
    with_window(cx, window, |window, _| {
        assert!(window.try_find("context-kind-dev").is_none());
    });
    click(cx, window, "context-shop-staging");
    wait_for_label(cx, window, "status", "Live");
    assert_eq!(label(cx, window, "cluster"), "shop-staging");
}
