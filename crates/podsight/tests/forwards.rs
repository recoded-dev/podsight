//! Makes ports of a cluster available on this computer.

mod support;

use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpStream},
    time::Duration,
};

use gpui_kit::{AnyWindowHandle, Role, SharedString, TestAppContext, test::TestQueryExt};
use support::{
    click, click_label, contexts,
    fake_cluster::{FakeCluster, RUNNING},
    label, open, wait_for_label, with_window,
};

const APP: &str = r#""containers":[{"name":"app","image":"a","ports":[{"containerPort":3000,"name":"web"},{"containerPort":53,"protocol":"UDP"}]}]"#;

fn start() -> FakeCluster {
    let server = FakeCluster::start();
    server.put_pod_with_metadata("shop", "web-1", r#""labels":{"app":"web"},"#, APP, RUNNING);
    // Now the pages with pods and with Services have different numbers.
    server.put_pod("shop", "zoo", RUNNING);
    server.add_kind("v1", "services", "Service", true, &[("Name", "string")]);
    let spec = r#""spec":{"selector":{"app":"web"},"ports":[{"port":80,"targetPort":"web"}]}"#;
    server.put_object("services", "shop", "web", r#""web""#, "", spec);
    server
}

async fn open_service(cx: &mut TestAppContext, server: &FakeCluster) -> AnyWindowHandle {
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "status", "Live");
    click_label(cx, window, "Services");
    wait_for_label(cx, window, "count", "1");
    click(cx, window, ("row", 0_usize));
    wait_for_label(cx, window, ("port", 0_usize), "80 → port web of its pods");
    window
}

/// The port on this computer, which is on the button that opens it.
fn wait_for_port(cx: &mut TestAppContext, window: AnyWindowHandle) -> u16 {
    for _ in 0..500 {
        cx.run_until_parked();
        let found = with_window(cx, window, |window, _| {
            let buttons = window.find_all_by_role(Role::Button);
            let mut labels = buttons.iter().filter_map(|button| button.label());
            labels.find_map(|label| label.strip_prefix("localhost:")?.parse().ok())
        });
        if let Some(port) = found {
            return port;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("nothing is forwarded");
}

fn say(port: u16, text: &str) -> Option<String> {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).ok()?;
    let limit = Some(Duration::from_secs(20));
    stream.set_read_timeout(limit).ok()?;
    stream.write_all(text.as_bytes()).ok()?;
    let mut answer = vec![0; 100];
    let length = stream.read(&mut answer).ok()?;
    Some(String::from_utf8_lossy(&answer[..length]).into_owned())
}

fn wait_until_closed(cx: &mut TestAppContext, port: u16) {
    for _ in 0..500 {
        cx.run_until_parked();
        if TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("it still listens");
}

#[gpui_kit::test]
async fn a_service_can_be_used_on_this_computer(cx: &mut TestAppContext) {
    let server = start();
    let window = open_service(cx, &server).await;
    assert_eq!(label(cx, window, "forwards"), "");
    click(cx, window, "forward");
    let port = wait_for_port(cx, window);
    assert_eq!(
        say(port, "hello").as_deref(),
        Some("web-1:3000 heard hello")
    );
    wait_for_label(cx, window, "forwards", "1 port forwarded");

    click(cx, window, SharedString::from(format!("open-{port}")));
    let url = cx.opened_url();
    assert_eq!(url, Some(format!("http://localhost:{port}")));

    // It goes on while the user looks at something else, and the status bar
    // still knows about it.
    click_label(cx, window, "Pods");
    click(cx, window, "forwards");
    wait_for_label(
        cx,
        window,
        "forward-Service web, port 80",
        "Service web, port 80. Namespace shop, pod web-1",
    );
    assert!(say(port, "again").is_some());
    click(cx, window, "stop-Service web, port 80");
    wait_until_closed(cx, port);
    assert_eq!(label(cx, window, "forwards"), "");
}

#[gpui_kit::test]
async fn a_container_has_buttons_for_its_ports(cx: &mut TestAppContext) {
    let server = start();
    server.close_port("shop", "web-1", 3000);
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "count", "2");
    click(cx, window, ("row", 1_usize));
    wait_for_label(cx, window, "container-app", "app");
    click(cx, window, "more-app");
    cx.run_until_parked();
    assert_eq!(label(cx, window, ("port", 1_usize)), "53/UDP");
    // There is only one, because Kubernetes can't forward UDP.
    click(cx, window, "forward");
    wait_for_label(
        cx,
        window,
        "forward-problem",
        "nothing in pod web-1 listens on port 3000",
    );
}

#[gpui_kit::test]
async fn ports_close_when_the_user_leaves_the_cluster(cx: &mut TestAppContext) {
    let server = start();
    let window = open_service(cx, &server).await;
    click(cx, window, "forward");
    let port = wait_for_port(cx, window);
    assert!(say(port, "hello").is_some());
    click(cx, window, "switch-cluster");
    wait_until_closed(cx, port);
}
