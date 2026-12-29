//! A small API server with fake pods, for tests. It answers the requests that
//! PodSight makes and can be changed, stopped and restarted during a test.
//!
//! `podsight`'s UI tests use this file too, so it needs nothing but std.
#![allow(dead_code, reason = "not every test file uses everything")]

use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Write},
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
    changes: Vec<Change>,
    /// Goes up when the server restarts, which ends all open watches.
    generation: u64,
    is_down: bool,
    forbidden: Vec<String>,
    requests: Vec<String>,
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
}

#[derive(Clone)]
struct Change {
    kind: Kind,
    version: u64,
    namespace: String,
    /// What a field selector can ask for.
    selected_by: String,
    event: String,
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
        self.shared.change(|state| {
            let version = state.version + 1;
            let uid = format!("uid-of-{pod}");
            let event = format!(
                r#"{{"apiVersion":"v1","kind":"Event","metadata":{{"name":"event-{version}","namespace":"{namespace}","resourceVersion":"{version}"}},"involvedObject":{{"kind":"Pod","uid":"{uid}"}},"type":"Warning","reason":"{reason}","message":"{message}","count":{seconds},"lastTimestamp":"2026-01-01T12:00:{seconds:02}Z"}}"#
            );
            state.record(Kind::Event, "ADDED", namespace, &uid, &event);
            state.events.push((namespace.to_owned(), uid, event));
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

    /// The paths requested so far, without their query.
    pub fn requests(&self) -> Vec<String> {
        self.shared.lock().requests.clone()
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

impl State {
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
            r#"{{"apiVersion":"v1","kind":"Pod","metadata":{{"name":"{name}","namespace":"{namespace}","uid":"uid-of-{name}","resourceVersion":"{version}","creationTimestamp":"2026-01-01T00:00:00Z"}},"spec":{{{node}{spec}}},"status":{status}}}"#
        );
        let key = (namespace.to_owned(), name.to_owned());
        let is_new = self.pods.insert(key, pod.clone()).is_none();
        let event = if is_new { "ADDED" } else { "MODIFIED" };
        self.record(Kind::Pod, event, namespace, name, &pod);
    }

    fn record(
        &mut self,
        kind: Kind,
        event: &str,
        namespace: &str,
        selected_by: &str,
        object: &str,
    ) {
        self.version += 1;
        self.changes.push(Change {
            kind,
            version: self.version,
            namespace: namespace.to_owned(),
            selected_by: selected_by.to_owned(),
            event: format!(r#"{{"type":"{event}","object":{object}}}"#),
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
        let mut lines = BufReader::new(stream.try_clone()?).lines();
        let request = lines.next().transpose()?.unwrap_or_default();
        while lines
            .next()
            .transpose()?
            .is_some_and(|line| !line.is_empty())
        {}
        let target = request.split(' ').nth(1).unwrap_or_default();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));

        let mut state = self.lock();
        if state.is_down {
            return Ok(());
        }
        state.requests.push(path.to_owned());
        self.changed.notify_all();
        if state.forbidden.iter().any(|forbidden| forbidden == path) {
            drop(state);
            let body = r#"{"kind":"Status","apiVersion":"v1","status":"Failure","message":"pods is forbidden: User \"fake-user\"","reason":"Forbidden","code":403}"#;
            return respond(&mut stream, "403 Forbidden", body);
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
        let kind = match path {
            "/api/v1/namespaces" => Kind::Namespace,
            "/api/v1/pods" => Kind::Pod,
            _ if resource == Some("pods") => Kind::Pod,
            _ if resource == Some("events") => Kind::Event,
            _ => {
                drop(state);
                return respond(&mut stream, "404 Not Found", "{}");
            }
        };
        // Looks like `metadata.name=web`, with the second `=` encoded.
        let selector = query
            .split('&')
            .find_map(|pair| pair.strip_prefix("fieldSelector="))
            .and_then(|selector| selector.split_once("%3D"))
            .map(|(_, value)| value);
        let is_included = |in_namespace: &str, selected_by: &str| {
            namespace.is_none_or(|namespace| namespace == in_namespace)
                && selector.is_none_or(|selector| selector == selected_by)
        };
        if !query.contains("watch=true") {
            let (name, items): (_, Vec<_>) = match kind {
                Kind::Event => {
                    let events = state.events.iter();
                    let events = events.filter(|(namespace, uid, _)| is_included(namespace, uid));
                    ("Event", events.map(|(.., event)| event.clone()).collect())
                }
                Kind::Namespace => ("Namespace", state.namespaces.values().cloned().collect()),
                Kind::Pod => {
                    let pods = state.pods.iter();
                    let pods = pods.filter(|((namespace, name), _)| is_included(namespace, name));
                    ("Pod", pods.map(|(_, pod)| pod.clone()).collect())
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
        let generation = state.generation;
        while state.generation == generation {
            let news: Vec<_> = state
                .changes
                .iter()
                .filter(|change| change.kind == kind && change.version > seen)
                .filter(|change| is_included(&change.namespace, &change.selected_by))
                .map(|change| change.event.clone())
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

fn respond(stream: &mut TcpStream, status: &str, body: &str) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}
