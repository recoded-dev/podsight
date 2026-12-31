//! A small API server with fake pods, for tests. It answers the requests that
//! PodSight makes and can be changed, stopped and restarted during a test.
//!
//! `podsight`'s UI tests use this file too, so it needs nothing but std.
#![allow(dead_code, reason = "not every test file uses everything")]

mod websocket;

use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::Duration,
};

pub const RUNNING: &str = r#"{"phase":"Running","conditions":[{"type":"Ready","status":"True"}],"containerStatuses":[{"name":"app","image":"","imageID":"","ready":true,"restartCount":0,"state":{"running":{}}}]}"#;
pub const CRASHING: &str = r#"{"phase":"Running","containerStatuses":[{"name":"app","image":"","imageID":"","ready":false,"restartCount":14,"state":{"waiting":{"reason":"CrashLoopBackOff"}},"lastState":{"terminated":{"exitCode":1,"reason":"Error"}}}]}"#;

/// The one container of every pod.
pub const APP: &str = r#""containers":[{"name":"app","image":"shop/app:2"}]"#;

/// Not assigned to a node, and waiting for one since long ago.
pub const PENDING: &str = r#"{"phase":"Pending"}"#;

/// The kinds with a number of replicas.
const SCALABLE: [&str; 2] = ["deployments", "widgets"];

pub struct FakeCluster {
    pub url: String,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    /// Kubernetes calls this the resource version. Goes up with each change.
    version: u64,
    pods: BTreeMap<(String, String), String>,
    namespaces: BTreeMap<String, String>,
    /// By namespace, and the pod they are about.
    events: Vec<(String, String, String)>,
    /// By namespace and pod. Without it, the cluster doesn't measure.
    usage: Option<BTreeMap<(String, String), String>>,
    /// By namespace and pod.
    logs: BTreeMap<(String, String), Log>,
    /// How many lines all logs have. Each is written a tenth of a second after
    /// the one before it.
    lines: usize,
    /// The ports on which nothing listens, by namespace and pod.
    closed_ports: BTreeSet<(String, String, u16)>,
    changes: Vec<Change>,
    /// Goes up when the server restarts, which ends all open watches.
    generation: u64,
    is_down: bool,
    forbidden: Vec<String>,
    requests: Vec<String>,
    /// The part after the path of each request.
    queries: Vec<String>,
    kinds: Vec<Resources>,
    changed_by_client: Vec<Written>,
    /// How to answer the next request to change something.
    refusal: Option<Refusal>,
    /// Knows only the way to find kinds from before Kubernetes 1.26.
    is_old: bool,
    /// How many rows a page of a table has at most.
    page_size: Option<usize>,
    /// Watches can't start from before this version anymore.
    oldest: u64,
}

/// A request to change something.
#[derive(Clone, Debug)]
pub struct Written {
    pub method: String,
    pub path: String,
    pub query: String,
    pub body: String,
}

