//! Reads how much pods use from a fake cluster.

mod fake_cluster;
mod support;

use fake_cluster::{FakeCluster, RUNNING};
use podsight_core::{PodUsage, Watch, WatchState, WatchedList};
use support::{connect, wait};

fn first(watch: &mut Watch<PodUsage>) -> WatchedList<PodUsage> {
    wait(watch.next()).expect("an answer")
}

fn message(state: &WatchState) -> &str {
    match state {
        WatchState::Reconnecting { message } | WatchState::Stopped { message } => message,
        _ => panic!("{state:?} has no message"),
    }
}

#[test]
fn usage_is_read_for_all_pods_or_for_one() {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    server.set_usage("shop", "web", "250m", "64Mi");
    server.set_usage("blog", "api", "1500000n", "2048Ki");
    let (_server, backend, cluster) = connect(server);

    let names = |list: &WatchedList<PodUsage>| {
        let items = list.items.iter().map(|usage| usage.name.clone());
        items.collect::<Vec<_>>()
    };
    let all = first(&mut backend.watch_usage(&cluster, None));
    assert_eq!(names(&all), ["api", "web"]);
    let shop = first(&mut backend.watch_usage(&cluster, Some("shop")));
    assert_eq!(names(&shop), ["web"]);

    let one = first(&mut backend.watch_pod_usage(&cluster, "shop", "web"));
    let total = one.items[0].total().expect("measured");
    assert_eq!((total.cpu, total.memory), (0.25, 67_108_864.));

    // Only started a moment ago.
    let none = first(&mut backend.watch_pod_usage(&cluster, "shop", "new"));
    assert_eq!((none.items.len(), none.state), (0, WatchState::Live));
}

#[test]
fn a_cluster_that_does_not_measure_is_explained() {
    let (_server, backend, cluster) = connect(FakeCluster::start());
    for mut watch in [
        backend.watch_usage(&cluster, None),
        backend.watch_pod_usage(&cluster, "shop", "web"),
    ] {
        let list = first(&mut watch);
        assert!(matches!(list.state, WatchState::Reconnecting { .. }));
        assert!(message(&list.state).contains("metrics-server"));
    }
}

#[test]
fn missing_permission_for_usage_is_explained() {
    let server = FakeCluster::start();
    server.forbid("/apis/metrics.k8s.io/v1beta1/pods");
    let (_server, backend, cluster) = connect(server);
    let list = first(&mut backend.watch_usage(&cluster, None));
    assert!(matches!(list.state, WatchState::Stopped { .. }));
    assert_eq!(
        message(&list.state),
        "you are not allowed to see how much CPU and memory pods use"
    );
}
