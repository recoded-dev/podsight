//! Follows the pods of a fake cluster through the public API.

mod fake_cluster;

use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use fake_cluster::{CRASHING, FakeCluster, RUNNING};
use podsight_core::{Backend, Cluster, Contexts, PodList, Watch, WatchState, WatchedList};

fn connect(server: FakeCluster) -> (FakeCluster, Backend, Cluster) {
    let contexts = Contexts::from_yaml(&format!(
        r#"
apiVersion: v1
kind: Config
clusters: [{{ name: local, cluster: {{ server: "{}" }} }}]
contexts: [{{ name: kind-dev, context: {{ cluster: local, user: dev, namespace: shop }} }}]
users: [{{ name: dev, user: {{}} }}]
"#,
        server.url
    ))
    .expect("valid kubeconfig");
    let backend = Backend::new().expect("backend");
    let cluster = wait(backend.connect(&contexts, "kind-dev")).expect("connected");
    (server, backend, cluster)
}

/// Runs a future without Tokio, like GPUI does.
fn wait<T>(future: impl Future<Output = T>) -> T {
    struct Unpark(std::thread::Thread);
    impl std::task::Wake for Unpark {
        fn wake(self: std::sync::Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = std::sync::Arc::new(Unpark(std::thread::current())).into();
    let mut context = std::task::Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    let started = Instant::now();
    loop {
        if let std::task::Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return value;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "nothing happened"
        );
        std::thread::park_timeout(Duration::from_secs(1));
    }
}

fn wait_until<T>(
    watch: &mut Watch<T>,
    is_done: impl Fn(&WatchedList<T>) -> bool,
) -> WatchedList<T> {
    loop {
        let list = wait(watch.next()).expect("the watch is running");
        if is_done(&list) {
            return list;
        }
    }
}

fn names(list: &PodList) -> Vec<&str> {
    list.items.iter().map(|pod| pod.name.as_str()).collect()
}

#[test]
fn follows_pods_that_appear_change_and_disappear() {
    let (server, backend, cluster) = connect(FakeCluster::start());
    server.put_pod("shop", "web", RUNNING);
    server.put_pod("blog", "web", RUNNING);
    assert_eq!(cluster.namespace(), Some("shop"));
    assert_eq!(cluster.version(), "v1.37.0-fake");

    let mut watch = backend.watch_pods(&cluster, None);
    let list = wait_until(&mut watch, |list| list.state == WatchState::Live);
    let namespaces: Vec<_> = list
        .items
        .iter()
        .map(|pod| pod.namespace.as_str())
        .collect();
    assert_eq!(namespaces, ["blog", "shop"]);

    server.put_pod("shop", "api", RUNNING);
    let list = wait_until(&mut watch, |list| list.items.len() == 3);
    assert_eq!(names(&list), ["web", "api", "web"]);

    server.put_pod("shop", "api", CRASHING);
    let list = wait_until(&mut watch, |list| {
        list.items[1].status == "CrashLoopBackOff"
    });
    assert!(list.items[1].needs_attention(SystemTime::now()));

    server.delete_pod("shop", "api");
    wait_until(&mut watch, |list| names(list) == ["web", "web"]);
}

#[test]
fn follows_only_the_chosen_namespace() {
    let (server, backend, cluster) = connect(FakeCluster::start());
    server.put_pod("blog", "other", RUNNING);
    server.put_pod("shop", "web", RUNNING);

    let mut watch = backend.watch_pods(&cluster, Some("shop"));
    wait_until(&mut watch, |list| names(list) == ["web"]);
    server.put_pod("blog", "another", RUNNING);
    server.put_pod("shop", "api", RUNNING);
    let list = wait_until(&mut watch, |list| list.items.len() > 1);
    assert_eq!(names(&list), ["api", "web"]);
}

#[test]
fn recovers_when_the_cluster_restarts() {
    let (server, backend, cluster) = connect(FakeCluster::start());
    server.put_pod("shop", "old", RUNNING);
    let mut watch = backend.watch_pods(&cluster, None);
    wait_until(&mut watch, |list| list.state == WatchState::Live);

    server.stop();
    let list = wait_until(&mut watch, |list| list.state != WatchState::Live);
    assert!(
        matches!(list.state, WatchState::Reconnecting { .. }),
        "{list:?}"
    );
    assert_eq!(names(&list), ["old"], "the last known pods stay visible");

    server.delete_pod("shop", "old");
    server.put_pod("shop", "new", RUNNING);
    server.start_again();
    let list = wait_until(&mut watch, |list| list.state == WatchState::Live);
    assert_eq!(names(&list), ["new"]);
}

#[test]
fn a_refusal_stops_at_first_but_not_after_a_restart() {
    let (server, backend, cluster) = connect(FakeCluster::start());
    server.put_pod("shop", "web", RUNNING);
    server.forbid("/api/v1/pods");

    let mut refused = backend.watch_pods(&cluster, None);
    let list = wait(refused.next()).expect("a state");
    let WatchState::Stopped { message } = list.state else {
        panic!("{:?}", list.state);
    };
    assert_eq!(
        message,
        "you are not allowed to list pods in all namespaces. Choose one namespace instead"
    );
    assert!(wait(refused.next()).is_none(), "the watch has ended");

    // The permission for one namespace is enough to see that namespace.
    let mut watch = backend.watch_pods(&cluster, Some("shop"));
    wait_until(&mut watch, |list| list.state == WatchState::Live);
    server.stop();
    server.forbid("/api/v1/namespaces/shop/pods");
    server.start_again();
    wait_until(
        &mut watch,
        |list| matches!(&list.state, WatchState::Reconnecting { message } if message.contains("not allowed")),
    );
    server.allow_all();
    wait_until(&mut watch, |list| list.state == WatchState::Live);
}

#[test]
fn many_changes_cause_few_updates() {
    let (server, backend, cluster) = connect(FakeCluster::start());
    let mut watch = backend.watch_pods(&cluster, None);
    wait_until(&mut watch, |list| list.state == WatchState::Live);

    let started = Instant::now();
    for index in 0..2000 {
        server.put_pod("shop", &format!("web-{index:04}"), RUNNING);
    }
    let mut updates = 0;
    while wait(watch.next())
        .expect("the watch is running")
        .items
        .len()
        < 2000
    {
        updates += 1;
    }
    let allowed = started.elapsed().as_millis() / 100 + 1;
    assert!(updates <= allowed, "{updates} updates, {allowed} allowed");
}

#[test]
fn dropping_the_watch_stops_it() {
    let (server, backend, cluster) = connect(FakeCluster::start());
    let mut watch = backend.watch_pods(&cluster, None);
    wait_until(&mut watch, |list| list.state == WatchState::Live);
    // The version, the list, and the watch request that follows it.
    server.wait_for_requests(3);
    drop(watch);

    // A running watch would come back after this restart.
    server.stop();
    // Cancelling takes effect when the task next waits for something, so it
    // may have just started one more request. That one finds no server.
    std::thread::sleep(Duration::from_millis(300));
    let before = server.requests();
    server.start_again();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(server.requests(), before);
}

#[test]
fn follows_the_names_of_namespaces() {
    let (server, backend, cluster) = connect(FakeCluster::start());
    server.put_pod("shop", "web", RUNNING);
    let mut watch = backend.watch_namespaces(&cluster);
    let list = wait(watch.next()).expect("a list");
    assert_eq!(list.state, WatchState::Live);
    assert_eq!(list.items, [Arc::new("shop".to_owned())]);

    server.put_pod("blog", "web", RUNNING);
    let list = wait(watch.next()).expect("a list");
    assert_eq!(
        list.items,
        ["blog", "shop"].map(|name| Arc::new(name.to_owned()))
    );
}

#[test]
fn follows_one_pod() {
    let (server, backend, cluster) = connect(FakeCluster::start());
    server.put_pod("shop", "api", RUNNING);
    server.put_pod("shop", "web", RUNNING);

    let mut watch = backend.watch_pod(&cluster, "shop", "web");
    let list = wait_until(&mut watch, |list| list.state == WatchState::Live);
    assert_eq!(list.items.len(), 1);
    assert_eq!(list.items[0].row.name, "web");
    assert_eq!(list.items[0].containers[0].image, "shop/app:2");

    server.put_pod("shop", "api", CRASHING);
    server.put_pod("shop", "web", CRASHING);
    let list = wait_until(&mut watch, |list| list.items[0].containers[0].restarts > 0);
    assert_eq!(list.items[0].row.status, "CrashLoopBackOff");

    server.delete_pod("shop", "web");
    wait_until(&mut watch, |list| list.items.is_empty());
}
