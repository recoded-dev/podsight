//! Changes things in a cluster, and makes sure that nothing else does.

mod fake_cluster;
mod support;

use std::time::SystemTime;

use fake_cluster::{FakeCluster, RUNNING, Written};
use podsight_core::{
    Action, Backend, Change, Cluster, Error, ResourceKind, ResourceRef, Result, Review, Subject,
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
        // The same, for a patch.
        (
            "422 Unprocessable Entity",
            r#"Deployment.apps "web" is invalid: metadata.uid: Invalid value: "a": field is immutable"#,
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

const PASSWORD: &str =
    r#""spec":{"replicas":3,"template":{"env":[{"name":"PASSWORD","value":"hunter2"}]}}"#;

fn try_out(backend: &Backend, web: &Subject, text: &str) -> Result<Review> {
    wait(backend.try_out(&web.edit(text)?))
}

#[test]
fn an_edit_is_tried_out_before_it_is_made() {
    let (server, backend, cluster) = start();
    let web = look_up(&backend, &cluster, &web(), Action::Edit);
    let text = web.manifest().yaml(false).to_owned();
    let review = try_out(&backend, &web, &text).expect("valid");
    assert!(!review.changes_something());
    assert_eq!(review.patch(false), "");

    let text = text.replace("replicas: 3", "replicas: 4");
    let review = try_out(&backend, &web, &text).expect("valid");
    assert!(review.changes_something() && !review.has_other_changes());
    let patch = review.patch(false);
    assert!(
        patch.starts_with("--- web.yaml\n+++ web.yaml\n@@ "),
        "{patch}"
    );
    assert!(
        patch.contains("\n-  replicas: 3\n+  replicas: 4\n"),
        "{patch}"
    );
    assert!(server.written().is_empty(), "a trial changes nothing");

    send(&backend, review.change()).expect("changed");
    let Written {
        method,
        path,
        query,
        body,
    } = only(&server);
    assert_eq!((&*method, &*path), ("PUT", WEB));
    assert_eq!(query, "&fieldManager=podsight&fieldValidation=Strict");
    assert!(body.contains(r#""replicas":4"#), "{body}");
    assert!(body.contains(r#""uid":"uid-of-web""#), "{body}");
}

#[test]
fn an_edit_keeps_what_others_did() {
    let (server, backend, cluster) = start();
    let web = look_up(&backend, &cluster, &web(), Action::Edit);
    let text = web
        .manifest()
        .yaml(false)
        .replace("replicas: 3", "replicas: 4");
    let review = try_out(&backend, &web, &text).expect("valid");

    let put = |spec: &str| {
        let spec = format!(r#""spec":{spec},"status":{{"replicas":1}}"#);
        server.put_object("deployments", "shop", "web", r#""web""#, "", &spec);
    };
    // Only its status is new, which happens all the time.
    put(r#"{"replicas":3}"#);
    send(&backend, review.change()).expect("changed");
    assert_eq!(server.written().len(), 1);

    put(r#"{"replicas":3,"paused":true}"#);
    let result = send(&backend, review.change());
    assert!(matches!(result, Err(Error::ChangedMeanwhile)), "{result:?}");
    assert_eq!(server.written().len(), 1, "the user hasn't seen this");
    let review = try_out(&backend, &web, &text).expect("valid");
    assert!(review.has_other_changes());
    send(&backend, review.change()).expect("changed");
    let written = server.written().pop().expect("the second one");
    assert!(
        written.body.contains(r#""paused":true"#) && written.body.contains(r#""replicas":4"#),
        "{written:?}"
    );
}

#[test]
fn an_edit_never_shows_hidden_values() {
    let (server, backend, cluster) = start();
    server.put_object("deployments", "shop", "web", r#""web""#, "", PASSWORD);
    let web = look_up(&backend, &cluster, &web(), Action::Edit);
    assert!(!format!("{web:?}").contains("hunter2"));
    let text = web.manifest().yaml(false).to_owned();
    assert!(!text.contains("hunter2"), "{text}");

    let review = try_out(&backend, &web, &text.replace("replicas: 3", "replicas: 4"));
    let review = review.expect("valid");
    assert!(!review.patch(false).contains("new value"));
    send(&backend, review.change()).expect("changed");
    assert!(only(&server).body.contains("hunter2"), "it kept its value");

    let text = text.replace("••••••••", "swordfish");
    let review = try_out(&backend, &web, &text).expect("valid");
    let patch = review.patch(false);
    assert!(patch.contains("•••••••• (new value)"), "{patch}");
    for hidden in ["hunter2", "swordfish"] {
        assert!(!patch.contains(hidden), "{patch}");
        assert!(review.patch(true).contains(hidden));
    }

    let message = "Invalid value: \"swordfish\": was hunter2\n  Value: \"part of it\"";
    server.refuse_next("422 Unprocessable Entity", &message.replace('\n', "\\n"));
    let error = try_out(&backend, &web, &text).err().expect("refused");
    assert_eq!(
        error.to_string(),
        "Kubernetes refused it: Invalid value: \"••••••••\": was ••••••••"
    );
}

#[test]
fn an_edit_is_only_for_the_one_that_was_there() {
    let (server, backend, cluster) = start();
    let web = look_up(&backend, &cluster, &web(), Action::Edit);
    let text = web
        .manifest()
        .yaml(false)
        .replace("replicas: 3", "replicas: 4");
    let review = try_out(&backend, &web, &text).expect("valid");
    cluster.set_read_only(true);
    let result = send(&backend, review.change());
    assert!(matches!(result, Err(Error::ReadOnly)), "{result:?}");
    let result = try_out(&backend, &web, &text).err();
    assert!(matches!(result, Some(Error::ReadOnly)), "{result:?}");
    cluster.set_read_only(false);

    server.hang_up_next();
    let result = try_out(&backend, &web, &text).err();
    assert!(matches!(result, Some(Error::Unreachable)), "{result:?}");
    server.hang_up_next();
    let result = send(&backend, review.change());
    assert!(matches!(result, Err(Error::MaybeChanged)), "{result:?}");
    assert_eq!(server.written().len(), 1, "it never tries again");

    send(&backend, web.delete()).expect("deleted");
    let result = send(&backend, review.change());
    assert!(matches!(result, Err(Error::Gone)), "{result:?}");
}
