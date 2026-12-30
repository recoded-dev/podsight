//! Lists kinds of resources that PodSight has no code for.

mod fake_cluster;
mod support;

use fake_cluster::FakeCluster;
use podsight_core::{
    Action, ResourceKind, ResourceRef, ResourceRow, Watch, WatchState, WatchedList,
};
use support::{connect, wait};

const PATH: &str = "/apis/example.com/v1/widgets";

fn start() -> FakeCluster {
    let server = FakeCluster::start();
    server.add_kind(
        "example.com/v1",
        "widgets",
        "Widget",
        true,
        &[
            ("Name", "string"),
            ("Size", "integer"),
            ("+Colour", "string"),
            ("Age", "string"),
        ],
    );
    server
}

fn widget() -> ResourceKind {
    ResourceKind::new("example.com", "v1", "widgets", "Widget", true)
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

fn names(list: &WatchedList<ResourceRow>) -> Vec<String> {
    let rows = list.items.iter();
    rows.map(|row| format!("{}/{}", row.namespace, row.name))
        .collect()
}

fn cells(row: &ResourceRow) -> Vec<String> {
    let now = std::time::SystemTime::now();
    row.cells.iter().map(|cell| cell.text(now)).collect()
}

#[test]
fn finds_the_kinds_that_can_be_followed() {
    let (server, backend, cluster) = connect(start());
    server.add_kind("v1", "nodes", "Node", false, &[("Name", "string")]);
    let kinds = wait(backend.discover(&cluster)).expect("kinds");
    let keys: Vec<_> = kinds.iter().map(|it| it.kind.key()).collect();
    // Without the metrics, which can't be followed, and without the second
    // group that has the same events.
    assert_eq!(keys, ["events", "nodes", "pods", "widgets.example.com"]);
    assert_eq!(kinds[3].kind, widget());
    assert!(!kinds[1].kind.is_namespaced);
    assert_eq!(kinds[1].actions, [Action::Edit, Action::Delete]);
    assert_eq!(
        kinds[3].actions,
        [Action::Scale, Action::Edit, Action::Delete]
    );

    // Before version 1.26, Kubernetes has to be asked for each group. One that
    // doesn't answer should not hide the others.
    server.answer_like_old_kubernetes();
    assert_eq!(wait(backend.discover(&cluster)).expect("kinds"), kinds);
    server.forbid("/apis/example.com/v1");
    assert_eq!(wait(backend.discover(&cluster)).expect("kinds"), kinds[..3]);
}

#[test]
fn follows_a_kind_with_the_columns_of_the_server() {
    let (server, backend, cluster) = connect(start());
    server.put("widgets", "shop", "gear", r#""gear",3,"red","5h""#);
    server.put("widgets", "blog", "bolt", r#""bolt",12,"<none>","5h""#);

    let mut watch = backend.watch_resources(&cluster, &widget(), None);
    let list = wait_until(&mut watch, |list| list.state == WatchState::Live);
    assert_eq!(names(&list), ["blog/bolt", "shop/gear"]);
    let bolt = &list.items[0];
    let columns: Vec<_> = bolt
        .columns
        .iter()
        .map(|it| (&*it.name, it.is_extra))
        .collect();
    assert_eq!(columns, [("Size", false), ("Colour", true)]);
    assert_eq!(cells(bolt), ["12", "None"]);
    assert!(bolt.created.is_some());

    server.put("widgets", "shop", "gear", r#""gear",4,"red","5h""#);
    let list = wait_until(&mut watch, |list| cells(&list.items[1])[0] == "4");
    // An event doesn't repeat the columns.
    assert_eq!(list.items[1].columns, bolt.columns);

    server.delete("widgets", "blog", "bolt");
    wait_until(&mut watch, |list| names(list) == ["shop/gear"]);
}

#[test]
fn follows_only_the_chosen_namespace() {
    let (server, backend, cluster) = connect(start());
    server.put("widgets", "shop", "gear", r#""gear",3,"red","5h""#);
    server.put("widgets", "blog", "bolt", r#""bolt",12,"red","5h""#);
    let mut watch = backend.watch_resources(&cluster, &widget(), Some("shop"));
    let list = wait_until(&mut watch, |list| list.state == WatchState::Live);
    assert_eq!(names(&list), ["shop/gear"]);
}

#[test]
fn a_long_list_arrives_in_pages() {
    let (server, backend, cluster) = connect(start());
    server.set_page_size(2);
    for name in ["a", "b", "c", "d", "e"] {
        server.put("widgets", "shop", name, r#""x",1,"red","5h""#);
    }
    let mut watch = backend.watch_resources(&cluster, &widget(), None);
    let list = wait_until(&mut watch, |list| list.state == WatchState::Live);
    assert_eq!(list.items.len(), 5);
}

#[test]
fn a_new_watch_continues_where_the_last_one_ended() {
    let (server, backend, cluster) = connect(start());
    server.put("widgets", "shop", "gear", r#""gear",3,"red","5h""#);
    let mut watch = backend.watch_resources(&cluster, &widget(), None);
    wait_until(&mut watch, |list| list.state == WatchState::Live);
    let started = |count: usize| {
        let watches = || {
            server
                .queries(PATH)
                .iter()
                .filter(|it| it.contains("watch=true"))
                .count()
        };
        while watches() < count {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };

    // Nothing changed for so long that Kubernetes forgot where we were. It
    // tells how far we are in between, so that is no problem.
    started(1);
    server.forget_changes("widgets");
    std::thread::sleep(std::time::Duration::from_millis(100));
    server.end_watches();
    server.put("widgets", "shop", "bolt", r#""bolt",1,"red","5h""#);
    wait_until(&mut watch, |list| list.items.len() == 2);
    started(2);
    let lists = |server: &FakeCluster| {
        let queries = server.queries(PATH);
        queries
            .iter()
            .filter(|it| !it.contains("watch=true"))
            .count()
    };
    assert_eq!(lists(&server), 1);
}

#[test]
fn starts_over_after_a_lost_connection() {
    let (server, backend, cluster) = connect(start());
    server.put("widgets", "shop", "gear", r#""gear",3,"red","5h""#);
    let mut watch = backend.watch_resources(&cluster, &widget(), None);
    wait_until(&mut watch, |list| list.state == WatchState::Live);

    server.stop();
    let list = wait_until(&mut watch, |list| list.state != WatchState::Live);
    assert!(matches!(list.state, WatchState::Reconnecting { .. }));
    assert_eq!(names(&list), ["shop/gear"]);

    server.delete("widgets", "shop", "gear");
    server.put("widgets", "shop", "bolt", r#""bolt",1,"red","5h""#);
    server.forget_changes("widgets");
    server.start_again();
    let list = wait_until(&mut watch, |list| list.state == WatchState::Live);
    assert_eq!(names(&list), ["shop/bolt"]);
}

#[test]
fn says_which_permission_is_missing() {
    let (server, backend, cluster) = connect(start());
    server.forbid(PATH);
    let mut watch = backend.watch_resources(&cluster, &widget(), None);
    let list = wait_until(&mut watch, |list| list.state != WatchState::Loading);
    let message = "you are not allowed to list Widgets in all namespaces. Choose one \
                   namespace instead";
    let message = message.to_owned();
    assert_eq!(list.state, WatchState::Stopped { message });
}

#[test]
fn follows_one_resource_with_its_yaml_and_events() {
    let (server, backend, cluster) = connect(start());
    let put = |cells: &str, ready: &str| {
        let status =
            format!(r#""status":{{"conditions":[{{"type":"Ready","status":"{ready}"}}]}}"#);
        server.put_object(
            "widgets",
            "shop",
            "gear",
            cells,
            r#""labels":{"a":"b"}"#,
            &status,
        );
    };
    put(r#""gear",3,"red","5h""#, "False");
    server.put("widgets", "shop", "bolt", r#""bolt",1,"red","5h""#);
    server.add_event("shop", "bolt", "Moved", "Another one", 1);
    server.add_event("shop", "gear", "Turned", "It turned", 2);
    let gear = ResourceRef::new(widget(), "shop", "gear");

    let mut watch = backend.watch_resource(&cluster, &gear);
    let list = wait_until(&mut watch, |list| list.state == WatchState::Live);
    assert_eq!(list.items.len(), 1);
    let details = &list.items[0];
    assert_eq!(details.uid, "uid-of-gear");
    assert_eq!(cells(&details.row), ["3", "red"]);
    assert_eq!(details.labels, [("a".to_owned(), "b".to_owned())]);
    assert_eq!(details.conditions[0].is_true, Some(false));

    let mut manifests = backend.watch_manifest(&cluster, &gear);
    let list = wait_until(&mut manifests, |list| !list.items.is_empty());
    let yaml = list.items[0].yaml(false);
    assert!(
        yaml.starts_with("apiVersion: example.com/v1\nkind: Widget\n"),
        "{yaml}"
    );

    let mut events = backend.watch_events(&cluster, &gear, &details.uid);
    let list = wait_until(&mut events, |list| !list.items.is_empty());
    assert_eq!(list.items[0].reason, "Turned");

    put(r#""gear",4,"red","5h""#, "True");
    let list = wait_until(&mut watch, |list| cells(&list.items[0].row)[0] == "4");
    assert_eq!(list.items[0].conditions[0].is_true, Some(true));
    server.delete("widgets", "shop", "gear");
    wait_until(&mut watch, |list| list.items.is_empty());
}

#[test]
fn events_of_a_node_are_found_by_its_name() {
    let (server, backend, cluster) = connect(start());
    server.add_event_about("default", "worker", "Rebooted", "It restarted", 1);
    let kind = ResourceKind::new("", "v1", "nodes", "Node", false);
    let node = ResourceRef::new(kind, "", "worker");
    let mut events = backend.watch_events(&cluster, &node, "some-uid");
    let list = wait_until(&mut events, |list| !list.items.is_empty());
    assert_eq!(list.items[0].reason, "Rebooted");
}
