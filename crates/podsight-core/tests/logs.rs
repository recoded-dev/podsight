//! Follows the logs of a fake cluster through the public API.

mod fake_cluster;
mod support;

use fake_cluster::{APP, FakeCluster, PENDING, RUNNING};
use podsight_core::{Backend, Cluster, LogLines, LogSource, LogState, LogStream, PodDetails};
use support::{connect, wait};

const MADE_BY_REPLICA_SET: &str = r#""ownerReferences":[{"apiVersion":"apps/v1","kind":"ReplicaSet","name":"web-7d","uid":"1","controller":true}],"#;

/// Collects lines until this many arrived and the state is right.
fn wait_until(stream: &LogStream, lines: &mut LogLines, count: usize, state: &LogState) {
    loop {
        let news = wait(stream.next());
        lines.append(news.lines);
        if lines.len() >= count && news.state == *state {
            return;
        }
    }
}

fn details(backend: &Backend, cluster: &Cluster, pod: &str) -> PodDetails {
    let mut watch = backend.watch_pod(cluster, "shop", pod);
    loop {
        let list = wait(watch.next()).expect("a list");
        if let Some(pod) = list.items.first() {
            return PodDetails::clone(pod);
        }
    }
}

fn source(backend: &Backend, cluster: &Cluster) -> Vec<LogSource> {
    let pod = details(backend, cluster, "web");
    LogSource::of([&pod], &["app".to_owned()], false)
}

fn follow(server: FakeCluster) -> (FakeCluster, Backend, Cluster, LogStream) {
    let (server, backend, cluster) = connect(server);
    let sources = source(&backend, &cluster);
    let stream = backend.follow_logs(&cluster, "shop", sources, false);
    (server, backend, cluster, stream)
}

fn texts(lines: &LogLines) -> Vec<&str> {
    lines.iter().collect()
}

#[test]
fn starts_with_the_newest_lines_and_follows() {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    for number in 0..1_005 {
        server.write_log("shop", "web", &format!("line {number}"));
    }
    let (server, _backend, _cluster, stream) = follow(server);
    let mut lines = LogLines::default();
    wait_until(&stream, &mut lines, 1_000, &LogState::Live);
    assert_eq!(lines.len(), 1_000);
    assert_eq!(lines.iter().next(), Some("line 5"), "without its time");

    server.write_log("shop", "web", "one more");
    wait_until(&stream, &mut lines, 1_001, &LogState::Live);
    assert_eq!(lines.iter().last(), Some("one more"));
}

#[test]
fn a_silent_container_is_live_too() {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    let (_server, _backend, _cluster, stream) = follow(server);
    let mut lines = LogLines::default();
    wait_until(&stream, &mut lines, 0, &LogState::Live);
    assert!(lines.is_empty());
}

#[test]
fn no_line_is_lost_or_repeated_after_a_break() {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    // Within one second, which is all that Kubernetes looks at.
    server.write_log("shop", "web", "one");
    server.write_log("shop", "web", "two");
    server.write_log_behind("shop", "web", "an error");
    let (server, _backend, _cluster, stream) = follow(server);
    let mut lines = LogLines::default();
    wait_until(&stream, &mut lines, 3, &LogState::Live);

    server.stop();
    loop {
        if matches!(wait(stream.next()).state, LogState::Reconnecting { .. }) {
            break;
        }
    }
    server.write_log_behind("shop", "web", "another error");
    server.write_log("shop", "web", "three");
    server.start_again();
    wait_until(&stream, &mut lines, 5, &LogState::Live);
    assert_eq!(
        texts(&lines),
        ["one", "two", "an error", "another error", "three"]
    );
}

#[test]
fn continues_when_the_container_starts_again() {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    server.write_log("shop", "web", "one");
    server.close_log("shop", "web");
    let (server, _backend, _cluster, stream) = follow(server);
    let mut lines = LogLines::default();
    wait_until(&stream, &mut lines, 1, &LogState::Ended);

    server.write_log("shop", "web", "two");
    stream.resume();
    wait_until(&stream, &mut lines, 2, &LogState::Live);
    assert_eq!(texts(&lines), ["one", "two"]);
}

#[test]
fn waits_for_a_container_that_has_not_started() {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", PENDING);
    let (server, _backend, _cluster, stream) = follow(server);
    let LogState::NoLogs { message } = wait(stream.next()).state else {
        panic!("there is a log");
    };
    assert_eq!(message, "container app in pod web is waiting to start");

    server.put_pod("shop", "web", RUNNING);
    server.write_log("shop", "web", "started");
    stream.resume();
    let mut lines = LogLines::default();
    wait_until(&stream, &mut lines, 1, &LogState::Live);
    assert_eq!(texts(&lines), ["started"]);
}

#[test]
fn says_which_permission_is_missing() {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    server.forbid("/api/v1/namespaces/shop/pods/web/log");
    let (_server, _backend, _cluster, stream) = follow(server);
    assert_eq!(
        wait(stream.next()).state,
        LogState::Stopped {
            message: "you are not allowed to read the logs in namespace shop".to_owned()
        }
    );
}

