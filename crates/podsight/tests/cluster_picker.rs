//! Drives the real view in a headless window against a stub API server.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};

use gpui_kit::{AnyWindowHandle, AppContext, TestAppContext, WindowOptions, test::TestWindowExt};
use podsight::ClusterPicker;
use podsight_core::{Backend, Contexts};

/// Answers every request like `GET /version` on a real API server.
fn stub_api_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("address");
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.expect("connection");
            let mut lines = BufReader::new(stream.try_clone().expect("clone")).lines();
            while lines.next().is_some_and(|l| l.is_ok_and(|l| !l.is_empty())) {}
            let body = r#"{"major":"1","minor":"37","gitVersion":"v1.37.0-stub","gitCommit":"","gitTreeState":"","buildDate":"","goVersion":"","compiler":"","platform":""}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
            .expect("respond");
        }
    });
    format!("http://{address}")
}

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

fn contexts(server: &str) -> Contexts {
    Contexts::from_yaml(&format!(
        r#"
apiVersion: v1
kind: Config
current-context: kind-dev
clusters: [{{ name: local, cluster: {{ server: "{server}" }} }}]
contexts: [{{ name: kind-dev, context: {{ cluster: local, user: dev }} }}]
users: [{{ name: dev, user: {{}} }}]
"#
    ))
    .expect("valid kubeconfig")
}

async fn open(cx: &mut TestAppContext, contexts: Contexts) -> AnyWindowHandle {
    // The backend's Tokio threads are outside GPUI's deterministic executor.
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    let backend = Backend::new().expect("backend");
    let (window, _) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| ClusterPicker::new(backend, Ok(contexts)))
            })
        })
        .await
        .expect("open window");
    window
}

/// Waits in real time: gpui-kit's own `wait_for` advances a simulated clock,
/// which Tokio and the network do not follow.
fn wait_for_status(cx: &mut TestAppContext, window: AnyWindowHandle, prefix: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        let status = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.find("status").label().map(str::to_owned)
            })
            .expect("window")
            .unwrap_or_default();
        if status.starts_with(prefix) {
            return;
        }
        assert!(Instant::now() < deadline, "last status: {status}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui_kit::test]
async fn does_not_connect_until_a_context_is_picked(cx: &mut TestAppContext) {
    let window = open(cx, contexts(&stub_api_server())).await;

    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("status").label(),
            Some("Pick a cluster to connect to.")
        );
    })
    .expect("window");
}

#[gpui_kit::test]
async fn picking_a_context_shows_the_server_version(cx: &mut TestAppContext) {
    let window = open(cx, contexts(&stub_api_server())).await;

    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("context-kind-dev", cx);
    })
    .expect("window");

    wait_for_status(
        cx,
        window,
        "Connected to kind-dev (Kubernetes v1.37.0-stub)",
    );
}

#[gpui_kit::test]
async fn an_unreachable_cluster_shows_an_error(cx: &mut TestAppContext) {
    // Bind and drop, so the port is known to refuse connections.
    let address = TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("address");
    let window = open(cx, contexts(&format!("http://{address}"))).await;

    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("context-kind-dev", cx);
    })
    .expect("window");

    wait_for_status(cx, window, "Could not connect to kind-dev:");
}

#[gpui_kit::test]
async fn cancelling_stops_the_connection_attempt(cx: &mut TestAppContext) {
    let (server, events) = silent_api_server();
    let window = open(cx, contexts(&server)).await;

    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("cancel-connection").is_none());
        window.click("context-kind-dev", cx);
    })
    .expect("window");
    wait_for_status(cx, window, "Connecting to kind-dev");
    assert_eq!(
        events.recv_timeout(Duration::from_secs(20)),
        Ok(SilentServerEvent::RequestReceived)
    );

    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("cancel-connection", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("status").label(),
            Some("Pick a cluster to connect to.")
        );
        assert!(window.try_find("cancel-connection").is_none());
    })
    .expect("window");
    cx.run_until_parked();
    assert_eq!(
        events.recv_timeout(Duration::from_secs(5)),
        Ok(SilentServerEvent::ConnectionClosed)
    );
}
