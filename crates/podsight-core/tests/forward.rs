//! Forwards ports of a fake cluster through the public API.

mod fake_cluster;
mod support;

use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    time::Duration,
};

use fake_cluster::{CRASHING, FakeCluster, RUNNING};
use podsight_core::{
    Backend, Cluster, Content, Forward, ForwardState, ForwardTarget, PodFilter, ResourceKind,
    ResourceRef, ServicePort,
};
use support::{connect, wait};

/// Its port has a name.
const APP: &str = r#""containers":[{"name":"app","image":"a","ports":[{"containerPort":3000,"name":"web"},{"containerPort":53,"protocol":"UDP"}]}]"#;

fn put_pod(server: &FakeCluster, name: &str, status: &str) {
    server.put_pod_with_metadata("shop", name, r#""labels":{"app":"web"},"#, APP, status);
}

/// The ports of the pod `web`, as the user can choose them.
fn targets(backend: &Backend, cluster: &Cluster) -> Vec<Option<ForwardTarget>> {
    let mut watch = backend.watch_pod(cluster, "shop", "web");
    loop {
        let list = wait(watch.next()).expect("a list");
        if let Some(pod) = list.items.first() {
            let ports = pod.containers[0].setup.ports.iter();
            let web = ResourceRef::new(ResourceKind::pod(), "shop", "web");
            return ports.map(|it| ForwardTarget::of_pod(&web, it)).collect();
        }
    }
}

/// Port 80 of the Service `web`, which leads to the port `web` of its pods.
fn service(server: &FakeCluster, backend: &Backend, cluster: &Cluster) -> ForwardTarget {
    server.add_kind("v1", "services", "Service", true, &[("Name", "string")]);
    let spec = r#""spec":{"selector":{"app":"web"},"ports":[{"port":80,"targetPort":"web"}]}"#;
    server.put_object("services", "shop", "web", r#""web""#, "", spec);
    let kind = ResourceKind::new("", "v1", "services", "Service", true);
    let web = ResourceRef::new(kind, "shop", "web");
    let mut watch = backend.watch_resource(cluster, &web);
    loop {
        let list = wait(watch.next()).expect("a list");
        if let Some(details) = list.items.first() {
            let Some(Content::Service(service)) = &details.content else {
                panic!("not a Service");
            };
            let (pods, port): (&PodFilter, &ServicePort) =
                (details.pods.as_ref().expect("pods"), &service.ports[0]);
            return ForwardTarget::of_service(&web, pods, port).expect("a TCP port");
        }
    }
}

/// Says something to a forwarded port, and returns the answer.
fn say(forward: &Forward, text: &str) -> String {
    let address = (Ipv4Addr::LOCALHOST, forward.port());
    let mut stream = TcpStream::connect(address).expect("a connection");
    let limit = Some(Duration::from_secs(20));
    stream.set_read_timeout(limit).expect("a limit");
    stream.write_all(text.as_bytes()).expect("sent");
    let mut answer = vec![0; 100];
    let length = stream.read(&mut answer).unwrap_or_default();
    String::from_utf8_lossy(&answer[..length]).into_owned()
}

fn wait_for_state(forward: &mut Forward, is_right: impl Fn(&ForwardState) -> bool) -> ForwardState {
    loop {
        let state = wait(forward.next()).expect("a state");
        if is_right(&state) {
            return state;
        }
    }
}

#[test]
fn a_port_of_a_pod_answers_on_this_computer() {
    let server = FakeCluster::start();
    put_pod(&server, "web", RUNNING);
    let (_server, backend, cluster) = connect(server);
    let targets = targets(&backend, &cluster);
    assert!(targets[1].is_none(), "Kubernetes can't forward UDP");
    let target = targets[0].as_ref().expect("a TCP port");
    assert_eq!(target.title(), "Pod web, port 3000");
    let mut forward = wait(backend.forward(&cluster, target)).expect("a port");
    assert_eq!(say(&forward, "hello"), "web:3000 heard hello");
    assert_eq!(say(&forward, "again"), "web:3000 heard again");
    let state = wait_for_state(&mut forward, |state| state.pod.is_some());
    assert_eq!(state.pod.as_deref(), Some("web"));
    assert_eq!(state.problem, None);

    let port = forward.port();
    drop(forward);
    // Stopping happens in the background.
    for _ in 0..200 {
        if TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("it still listens");
}

#[test]
fn a_port_that_another_program_has_is_left_alone() {
    let server = FakeCluster::start();
    let other = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).expect("a port");
    let taken = other.local_addr().expect("an address").port();
    let spec = format!(
        r#""containers":[{{"name":"app","image":"a","ports":[{{"containerPort":{taken}}},{{"containerPort":1,"protocol":"UDP"}}]}}]"#
    );
    server.put_pod_with_spec("shop", "web", &spec, RUNNING);
    let (_server, backend, cluster) = connect(server);
    let target = targets(&backend, &cluster).remove(0).expect("a TCP port");
    let forward = wait(backend.forward(&cluster, &target)).expect("a port");
    assert_ne!(forward.port(), taken);
    assert_eq!(say(&forward, "hi"), format!("web:{taken} heard hi"));
}

#[test]
fn a_service_moves_on_to_another_pod() {
    let server = FakeCluster::start();
    put_pod(&server, "web-a", CRASHING);
    put_pod(&server, "web-b", RUNNING);
    let (server, backend, cluster) = connect(server);
    let target = service(&server, &backend, &cluster);
    assert_eq!(target.title(), "Service web, port 80");
    assert_eq!(target.url(8080), "http://localhost:8080");
    let mut forward = wait(backend.forward(&cluster, &target)).expect("a port");
    assert_eq!(say(&forward, "one"), "web-b:3000 heard one", "it is ready");

    put_pod(&server, "web-c", RUNNING);
    assert_eq!(say(&forward, "two"), "web-b:3000 heard two", "it stays");
    // The next connection comes before anyone could know about this.
    server.delete_pod("shop", "web-b");
    assert_eq!(say(&forward, "three"), "web-c:3000 heard three");

    server.delete_pod("shop", "web-c");
    wait_for_state(&mut forward, |state| state.pod.as_deref() == Some("web-c"));
    assert_eq!(say(&forward, "four"), "");
    let state = wait_for_state(&mut forward, |state| state.problem.is_some());
    assert_eq!(state.problem.as_deref(), Some("none of its pods is ready"));

    put_pod(&server, "web-d", RUNNING);
    wait_for_answer(&forward, "web-d:3000 heard five");
    wait_for_state(&mut forward, |state| state.problem.is_none());
}

/// The cluster needs a moment to tell about a new pod.
fn wait_for_answer(forward: &Forward, expected: &str) {
    for _ in 0..200 {
        if say(forward, "five") == expected {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("no answer");
}

#[test]
fn says_why_it_does_not_work_without_being_used() {
    let server = FakeCluster::start();
    put_pod(&server, "web", RUNNING);
    server.close_port("shop", "web", 3000);
    let (server, backend, cluster) = connect(server);
    let target = targets(&backend, &cluster).remove(0).expect("a TCP port");
    let problem = || {
        let mut forward = wait(backend.forward(&cluster, &target)).expect("a port");
        let state = wait_for_state(&mut forward, |state| state.problem.is_some());
        state.problem.expect("a problem")
    };
    assert_eq!(
        problem(),
        "nothing in pod web listens on port 3000. Check the port of the program."
    );
    server.forbid("/api/v1/namespaces/shop/pods/web/portforward");
    assert_eq!(
        problem(),
        "you are not allowed to forward ports in namespace shop"
    );
    server.allow_all();
    server.delete_pod("shop", "web");
    assert_eq!(problem(), "it does not exist anymore");
}