#[test]
fn reads_what_was_written_before_the_container_started_again() {
    let server = FakeCluster::start();
    server.put_pod("shop", "web", RUNNING);
    let (server, backend, cluster) = connect(server);
    let sources = source(&backend, &cluster);
    let stream = backend.follow_logs(&cluster, "shop", sources.clone(), true);
    assert!(matches!(wait(stream.next()).state, LogState::NoLogs { .. }));

    server.write_log("shop", "web", "starting");
    server.write_log("shop", "web", "disk full");
    server.restart_log("shop", "web");
    server.write_log("shop", "web", "starting again");
    let stream = backend.follow_logs(&cluster, "shop", sources, true);
    let mut lines = LogLines::default();
    wait_until(&stream, &mut lines, 2, &LogState::Ended);
    assert_eq!(texts(&lines), ["starting", "disk full"]);
}

#[test]
fn containers_can_be_read_together() {
    let server = FakeCluster::start();
    let containers = r#""containers":[{"name":"app","image":"a"},{"name":"proxy","image":"b"}]"#;
    server.put_pod_with_spec("shop", "web", containers, RUNNING);
    server.write_log("shop", "web", "one");
    server.write_log("shop", "web/proxy", "two");
    server.write_log_behind("shop", "web/proxy", "an error");
    server.write_log("shop", "web", "three");
    server.close_log("shop", "web/proxy");
    let (server, backend, cluster) = connect(server);
    let both = ["app".to_owned(), "proxy".to_owned()];
    let both = LogSource::of([&details(&backend, &cluster, "web")], &both, false);
    let stream = backend.follow_logs(&cluster, "shop", both, false);
    let mut lines = LogLines::default();
    wait_until(&stream, &mut lines, 4, &LogState::Live);
    let expected = [
        "app   | one",
        "proxy | two",
        "proxy | an error",
        "app   | three",
    ];
    assert_eq!(texts(&lines), expected, "in the order of time");

    // Among the logs of other pods, the pod comes first.
    let names = ["app".to_owned(), "proxy".to_owned()];
    let sources = LogSource::of([&details(&backend, &cluster, "web")], &names, true);
    let stream_of_pods = backend.follow_logs(&cluster, "shop", sources, false);
    let mut lines_of_pods = LogLines::default();
    wait_until(&stream_of_pods, &mut lines_of_pods, 4, &LogState::Live);
    assert_eq!(
        texts(&lines_of_pods)[..2],
        ["web app   | one", "web proxy | two"]
    );

    // One starts again while the other one keeps running.
    server.write_log("shop", "web/proxy", "four");
    stream.container_runs("web", "proxy");
    wait_until(&stream, &mut lines, 5, &LogState::Live);
    assert_eq!(texts(&lines).last(), Some(&"proxy | four"));
}

/// What happens when a Deployment gets a new version.
#[test]
fn pods_come_and_go_while_their_logs_are_read_together() {
    let server = FakeCluster::start();
    for (pod, line) in [("web-7d-aaaaa", "one"), ("web-7d-bbbbb", "two")] {
        server.put_pod_with_metadata("shop", pod, MADE_BY_REPLICA_SET, APP, RUNNING);
        server.write_log("shop", pod, line);
    }
    let (server, backend, cluster) = connect(server);
    let of = |pods: &[&str]| {
        let pods: Vec<_> = pods
            .iter()
            .map(|pod| details(&backend, &cluster, pod))
            .collect();
        LogSource::of(&pods, &["app".to_owned()], true)
    };
    let before = of(&["web-7d-aaaaa", "web-7d-bbbbb"]);
    let stream = backend.follow_logs(&cluster, "shop", before, false);
    let mut lines = LogLines::default();
    wait_until(&stream, &mut lines, 2, &LogState::Live);
    assert_eq!(texts(&lines), ["aaaaa | one", "bbbbb | two"]);

    server.put_pod_with_metadata("shop", "web-8f-ccccc", MADE_BY_REPLICA_SET, APP, RUNNING);
    stream.set_sources(of(&["web-7d-bbbbb", "web-8f-ccccc"]));
    server.write_log("shop", "web-8f-ccccc", "three");
    // It is still stopping, and what it says then matters most.
    server.write_log("shop", "web-7d-aaaaa", "goodbye");
    server.close_log("shop", "web-7d-aaaaa");
    server.delete_pod("shop", "web-7d-aaaaa");
    wait_until(&stream, &mut lines, 4, &LogState::Live);
    let mut last = texts(&lines)[2..].to_vec();
    last.sort_unstable();
    assert_eq!(last, ["aaaaa | goodbye", "ccccc | three"]);

    // Nothing was read twice, and nobody waits for the pod that is gone.
    stream.set_sources(Vec::new());
    server.close_log("shop", "web-7d-bbbbb");
    server.close_log("shop", "web-8f-ccccc");
    wait_until(&stream, &mut lines, 4, &LogState::Ended);
    assert_eq!(lines.len(), 4);
}