enum Refusal {
    /// Such as `409 Conflict`, with a message.
    Status(&'static str, String),
    /// The change is made, but the connection breaks before the answer.
    Silence,
}

/// All resources of a kind that has nothing to do with pods.
struct Resources {
    group: String,
    version: String,
    plural: String,
    name: String,
    is_namespaced: bool,
    /// What a table says about its columns.
    columns: String,
    /// By namespace and name.
    objects: BTreeMap<(String, String), Object>,
}

#[derive(Clone)]
struct Object {
    /// What a table shows.
    cells: String,
    metadata: String,
    full: String,
}

/// How a client wants to get its answer.
#[derive(Clone, Copy, PartialEq)]
enum Form {
    Objects,
    /// With only the metadata of each object.
    Table,
    TableWithObjects,
}

impl Object {
    fn row(&self, form: Form) -> String {
        let object = if form == Form::Table {
            &self.metadata
        } else {
            &self.full
        };
        format!(r#"{{"cells":[{}],"object":{object}}}"#, self.cells)
    }
}

#[derive(Default)]
struct Log {
    /// Each starts with the time.
    lines: Vec<String>,
    /// Those from before the container started again.
    previous: Vec<String>,
    /// The container stopped, so nobody can follow its log anymore.
    is_closed: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Pod,
    Namespace,
    Event,
    /// The place in `State::kinds`.
    Other(usize),
}

#[derive(Clone)]
struct Change {
    kind: Kind,
    version: u64,
    namespace: String,
    /// What a field selector can ask for.
    selected_by: String,
    event: &'static str,
    object: Object,
}

impl Change {
    fn event(&self, form: Form) -> String {
        let Self { event, object, .. } = self;
        let object = match form {
            Form::Objects => object.full.clone(),
            // Only the first event of a real cluster describes the columns.
            _ => {
                let is_bookmark = *event == "BOOKMARK";
                let version = is_bookmark.then(|| self.version.to_string());
                table(&version.unwrap_or_default(), "null", &object.row(form))
            }
        };
        format!(r#"{{"type":"{event}","object":{object}}}"#)
    }
}

impl FakeCluster {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let shared = Arc::<Shared>::default();
        let server = shared.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let server = server.clone();
                // Errors only mean that the client hung up.
                std::thread::spawn(move || server.answer(stream).ok());
            }
        });
        Self { url, shared }
    }

    /// Also creates the namespace if it is new.
    pub fn put_pod(&self, namespace: &str, name: &str, status: &str) {
        self.shared
            .change(|state| state.put(namespace, name, APP, status));
    }

    /// `spec` is what goes between its braces.
    pub fn put_pod_with_spec(&self, namespace: &str, name: &str, spec: &str, status: &str) {
        self.shared
            .change(|state| state.put(namespace, name, spec, status));
    }

    /// `labels` looks like `"app":"web"`.
    pub fn put_pod_with_labels(&self, namespace: &str, name: &str, labels: &str, status: &str) {
        let metadata = format!(r#""labels":{{{labels}}},"#);
        self.put_pod_with_metadata(namespace, name, &metadata, APP, status);
    }

    /// `metadata` is more fields, with a comma after each.
    pub fn put_pod_with_metadata(
        &self,
        namespace: &str,
        name: &str,
        metadata: &str,
        spec: &str,
        status: &str,
    ) {
        self.shared
            .change(|state| state.put_pod(namespace, name, metadata, spec, status));
    }

    /// Adds a kind of resource, such as `apps/v1`, `deployments` and
    /// `Deployment`. Each column has a name and a type. A `+` before the name
    /// means that `kubectl` only shows it with `-o wide`.
    pub fn add_kind(
        &self,
        api_version: &str,
        plural: &str,
        name: &str,
        is_namespaced: bool,
        columns: &[(&str, &str)],
    ) {
        let (group, version) = api_version.split_once('/').unwrap_or(("", api_version));
        let columns = columns.iter().map(|(name, kind)| {
            let priority = u8::from(name.starts_with('+'));
            let name = name.trim_start_matches('+');
            format!(
                r#"{{"name":"{name}","type":"{kind}","format":"","description":"","priority":{priority}}}"#
            )
        });
        let kind = Resources {
            group: group.to_owned(),
            version: version.to_owned(),
            plural: plural.to_owned(),
            name: name.to_owned(),
            is_namespaced,
            columns: columns.collect::<Vec<_>>().join(","),
            objects: BTreeMap::new(),
        };
        self.shared.change(|state| state.kinds.push(kind));
    }

    /// Creates or changes a resource of a kind from `add_kind`. `cells` is what
    /// goes between the brackets, such as `"web",3`.
    pub fn put(&self, plural: &str, namespace: &str, name: &str, cells: &str) {
        self.put_object(plural, namespace, name, cells, "", "");
    }

    /// `metadata` and `rest` are more fields of the object, such as
    /// `"spec":{}`.
    pub fn put_object(
        &self,
        plural: &str,
        namespace: &str,
        name: &str,
        cells: &str,
        metadata: &str,
        rest: &str,
    ) {
        self.shared.change(|state| {
            let place = state.place_of(plural);
            let version = state.version + 1;
            let of = if namespace.is_empty() {
                String::new()
            } else {
                format!(r#""namespace":"{namespace}","#)
            };
            let more = |fields: &str| match fields {
                "" => String::new(),
                fields => format!(",{fields}"),
            };
            let metadata = format!(
                r#""metadata":{{"name":"{name}",{of}"uid":"uid-of-{name}","resourceVersion":"{version}","creationTimestamp":"2026-01-01T00:00:00Z"{}}}"#,
                more(metadata)
            );
            let object = Object {
                cells: cells.to_owned(),
                full: format!("{{{metadata}{}}}", more(rest)),
                metadata: format!(
                    r#"{{"kind":"PartialObjectMetadata","apiVersion":"meta.k8s.io/v1",{metadata}}}"#
                ),
            };
            let key = (namespace.to_owned(), name.to_owned());
            let objects = &mut state.kinds[place].objects;
            let is_new = objects.insert(key, object.clone()).is_none();
            let event = if is_new { "ADDED" } else { "MODIFIED" };
            state.record_object(Kind::Other(place), event, namespace, name, object);
        });
    }

    /// Stores a revision of a release the way Helm does. Needs `secrets` from
    /// `add_kind`. `more` are more fields, such as `"config":{}`.
    pub fn put_release(
        &self,
        namespace: &str,
        name: &str,
        revision: u32,
        status: &str,
        more: &str,
    ) {
        let release = format!(
            r#"{{"info":{{"status":"{status}","first_deployed":"2026-01-01T00:00:00Z","last_deployed":"2026-01-01T00:00:00Z","description":"about revision {revision}"}},"chart":{{"metadata":{{"name":"{name}","version":"1.{revision}.0","appVersion":"2.0"}}}},{more}}}"#
        );
        // Helm encodes it, and Kubernetes does that again.
        let once = websocket::base64(release.as_bytes());
        let twice = websocket::base64(once.as_bytes());
        let labels = format!(
            r#""labels":{{"owner":"helm","name":"{name}","status":"{status}","version":"{revision}"}}"#
        );
        let secret = format!("sh.helm.release.v1.{name}.v{revision}");
        let data = format!(r#""data":{{"release":"{twice}"}}"#);
        self.put_object("secrets", namespace, &secret, "", &labels, &data);
    }

    pub fn delete(&self, plural: &str, namespace: &str, name: &str) {
        self.shared.change(|state| {
            let place = state.place_of(plural);
            let key = (namespace.to_owned(), name.to_owned());
            if let Some(object) = state.kinds[place].objects.remove(&key) {
                state.record_object(Kind::Other(place), "DELETED", namespace, name, object);
            }
        });
    }

    /// Tells everyone who watches this kind how far they are, and then forgets
    /// everything from before.
    pub fn forget_changes(&self, plural: &str) {
        self.shared.change(|state| {
            let place = state.place_of(plural);
            let nothing = r#"{"metadata":{}}"#;
            state.record(Kind::Other(place), "BOOKMARK", "", "", nothing);
            state.oldest = state.version;
        });
    }

    /// Ends all open watches, as Kubernetes does after a while.
    pub fn end_watches(&self) {
        self.shared.change(|state| state.generation += 1);
    }

    pub fn answer_like_old_kubernetes(&self) {
        self.shared.change(|state| state.is_old = true);
    }

    pub fn set_page_size(&self, rows: usize) {
        self.shared.change(|state| state.page_size = Some(rows));
    }

    pub fn delete_pod(&self, namespace: &str, name: &str) {
        self.shared.change(|state| {
            let key = (namespace.to_owned(), name.to_owned());
            if let Some(pod) = state.pods.remove(&key) {
                state.record(Kind::Pod, "DELETED", namespace, name, &pod);
            }
        });
    }

    /// Something that happened to a pod on New Year's Day at noon and this many
    /// seconds.
    pub fn add_event(&self, namespace: &str, pod: &str, reason: &str, message: &str, seconds: u8) {
        self.add_event_about(
            namespace,
            &format!("uid-of-{pod}"),
            reason,
            message,
            seconds,
        );
    }

    /// `uid` is the name for something that is not in a namespace.
    pub fn add_event_about(
        &self,
        namespace: &str,
        uid: &str,
        reason: &str,
        message: &str,
        seconds: u8,
    ) {
        self.shared.change(|state| {
            let version = state.version + 1;
            let event = format!(
                r#"{{"apiVersion":"v1","kind":"Event","metadata":{{"name":"event-{version}","namespace":"{namespace}","resourceVersion":"{version}"}},"involvedObject":{{"kind":"Pod","uid":"{uid}"}},"type":"Warning","reason":"{reason}","message":"{message}","count":{seconds},"lastTimestamp":"2026-01-01T12:00:{seconds:02}Z"}}"#
            );
            state.record(Kind::Event, "ADDED", namespace, uid, &event);
            state.events.push((namespace.to_owned(), uid.to_owned(), event));
        });
    }

    /// Says what the container `app` uses, such as `250m` and `64Mi`. Before the
    /// first time, the cluster has no metrics API.
    pub fn set_usage(&self, namespace: &str, pod: &str, cpu: &str, memory: &str) {
        self.shared.change(|state| {
            let usage = format!(
                r#"{{"metadata":{{"name":"{pod}","namespace":"{namespace}"}},"timestamp":"2026-01-01T12:00:00Z","window":"15s","containers":[{{"name":"app","usage":{{"cpu":"{cpu}","memory":"{memory}"}}}}]}}"#
            );
            let key = (namespace.to_owned(), pod.to_owned());
            state.usage.get_or_insert_default().insert(key, usage);
        });
    }

    /// Lets the container `app` write a line. Use `pod/name` for another one.
    /// It starts again if it had stopped.
    pub fn write_log(&self, namespace: &str, pod: &str, line: &str) {
        self.shared.change(|state| state.lines += 1);
        self.write_line(namespace, pod, line, 5);
    }

    /// Writes a line that Kubernetes gives an earlier time than the one before.
    /// This happens when a program writes to its normal and its error output.
    pub fn write_log_behind(&self, namespace: &str, pod: &str, line: &str) {
        self.write_line(namespace, pod, line, 0);
    }

    fn write_line(&self, namespace: &str, pod: &str, line: &str, hundredths: u8) {
        self.shared.change(|state| {
            let tenths = state.lines - 1;
            let time = format!(
                "2026-01-01T12:{:02}:{:02}.{}{hundredths}0000000Z",
                tenths / 600,
                tenths / 10 % 60,
                tenths % 10
            );
            let log = state.log(namespace, pod);
            log.is_closed = false;
            log.lines.push(format!("{time} {line}"));
        });
    }

    /// Starts a new log, as when the container starts again.
    pub fn restart_log(&self, namespace: &str, pod: &str) {
        self.shared.change(|state| {
            let log = state.log(namespace, pod);
            log.previous = std::mem::take(&mut log.lines);
            log.is_closed = false;
        });
    }

    /// From now on, nothing listens on this port of a pod.
    pub fn close_port(&self, namespace: &str, pod: &str, port: u16) {
        self.shared.change(|state| {
            let port = (namespace.to_owned(), pod.to_owned(), port);
            state.closed_ports.insert(port);
        });
    }

    /// Ends the log, as when the container stops.
    pub fn close_log(&self, namespace: &str, pod: &str) {
        self.shared
            .change(|state| state.log(namespace, pod).is_closed = true);
    }

    /// Breaks all connections and refuses new ones.
    pub fn stop(&self) {
        self.shared.change(|state| {
            state.is_down = true;
            state.generation += 1;
        });
    }

    pub fn start_again(&self) {
        self.shared.change(|state| state.is_down = false);
    }

    /// Refuses requests for a path, such as `/api/v1/pods`.
    pub fn forbid(&self, path: &str) {
        self.shared
            .change(|state| state.forbidden.push(path.to_owned()));
    }

    pub fn allow_all(&self) {
        self.shared.change(|state| state.forbidden.clear());
    }

    /// Everything that a client tried to change, except for trial runs.
    pub fn written(&self) -> Vec<Written> {
        let written = self.shared.lock().changed_by_client.clone();
        let is_real = |it: &Written| !it.query.contains("dryRun=All");
        written.into_iter().filter(is_real).collect()
    }

    /// Answers the next request to change something with an error, such as
    /// `409 Conflict`.
    pub fn refuse_next(&self, status: &'static str, message: &str) {
        let refusal = Refusal::Status(status, message.to_owned());
        self.shared.change(|state| state.refusal = Some(refusal));
    }

    /// Breaks the connection of the next request to change something.
    pub fn hang_up_next(&self) {
        self.shared
            .change(|state| state.refusal = Some(Refusal::Silence));
    }

    /// The paths requested so far, without their query.
    pub fn requests(&self) -> Vec<String> {
        self.shared.lock().requests.clone()
    }

    /// What the requests for a path asked for, such as `limit=500`.
    pub fn queries(&self, path: &str) -> Vec<String> {
        let state = self.shared.lock();
        let requests = state.requests.iter().zip(&state.queries);
        let requests = requests.filter(|(requested, _)| *requested == path);
        requests.map(|(_, query)| query.clone()).collect()
    }

    /// Waits until this many requests have arrived.
    pub fn wait_for_requests(&self, count: usize) {
        let limit = Duration::from_secs(20);
        let state = self.shared.lock();
        let (_state, result) = self
            .shared
            .changed
            .wait_timeout_while(state, limit, |state| state.requests.len() < count)
            .expect("no test thread panicked");
        assert!(!result.timed_out(), "fewer than {count} requests arrived");
    }
}

/// A kind, and the namespace and name of one resource.
type Place = (Kind, (String, String));

fn version_in(object: &str) -> &str {
    let version = object.split_once(r#""resourceVersion":""#);
    version.map_or("", |(_, rest)| rest.split('"').next().unwrap_or_default())
}

fn failure(status: &'static str, message: &str) -> (&'static str, String) {
    let code = &status[..3];
    let message = message.replace('"', "\\\"");
    let body = format!(
        r#"{{"kind":"Status","apiVersion":"v1","status":"Failure","message":"{message}","reason":"","code":{code}}}"#
    );
    (status, body)
}

/// Without columns, it is part of a watch.
fn table(version: &str, columns: &str, rows: &str) -> String {
    format!(
        r#"{{"kind":"Table","apiVersion":"meta.k8s.io/v1","metadata":{{"resourceVersion":"{version}"}},"columnDefinitions":{columns},"rows":[{rows}]}}"#
    )
}

impl State {
    fn place_of(&self, plural: &str) -> usize {
        let place = self.kinds.iter().position(|kind| kind.plural == plural);
        place.expect("call `add_kind` first")
    }

    /// The kind that a path is about, and the namespace if it is limited to one.
    fn find_kind<'a>(&self, path: &'a str) -> Option<(usize, Option<&'a str>)> {
        self.kinds.iter().enumerate().find_map(|(place, kind)| {
            let Resources {
                group,
                version,
                plural,
                ..
            } = kind;
            let start = if group.is_empty() {
                format!("/api/{version}/")
            } else {
                format!("/apis/{group}/{version}/")
            };
            let rest = path.strip_prefix(&start)?;
            if rest == plural {
                return Some((place, None));
            }
            let (namespace, rest) = rest.strip_prefix("namespaces/")?.split_once('/')?;
            (rest == plural).then_some((place, Some(namespace)))
        })
    }

    /// The one object that a path is about, and the part of it, such as `scale`.
    fn find_one<'a>(&self, path: &'a str) -> Option<(Place, &'a str)> {
        let (path, part) = match path.strip_suffix("/scale") {
            Some(path) => (path, "scale"),
            None => (path, ""),
        };
        let (list, name) = path.rsplit_once('/')?;
        let (kind, namespace) = match self.find_kind(list) {
            Some((place, namespace)) => (Kind::Other(place), namespace),
            None => {
                let namespace = list.strip_prefix("/api/v1/namespaces/")?;
                (Kind::Pod, Some(namespace.strip_suffix("/pods")?))
            }
        };
        let key = (namespace.unwrap_or_default().to_owned(), name.to_owned());
        let is_there = match kind {
            Kind::Other(place) => self.kinds[place].objects.contains_key(&key),
            _ => self.pods.contains_key(&key),
        };
        is_there.then_some(((kind, key), part))
    }

    fn text_of(&self, (kind, key): &Place) -> String {
        match kind {
            Kind::Other(place) => self.kinds[*place].objects[key].full.clone(),
            _ => self.pods[key].clone(),
        }
    }

    /// Does what a real cluster would, as far as the tests need it.
    fn write(&mut self, request: &Written) -> (&'static str, String) {
        let Some((place, _)) = self.find_one(&request.path) else {
            return failure("404 Not Found", "not found");
        };
        let is_trial = request.query.contains("dryRun=All");
        let (kind, (namespace, name)) = place.clone();
        match &*request.method {
            "DELETE" if !is_trial => {
                let pod = self.pods.remove(&place.1);
                if let (Kind::Pod, Some(pod)) = (kind, pod) {
                    self.record(kind, "DELETED", &namespace, &name, &pod);
                } else if let Kind::Other(at) = kind
                    && let Some(object) = self.kinds[at].objects.remove(&place.1)
                {
                    self.record_object(kind, "DELETED", &namespace, &name, object);
                }
                (
                    "200 OK",
                    r#"{"kind":"Status","status":"Success"}"#.to_owned(),
                )
            }
            "PUT" => {
                let (body, now) = (&request.body, self.text_of(&place));
                if version_in(body) != version_in(&now) {
                    return failure("409 Conflict", "the object has been modified");
                }
                if is_trial {
                    return ("200 OK", body.clone());
                }
                let new = format!(r#""resourceVersion":"{}""#, self.version + 1);
                let old = format!(r#""resourceVersion":"{}""#, version_in(body));
                let body = body.replacen(&old, &new, 1);
                if let Kind::Other(at) = kind {
                    let object = self.kinds[at].objects.get_mut(&place.1);
                    let object = object.expect("it was found");
                    object.full.clone_from(&body);
                    let object = object.clone();
                    self.record_object(kind, "MODIFIED", &namespace, &name, object);
                } else {
                    self.pods.insert(place.1, body.clone());
                    self.record(kind, "MODIFIED", &namespace, &name, &body);
                }
                ("200 OK", body)
            }
            _ => ("200 OK", self.text_of(&place)),
        }
    }

    fn answer_table(
        &self,
        place: usize,
        query: &str,
        form: Form,
        is_included: impl Fn(&Object, &str, &str) -> bool,
    ) -> String {
        let kind = &self.kinds[place];
        let start = query
            .split('&')
            .find_map(|pair| pair.strip_prefix("continue=")?.parse().ok())
            .unwrap_or(0);
        let rows = kind.objects.iter();
        let rows = rows.filter(|((of, name), object)| is_included(object, of, name));
        let rows: Vec<_> = rows.map(|(_, object)| object.row(form)).collect();
        let end = rows.len().min(start + self.page_size.unwrap_or(rows.len()));
        let version = if end < rows.len() {
            format!(r#"{}","continue":"{end}"#, self.version)
        } else {
            self.version.to_string()
        };
        let columns = format!("[{}]", kind.columns);
        table(&version, &columns, &rows[start..end].join(","))
    }

    /// Which kinds there are, if a path asks for that.
    fn answer_discovery(&self, path: &str) -> Option<String> {
        const ALL: &str = r#"["get","list","watch","update","patch","delete"]"#;
        let mut kinds = vec![
            ("", "v1", "pods", "Pod", true, ALL),
            ("", "v1", "events", "Event", true, ALL),
            ("events.k8s.io", "v1", "events", "Event", true, ALL),
            (
                "metrics.k8s.io",
                "v1beta1",
                "pods",
                "PodMetrics",
                true,
                r#"["get","list"]"#,
            ),
        ];
        kinds.extend(self.kinds.iter().map(|kind| {
            let is_namespaced = kind.is_namespaced;
            (
                &*kind.group,
                &*kind.version,
                &*kind.plural,
                &*kind.name,
                is_namespaced,
                ALL,
            )
        }));
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        for kind in kinds {
            groups.entry((kind.0, kind.1)).or_default().push(kind);
        }
        let is_core = path == "/api";
        if (is_core || path == "/apis") && !self.is_old {
            let groups = groups
                .iter()
                .filter(|((group, _), _)| group.is_empty() == is_core)
                .map(|((group, version), kinds)| {
                    let kinds = kinds.iter().map(|(_, _, plural, name, is_namespaced, verbs)| {
                        let scope = if *is_namespaced { "Namespaced" } else { "Cluster" };
                        let parts = if SCALABLE.contains(plural) {
                            r#"{"subresource":"scale","verbs":["get","patch","update"]}"#
                        } else {
                            ""
                        };
                        format!(
                            r#"{{"resource":"{plural}","responseKind":{{"group":"{group}","version":"{version}","kind":"{name}"}},"scope":"{scope}","verbs":{verbs},"subresources":[{parts}]}}"#
                        )
                    });
                    format!(
                        r#"{{"metadata":{{"name":"{group}"}},"versions":[{{"version":"{version}","resources":[{}]}}]}}"#,
                        kinds.collect::<Vec<_>>().join(",")
                    )
                });
            return Some(format!(
                r#"{{"kind":"APIGroupDiscoveryList","apiVersion":"apidiscovery.k8s.io/v2","metadata":{{}},"items":[{}]}}"#,
                groups.collect::<Vec<_>>().join(",")
            ));
        }
        if is_core {
            let answer =
                r#"{"kind":"APIVersions","versions":["v1"],"serverAddressByClientCIDRs":[]}"#;
            return Some(answer.to_owned());
        }
        if path == "/apis" {
            let groups = groups.keys().filter(|(group, _)| !group.is_empty());
            let groups = groups.map(|(group, version)| {
                let version =
                    format!(r#"{{"groupVersion":"{group}/{version}","version":"{version}"}}"#);
                format!(
                    r#"{{"name":"{group}","versions":[{version}],"preferredVersion":{version}}}"#
                )
            });
            return Some(format!(
                r#"{{"kind":"APIGroupList","apiVersion":"v1","groups":[{}]}}"#,
                groups.collect::<Vec<_>>().join(",")
            ));
        }
        let api_version = path
            .strip_prefix("/apis/")
            .or_else(|| path.strip_prefix("/api/"))?;
        let (group, version) = api_version.split_once('/').unwrap_or(("", api_version));
        let kinds = groups.get(&(group, version))?;
        let kinds = kinds.iter().map(|(_, _, plural, name, is_namespaced, verbs)| {
            let scale = if SCALABLE.contains(plural) {
                format!(
                    r#",{{"name":"{plural}/scale","singularName":"","namespaced":{is_namespaced},"group":"autoscaling","version":"v1","kind":"Scale","verbs":["get","patch","update"]}}"#
                )
            } else {
                String::new()
            };
            format!(
                r#"{{"name":"{plural}","singularName":"","namespaced":{is_namespaced},"kind":"{name}","verbs":{verbs}}}{scale}"#
            )
        });
        Some(format!(
            r#"{{"kind":"APIResourceList","apiVersion":"v1","groupVersion":"{api_version}","resources":[{}]}}"#,
            kinds.collect::<Vec<_>>().join(",")
        ))
    }

    /// `rest` is `pods`, `namespaces/shop/pods` or `namespaces/shop/pods/web`.
    fn answer_usage(&self, rest: &str) -> (&'static str, String) {
        let Some(usage) = &self.usage else {
            return ("404 Not Found", "404 page not found".to_owned());
        };
        let parts: Vec<_> = rest.split('/').collect();
        let (namespace, pod) = match parts[..] {
            [_, namespace, _, pod] => (Some(namespace), Some(pod)),
            [_, namespace, _] => (Some(namespace), None),
            _ => (None, None),
        };
        let found = usage.iter().filter(|((in_namespace, name), _)| {
            namespace.is_none_or(|namespace| namespace == in_namespace)
                && pod.is_none_or(|pod| pod == name)
        });
        let found: Vec<_> = found.map(|(_, usage)| usage.clone()).collect();
        match (pod, found.first()) {
            (Some(_), Some(usage)) => ("200 OK", usage.clone()),
            (Some(pod), None) => (
                "404 Not Found",
                format!(
                    r#"{{"kind":"Status","apiVersion":"v1","status":"Failure","message":"podmetrics.metrics.k8s.io \"{pod}\" not found","reason":"NotFound","code":404}}"#
                ),
            ),
            (None, _) => (
                "200 OK",
                format!(
                    r#"{{"kind":"PodMetricsList","apiVersion":"metrics.k8s.io/v1beta1","metadata":{{}},"items":[{}]}}"#,
                    found.join(",")
                ),
            ),
        }
    }

    fn log(&mut self, namespace: &str, pod: &str) -> &mut Log {
        let key = (namespace.to_owned(), pod.to_owned());
        self.logs.entry(key).or_default()
    }

    fn put(&mut self, namespace: &str, name: &str, spec: &str, status: &str) {
        self.put_pod(namespace, name, "", spec, status);
    }

    fn put_pod(&mut self, namespace: &str, name: &str, labels: &str, spec: &str, status: &str) {
        if !self.namespaces.contains_key(namespace) {
            let version = self.version + 1;
            let object = format!(
                r#"{{"apiVersion":"v1","kind":"Namespace","metadata":{{"name":"{namespace}","resourceVersion":"{version}"}}}}"#
            );
            self.record(Kind::Namespace, "ADDED", namespace, namespace, &object);
            self.namespaces.insert(namespace.to_owned(), object);
        }
        let version = self.version + 1;
        let node = if status == PENDING {
            ""
        } else {
            r#""nodeName":"worker","#
        };
        let pod = format!(
            r#"{{"apiVersion":"v1","kind":"Pod","metadata":{{{labels}"name":"{name}","namespace":"{namespace}","uid":"uid-of-{name}","resourceVersion":"{version}","creationTimestamp":"2026-01-01T00:00:00Z"}},"spec":{{{node}{spec}}},"status":{status}}}"#
        );
        let key = (namespace.to_owned(), name.to_owned());
        let is_new = self.pods.insert(key, pod.clone()).is_none();
        let event = if is_new { "ADDED" } else { "MODIFIED" };
        self.record(Kind::Pod, event, namespace, name, &pod);
    }

    fn record(
        &mut self,
        kind: Kind,
        event: &'static str,
        namespace: &str,
        selected_by: &str,
        object: &str,
    ) {
        let object = Object {
            cells: String::new(),
            metadata: object.to_owned(),
            full: object.to_owned(),
        };
        self.record_object(kind, event, namespace, selected_by, object);
    }

    fn record_object(
        &mut self,
        kind: Kind,
        event: &'static str,
        namespace: &str,
        selected_by: &str,
        object: Object,
    ) {
        self.version += 1;
        self.changes.push(Change {
            kind,
            version: self.version,
            namespace: namespace.to_owned(),
            selected_by: selected_by.to_owned(),
            event,
            object,
        });
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("no test thread panicked")
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.lock());
        self.changed.notify_all();
    }

    fn answer(&self, mut stream: TcpStream) -> std::io::Result<()> {
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut lines = reader.by_ref().lines();
        let request = lines.next().transpose()?.unwrap_or_default();
        let mut wants_table = false;
        let mut length = 0;
        let mut key = String::new();
        while let Some(line) = lines.next().transpose()?.filter(|line| !line.is_empty()) {
            wants_table |= line.contains("as=Table");
            if let Some(("content-length", value)) = line.to_lowercase().split_once(": ") {
                length = value.parse().expect("a length");
            }
            // This one is not the same in lowercase.
            if let Some((name, value)) = line.split_once(": ")
                && name.eq_ignore_ascii_case("sec-websocket-key")
            {
                value.clone_into(&mut key);
            }
        }
        let mut words = request.split(' ');
        let method = words.next().unwrap_or_default();
        let target = words.next().unwrap_or_default();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let mut body = vec![0; length];
        reader.read_exact(&mut body)?;

        let mut state = self.lock();
        if state.is_down {
            return Ok(());
        }
        state.requests.push(path.to_owned());
        state.queries.push(query.to_owned());
        self.changed.notify_all();
        if state.forbidden.iter().any(|forbidden| forbidden == path) {
            drop(state);
            let body = r#"{"kind":"Status","apiVersion":"v1","status":"Failure","message":"pods is forbidden: User \"fake-user\"","reason":"Forbidden","code":403}"#;
            return respond(&mut stream, "403 Forbidden", body);
        }
        if !matches!(method, "GET" | "") {
            let written = Written {
                method: method.to_owned(),
                path: path.to_owned(),
                query: query.to_owned(),
                body: String::from_utf8(body).expect("text"),
            };
            state.changed_by_client.push(written.clone());
            let refusal = state.refusal.take();
            let (status, answer) = match &refusal {
                Some(Refusal::Status(status, message)) => failure(status, message),
                _ => state.write(&written),
            };
            drop(state);
            self.changed.notify_all();
            return match refusal {
                Some(Refusal::Silence) => Ok(()),
                _ => respond(&mut stream, status, &answer),
            };
        }
        if let Some((place, part)) = state.find_one(path) {
            let mut text = state.text_of(&place);
            drop(state);
            if part == "scale" {
                let replicas = text.split_once(r#""replicas":"#).map_or("0", |(_, rest)| {
                    let end = rest.find(|it: char| !it.is_ascii_digit());
                    &rest[..end.unwrap_or(rest.len())]
                });
                text = format!(r#"{{"kind":"Scale","spec":{{"replicas":{replicas}}}}}"#);
            }
            return respond(&mut stream, "200 OK", &text);
        }
        let (namespace, resource) = path
            .strip_prefix("/api/v1/namespaces/")
            .and_then(|rest| rest.split_once('/'))
            .unzip();
        if path == "/version" {
            drop(state);
            let body = r#"{"major":"1","minor":"37","gitVersion":"v1.37.0-fake","gitCommit":"","gitTreeState":"","buildDate":"","goVersion":"","compiler":"","platform":""}"#;
            return respond(&mut stream, "200 OK", body);
        }
        if let Some(rest) = path.strip_prefix("/apis/metrics.k8s.io/v1beta1/") {
            let (status, body) = state.answer_usage(rest);
            drop(state);
            return respond(&mut stream, status, &body);
        }
        let log_of = resource
            .and_then(|resource| resource.strip_prefix("pods/"))
            .and_then(|rest| rest.strip_suffix("/log"));
        if let (Some(namespace), Some(pod)) = (namespace, log_of) {
            return self.answer_log(state, stream, namespace, pod, query);
        }
        let port_of = resource
            .and_then(|resource| resource.strip_prefix("pods/"))
            .and_then(|rest| rest.strip_suffix("/portforward"));
        if let (Some(namespace), Some(pod)) = (namespace, port_of) {
            let is_there = state
                .pods
                .contains_key(&(namespace.to_owned(), pod.to_owned()));
            let mut parameters = query.split('&');
            let port = parameters.find_map(|it| it.strip_prefix("ports="));
            let port = port.expect("a port");
            let port = port.parse().expect("one port");
            let place = (namespace.to_owned(), pod.to_owned(), port);
            let is_closed = state.closed_ports.contains(&place);
            drop(state);
            if !is_there {
                let (status, answer) = failure("404 Not Found", "pods not found");
                return respond(&mut stream, status, &answer);
            }
            websocket::accept(&mut stream, &key)?;
            return answer_port(reader, stream, pod, port, is_closed);
        }
        if let Some(answer) = state.answer_discovery(path) {
            drop(state);
            return respond(&mut stream, "200 OK", &answer);
        }
        let form = match query.contains("includeObject=Object") {
            _ if !wants_table => Form::Objects,
            true => Form::TableWithObjects,
            false => Form::Table,
        };
        let other = state.find_kind(path);
        let namespace = other.map_or(namespace, |(_, namespace)| namespace);
        let kind = match path {
            _ if let Some((place, _)) = other => {
                // A list of whole objects can be large, and hold Secrets.
                let is_one = query.contains("metadata.name");
                let is_right = is_one
                    || [
                        "cronjobs",
                        "deployments",
                        "horizontalpodautoscalers",
                        "jobs",
                        "namespaces",
                        "nodes",
                    ]
                    .contains(&&*state.kinds[place].plural);
                assert!(form == Form::Table || is_right, "a list of objects");
                Kind::Other(place)
            }
            "/api/v1/namespaces" => Kind::Namespace,
            "/api/v1/pods" => Kind::Pod,
            _ if resource == Some("pods") => Kind::Pod,
            _ if resource == Some("events") => Kind::Event,
            _ => {
                drop(state);
                let (status, answer) = failure("404 Not Found", "not found");
                return respond(&mut stream, status, &answer);
            }
        };
        // Looks like `metadata.name=web`, with the second `=` encoded. If there
        // are several, only the last one counts.
        let find = |name: &str| {
            let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
            pairs.find_map(|(key, value)| (key == name).then_some(value))
        };
        // These are looked up in the text of the object.
        let of_node = find("fieldSelector").and_then(|it| it.strip_prefix("spec.nodeName%3D"));
        let labels = find("labelSelector").into_iter();
        let labels = labels.flat_map(|labels| labels.split("%2C"));
        let labels = labels.filter_map(|label| label.split_once("%3D"));
        let mut texts: Vec<_> = labels
            .map(|(name, value)| format!(r#""{name}":"{value}""#))
            .collect();
        texts.extend(of_node.map(|node| format!(r#""nodeName":"{node}""#)));
        let has_texts = |object: &str| texts.iter().all(|text| object.contains(text));
        let selector = find("fieldSelector")
            .filter(|_| of_node.is_none())
            .and_then(|selector| selector.rsplit_once("%3D"))
            .map(|(_, value)| value);
        let is_included = |in_namespace: &str, selected_by: &str| {
            namespace.is_none_or(|namespace| namespace == in_namespace)
                && selector.is_none_or(|selector| selector == selected_by)
        };
        let is_watch = query.contains("watch=true");
        if let (Kind::Other(place), false) = (kind, is_watch || form == Form::Objects) {
            let table = state.answer_table(place, query, form, |object, namespace, name| {
                is_included(namespace, name) && has_texts(&object.full)
            });
            drop(state);
            return respond(&mut stream, "200 OK", &table);
        }
        if !is_watch {
            let (name, items): (&str, Vec<_>) = match kind {
                Kind::Event => {
                    let events = state.events.iter();
                    let events = events.filter(|(namespace, uid, _)| is_included(namespace, uid));
                    ("Event", events.map(|(.., event)| event.clone()).collect())
                }
                Kind::Namespace => ("Namespace", state.namespaces.values().cloned().collect()),
                Kind::Pod => {
                    let pods = state.pods.iter();
                    let pods = pods
                        .filter(|((namespace, name), _)| is_included(namespace, name))
                        .filter(|(_, pod)| has_texts(pod));
                    ("Pod", pods.map(|(_, pod)| pod.clone()).collect())
                }
                Kind::Other(place) => {
                    let kind = &state.kinds[place];
                    let objects = kind.objects.iter();
                    let objects = objects.filter(|((of, name), _)| is_included(of, name));
                    let objects = objects.map(|(_, object)| object.full.clone());
                    (&*kind.name, objects.collect())
                }
            };
            let body = format!(
                r#"{{"kind":"{name}List","apiVersion":"v1","metadata":{{"resourceVersion":"{}"}},"items":[{}]}}"#,
                state.version,
                items.join(",")
            );
            drop(state);
            return respond(&mut stream, "200 OK", &body);
        }

        let mut seen: u64 = query
            .split('&')
            .find_map(|pair| pair.strip_prefix("resourceVersion=")?.parse().ok())
            .unwrap_or_default();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close\r\n\r\n"
        )?;
        if seen < state.oldest && matches!(kind, Kind::Other(_)) {
            drop(state);
            return writeln!(
                stream,
                r#"{{"type":"ERROR","object":{{"kind":"Status","status":"Failure","message":"too old resource version","reason":"Expired","code":410}}}}"#
            );
        }
        let generation = state.generation;
        while state.generation == generation {
            let news: Vec<_> = state
                .changes
                .iter()
                .filter(|change| change.kind == kind && change.version > seen)
                .filter(|change| change.event == "BOOKMARK" || has_texts(&change.object.full))
                .filter(|change| {
                    change.event == "BOOKMARK"
                        || is_included(&change.namespace, &change.selected_by)
                })
                .map(|change| change.event(form))
                .collect();
            seen = state.version;
            drop(state);
            for event in news {
                writeln!(stream, "{event}")?;
            }
            state = self.lock();
            if state.version == seen && state.generation == generation {
                state = self.changed.wait(state).expect("no test thread panicked");
            }
        }
        Ok(())
    }
}

impl Shared {
    fn answer_log<'a>(
        &'a self,
        mut state: MutexGuard<'a, State>,
        mut stream: TcpStream,
        namespace: &str,
        pod: &str,
        query: &str,
    ) -> std::io::Result<()> {
        let key = (namespace.to_owned(), pod.to_owned());
        let container = query
            .split('&')
            .find_map(|pair| pair.strip_prefix("container="));
        let log_name = match container {
            None | Some("app") => pod.to_owned(),
            Some(container) => format!("{pod}/{container}"),
        };
        let refusal = match state.pods.get(&key) {
            None => Some(("404 Not Found", 404, format!("pods {pod} not found"))),
            Some(object) if object.contains(PENDING) => {
                let message = format!("container app in pod {pod} is waiting to start");
                Some(("400 Bad Request", 400, message))
            }
            Some(_) if query.contains("previous=true") => {
                let previous = state.log(namespace, &log_name).previous.clone();
                if !previous.is_empty() {
                    drop(state);
                    return respond(&mut stream, "200 OK", &previous.join("\n"));
                }
                let message = format!("previous terminated container app in pod {pod} not found");
                Some(("400 Bad Request", 400, message))
            }
            Some(_) => None,
        };
        if let Some((status, code, message)) = refusal {
            drop(state);
            let body = format!(
                r#"{{"kind":"Status","apiVersion":"v1","status":"Failure","message":"{message}","reason":"BadRequest","code":{code}}}"#
            );
            return respond(&mut stream, status, &body);
        }
        let parameter = |name: &str| {
            let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
            pairs.find_map(|(key, value)| (key == name).then_some(value))
        };
        let count = state.log(namespace, &log_name).lines.len();
        let mut seen = match parameter("tailLines") {
            Some(lines) => count.saturating_sub(lines.parse().expect("a number")),
            None => 0,
        };
        // Like Kubernetes, forgets everything smaller than a second.
        let since = parameter("sinceTime")
            .map(|time| time.replace("%3A", ":"))
            .and_then(|time| time.get(..19).map(str::to_owned));
        write!(
            stream,
            "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\nconnection: close\r\n\r\n"
        )?;
        let generation = state.generation;
        while state.generation == generation {
            let log = state.log(namespace, &log_name);
            let news = log.lines[seen..].to_vec();
            seen = log.lines.len();
            let is_closed = log.is_closed;
            drop(state);
            for line in news {
                if since.as_deref().is_none_or(|since| line.as_str() >= since) {
                    writeln!(stream, "{line}")?;
                }
            }
            if is_closed {
                return Ok(());
            }
            state = self.lock();
            let log = state.log(namespace, &log_name);
            if log.lines.len() == seen && !log.is_closed && state.generation == generation {
                state = self.changed.wait(state).expect("no test thread panicked");
            }
        }
        Ok(())
    }
}

/// The program in the pod repeats what it hears, and says who it is.
fn answer_port(
    mut reader: BufReader<TcpStream>,
    mut stream: TcpStream,
    pod: &str,
    port: u16,
    is_closed: bool,
) -> std::io::Result<()> {
    let [low, high] = port.to_le_bytes();
    // The first channel is for data, and the second one for errors.
    websocket::write(&mut stream, &[0, low, high])?;
    websocket::write(&mut stream, &[1, low, high])?;
    if is_closed {
        let message = format!(
            "\u{1}error forwarding port {port} to pod {pod}: dial tcp4 127.0.0.1:{port}: connect: connection refused"
        );
        websocket::write(&mut stream, message.as_bytes())?;
        return websocket::close(&mut stream);
    }
    while let Some(message) = websocket::read(&mut reader)? {
        let heard = String::from_utf8_lossy(&message[1..]);
        let answer = format!("\0{pod}:{port} heard {heard}");
        websocket::write(&mut stream, answer.as_bytes())?;
    }
    websocket::close(&mut stream)
}

fn respond(stream: &mut TcpStream, status: &str, body: &str) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}
