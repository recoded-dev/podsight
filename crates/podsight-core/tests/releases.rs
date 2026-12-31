//! Reads what Helm installed.

mod fake_cluster;
mod support;

use std::time::{Duration, SystemTime};

use fake_cluster::FakeCluster;
use podsight_core::{
    Content, Health, Release, ResourceDetails, ResourceKind, ResourceRef, ResourceRow, Watch,
    WatchState, WatchedList,
};
use support::{connect, wait};

const VALUES: &str = r#""config":{"password":"hunter2"},"manifest":"{apiVersion: v1, kind: Service, metadata: {name: web}}""#;

fn start() -> FakeCluster {
    let server = FakeCluster::start();
    server.add_kind("v1", "secrets", "Secret", true, &[("Name", "string")]);
    server.put_object("secrets", "shop", "login", "", "", r#""data":{}"#);
    server.put_release("shop", "web", 1, "superseded", VALUES);
    server.put_release("shop", "web", 2, "deployed", VALUES);
    server.put_release("blog", "db", 1, "failed", VALUES);
    server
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

fn texts(list: &WatchedList<ResourceRow>) -> Vec<String> {
    let rows = list.items.iter().map(|row| {
        let status = &row.status.as_ref().expect("a status").text;
        let cells = row.cells.iter().take(3);
        let cells: Vec<_> = cells.map(|cell| cell.text(SystemTime::now())).collect();
        let place = (&row.namespace, &row.name);
        format!("{}/{} {status}, {}", place.0, place.1, cells.join(", "))
    });
    rows.collect()
}

fn web() -> ResourceRef {
    ResourceRef::new(ResourceKind::release(), "shop", "web")
}

fn release(list: &WatchedList<ResourceDetails>) -> &Release {
    match list.items.first().and_then(|it| it.content.as_ref()) {
        Some(Content::Release(release)) => release,
        other => panic!("not a release: {other:?}"),
    }
}

#[test]
fn a_cluster_with_secrets_can_have_releases() {
    let (_server, backend, cluster) = connect(start());
    let kinds = wait(backend.discover(&cluster)).expect("kinds");
    let release = kinds.iter().find(|it| it.kind == ResourceKind::release());
    assert!(release.expect("releases").actions.is_empty());
}

#[test]
fn lists_the_newest_revision_of_each_release() {
    let (server, backend, cluster) = connect(start());
    let mut watch = backend.watch_resources(&cluster, &ResourceKind::release(), None);
    let list = wait_until(&mut watch, |list| list.state == WatchState::Live);
    assert_eq!(
        texts(&list),
        [
            "blog/db Failed, db 1.1.0, 2.0, 1",
            "shop/web Deployed, web 1.2.0, 2.0, 2",
        ]
    );
    // The old one is large, and the list doesn't need it.
    let asked = server.requests().join(" ");
    assert!(asked.contains("sh.helm.release.v1.web.v2"));
    assert!(!asked.contains("sh.helm.release.v1.web.v1"));

    server.put_release("shop", "web", 3, "pending-upgrade", VALUES);
    let list = wait_until(&mut watch, |list| texts(list)[1].ends_with('3'));
    assert!(texts(&list)[1].contains("Upgrading"));
    server.put_release("shop", "web", 3, "deployed", VALUES);
    wait_until(&mut watch, |list| texts(list)[1].contains("Deployed"));

    // A rollback that Helm cleans up, and an uninstall.
    server.delete("secrets", "shop", "sh.helm.release.v1.web.v3");
    wait_until(&mut watch, |list| texts(list)[1].ends_with('2'));
    server.delete("secrets", "blog", "sh.helm.release.v1.db.v1");
    wait_until(&mut watch, |list| list.items.len() == 1);
}

#[test]
fn a_namespace_only_has_its_own_releases() {
    let (_server, backend, cluster) = connect(start());
    let mut watch = backend.watch_resources(&cluster, &ResourceKind::release(), Some("blog"));
    let list = wait_until(&mut watch, |list| list.state == WatchState::Live);
    assert_eq!(texts(&list).len(), 1);

    let mut watch = backend.watch_resources(&cluster, &ResourceKind::release(), Some("empty"));
    let list = wait_until(&mut watch, |list| list.state == WatchState::Live);
    assert!(list.items.is_empty());
}

#[test]
fn details_have_the_history_and_explain_a_failure() {
    let (server, backend, cluster) = connect(start());
    let mut watch = backend.watch_resource(&cluster, &web());
    let list = wait_until(&mut watch, |list| list.state == WatchState::Live);
    let statuses = |release: &Release| {
        let revisions = release.revisions.iter();
        let revisions = revisions.map(|it| format!("{} {}, {}", it.number, it.status, it.chart));
        revisions.collect::<Vec<_>>()
    };
    let expected = ["2 Deployed, web 1.2.0", "1 Replaced, web 1.1.0"];
    assert_eq!(statuses(release(&list)), expected);
    assert_eq!(release(&list).resources[0].name, "web");

    let now = SystemTime::now();
    assert!(list.items[0].explanation(None, None, now).is_none());
    server.put_release("shop", "web", 3, "failed", VALUES);
    let list = wait_until(&mut watch, |list| release(list).revisions.len() == 3);
    let explanation = list.items[0].explanation(None, None, now);
    let explanation = explanation.expect("an explanation");
    assert_eq!(explanation.title, "Helm could not finish an upgrade");
    assert_eq!(explanation.cause, "About revision 3.");
    let command = "helm rollback web 2 -n shop";
    assert!(explanation.next_step.contains(command));
}

#[test]
fn an_upgrade_may_take_a_few_minutes() {
    let (server, backend, cluster) = connect(start());
    server.put_release("shop", "web", 3, "pending-upgrade", VALUES);
    let mut watch = backend.watch_resource(&cluster, &web());
    let list = wait_until(&mut watch, |list| list.state == WatchState::Live);
    let row = &list.items[0].row;
    // The fake cluster always says that it was then.
    let started = row.created.expect("a time");
    let after = |minutes: u64| started + Duration::from_secs(minutes * 60);
    assert_eq!(row.health(after(3)), Some(Health::Changing));
    assert_eq!(row.health(after(6)), Some(Health::NeedsAttention));
}

#[test]
fn values_are_hidden_until_the_user_asks() {
    let (server, backend, cluster) = connect(start());
    let mut values = backend.watch_values(&cluster, &web());
    let list = wait_until(&mut values, |list| list.state == WatchState::Live);
    assert!(!list.items[0].yaml(false).contains("hunter2"));
    assert_eq!(list.items[0].yaml(true), "password: hunter2\n");

    let mut manifest = backend.watch_manifest(&cluster, &web());
    let list = wait_until(&mut manifest, |list| list.state == WatchState::Live);
    assert!(list.items[0].yaml(false).contains("kind: Service"));

    server.delete("secrets", "shop", "sh.helm.release.v1.web.v1");
    server.delete("secrets", "shop", "sh.helm.release.v1.web.v2");
    wait_until(&mut values, |list| list.items.is_empty());
}

#[test]
fn says_which_permission_is_missing() {
    let (server, backend, cluster) = connect(start());
    server.forbid("/api/v1/namespaces/shop/secrets");
    let mut watch = backend.watch_resources(&cluster, &ResourceKind::release(), Some("shop"));
    let list = wait_until(&mut watch, |list| list.state != WatchState::Loading);
    let WatchState::Stopped { message } = &list.state else {
        panic!("{:?}", list.state);
    };
    assert_eq!(
        message,
        "you are not allowed to list the Secrets in namespace shop. That is where Helm keeps \
         its releases"
    );
}
