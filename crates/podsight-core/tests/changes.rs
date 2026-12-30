//! Changes things in a cluster, and makes sure that nothing else does.

mod fake_cluster;
mod support;

use std::time::SystemTime;

use fake_cluster::{FakeCluster, RUNNING, Written};
use podsight_core::{
    Action, Backend, Change, Cluster, Error, ResourceKind, ResourceRef, Result, Subject,
};
use support::{connect, wait};

const WEB: &str = "/apis/apps/v1/namespaces/shop/deployments/web";

fn start() -> (FakeCluster, Backend, Cluster) {
    let server = FakeCluster::start();
    let columns = [("Name", "string")];
    server.add_kind("apps/v1", "deployments", "Deployment", true, &columns);
    let spec = r#""spec":{"replicas":3}"#;
    server.put_object("deployments", "shop", "web", r#""web""#, "", spec);
    server.put_pod("shop", "web-1", RUNNING);
    connect(server)
}

fn web() -> ResourceRef {
    let kind = ResourceKind::new("apps", "v1", "deployments", "Deployment", true);
    ResourceRef::new(kind, "shop", "web")
}

fn pod() -> ResourceRef {
    ResourceRef::new(ResourceKind::pod(), "shop", "web-1")
}

fn look_up(backend: &Backend, cluster: &Cluster, about: &ResourceRef, action: Action) -> Subject {
    wait(backend.look_up(cluster, about, action)).expect("it exists")
}

fn send(backend: &Backend, change: Change) -> Result<()> {
    wait(backend.change(change.confirm()))
}

/// The only request that changed something.
fn only(server: &FakeCluster) -> Written {
    let mut written = server.written();
    assert_eq!(written.len(), 1, "{written:?}");
    written.remove(0)
}

#[test]
fn restarts_like_kubectl() {
    let (server, backend, cluster) = start();
    let web = look_up(&backend, &cluster, &web(), Action::Restart);
    assert_eq!((web.context(), web.replicas()), ("kind-dev", None));
    assert!(web.age(SystemTime::now()).is_some());
    assert_eq!(web.owner(), None);
    let change = web.restart();
    assert!(server.written().is_empty(), "looking changes nothing");

    send(&backend, change).expect("restarted");
    let Written {
        method, path, body, ..
    } = only(&server);
    assert_eq!((&*method, &*path), ("PATCH", WEB));
    assert!(
        body.starts_with(
            r#"{"metadata":{"uid":"uid-of-web"},"spec":{"template":{"metadata":{"annotations":{"kubectl.kubernetes.io/restartedAt":"20"#
        ),
        "{body}"
    );
}

#[test]
fn scales_from_the_number_that_there_is() {
    let (server, backend, cluster) = start();
    let web = look_up(&backend, &cluster, &web(), Action::Scale);
    assert_eq!(web.replicas(), Some(3));
    send(&backend, web.scale(5)).expect("scaled");
    let written = only(&server);
    assert_eq!(written.path, format!("{WEB}/scale"));
    assert_eq!(
        written.body,
        r#"{"metadata":{"uid":"uid-of-web"},"spec":{"replicas":5}}"#
    );
}

#[test]
fn deletes_only_the_one_that_was_there() {
    let (server, backend, cluster) = start();
    let pod = look_up(&backend, &cluster, &pod(), Action::Delete);
    send(&backend, pod.delete()).expect("deleted");
    let written = only(&server);
    assert_eq!(
        (&*written.method, &*written.path),
        ("DELETE", "/api/v1/namespaces/shop/pods/web-1")
    );
    assert!(
        written
            .body
            .contains(r#""preconditions":{"uid":"uid-of-web-1"}"#),
        "{written:?}"
    );

    // It is gone now.
    let result = send(&backend, pod.delete());
    assert!(matches!(result, Err(Error::Gone)), "{result:?}");
    let result = wait(backend.look_up(&cluster, pod.about(), Action::Delete));
    assert!(matches!(result, Err(Error::Gone)), "{result:?}");
}

#[test]
fn a_read_only_cluster_is_never_changed() {
    let (server, backend, cluster) = start();
    assert!(!cluster.is_read_only(), "kind made it");
    let web = look_up(&backend, &cluster, &web(), Action::Scale);
    // Also counts for what was prepared before.
    cluster.clone().set_read_only(true);
    for change in [web.restart(), web.scale(0), web.delete()] {
        let result = send(&backend, change);
        assert!(matches!(result, Err(Error::ReadOnly)), "{result:?}");
    }
    assert!(server.written().is_empty());

    cluster.set_read_only(false);
    send(&backend, web.delete()).expect("deleted");
    only(&server);
}

#[test]
fn says_why_it_failed_and_never_tries_again() {
    let (server, backend, cluster) = start();
    let web = look_up(&backend, &cluster, &web(), Action::Restart);
    for (status, message, expected) in [
        (
            "403 Forbidden",
            r#"deployments.apps "web" is forbidden: User "me" cannot patch resource "deployments""#,
            "you are not allowed to restart the deployments in namespace shop",
        ),
        (
            "403 Forbidden",
            r#"admission webhook "rules" denied the request: not on a Friday"#,
            r#"Kubernetes refused it: admission webhook "rules" denied the request: not on a Friday"#,
        ),
        (
            "409 Conflict",
            "Precondition failed: UID in precondition: a, UID in object meta: b",
            "it was deleted, and another one",
        ),
        // kube-rs would repeat these if we let it.
        (
            "429 Too Many Requests",
            "later",
            "Kubernetes refused it: later",
        ),
        (
            "503 Service Unavailable",
            "busy",
            "Kubernetes refused it: busy",
        ),
        (
            "504 Gateway Timeout",
            "too slow",
            "Kubernetes did not answer",
        ),
    ] {
        let before = server.written().len();
        server.refuse_next(status, message);
        let error = send(&backend, web.restart()).expect_err("refused");
        assert!(error.to_string().starts_with(expected), "{error}");
        assert_eq!(server.written().len(), before + 1, "{status}");
    }

    let before = server.written().len();
    server.hang_up_next();
    let result = send(&backend, web.restart());
    assert!(matches!(result, Err(Error::MaybeChanged)), "{result:?}");
    assert_eq!(server.written().len(), before + 1);
}
