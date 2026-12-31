use std::{collections::BTreeMap, fmt::Debug, sync::Arc, time::Duration};

use futures_util::{StreamExt, TryStreamExt, stream::BoxStream};
use k8s_openapi::{
    api::core::v1::{self as api, Namespace, Pod},
    serde::de::DeserializeOwned,
};
use kube::{
    Api, Client, Resource, ResourceExt,
    core::DynamicObject,
    runtime::watcher::{self, Event, watcher},
};
use tokio::{
    runtime::Runtime,
    sync::watch::{Receiver, Sender, channel},
    task::JoinHandle,
    time::{Instant, sleep, timeout_at},
};

use crate::{
    Error, Manifest, PodDetails, PodEvent, PodFilter, PodRow, ResourceDetails, ResourceKind,
    ResourceRef, ResourceRow, Result,
    releases::{self, Found, MOST_REVISIONS},
    table::{self, Selector, TableRow},
};

/// How long a watch request stays open before kube-rs starts the next one.
/// A connection that dies silently, for example when the computer sleeps, is
/// only noticed after this time. kube-rs would wait almost five minutes.
pub(crate) const WATCH_SECONDS: u32 = 30;
/// The least time between two updates, so that a busy cluster causes at most
/// ten redraws a second.
pub(crate) const PACE: Duration = Duration::from_millis(100);
/// How long to wait before each new attempt. The last one repeats.
pub(crate) const RETRY_SECONDS: [u64; 4] = [1, 2, 5, 10];
/// A restarting cluster can refuse everyone for a moment. A refusal is final
/// after this many attempts in a row.
pub(crate) const REFUSALS: usize = 5;

/// The resources of one kind at one moment, sorted by namespace and name.
#[derive(Clone, Debug, PartialEq)]
pub struct WatchedList<T> {
    pub items: Vec<Arc<T>>,
    pub state: WatchState,
}

pub type PodList = WatchedList<PodRow>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum WatchState {
    /// Waiting for the first complete list.
    #[default]
    Loading,
    Live,
    /// The connection is gone, so the list may be out of date. PodSight keeps
    /// trying to get it back.
    Reconnecting {
        message: String,
    },
    /// The user has to do something first, such as signing in again.
    Stopped {
        message: String,
    },
    /// Some of several watches have stopped. The others are live.
    Incomplete {
        message: String,
    },
}

impl WatchState {
    /// What several watches are together.
    pub fn combine<'a>(states: impl IntoIterator<Item = &'a Self>) -> Self {
        let (mut is_loading, mut is_live) = (false, false);
        let (mut reconnecting, mut stopped) = (Vec::new(), Vec::new());
        for state in states {
            let (messages, message) = match state {
                WatchState::Loading => {
                    is_loading = true;
                    continue;
                }
                WatchState::Live => {
                    is_live = true;
                    continue;
                }
                WatchState::Reconnecting { message } => (&mut reconnecting, message),
                WatchState::Stopped { message } | WatchState::Incomplete { message } => {
                    (&mut stopped, message)
                }
            };
            // Without a connection, they all say the same.
            if !messages.contains(&message.as_str()) {
                messages.push(message.as_str());
            }
        }
        if is_loading {
            WatchState::Loading
        } else if !reconnecting.is_empty() {
            WatchState::Reconnecting {
                message: reconnecting.join("; "),
            }
        } else if stopped.is_empty() {
            WatchState::Live
        } else {
            let message = stopped.join("; ");
            if is_live {
                WatchState::Incomplete { message }
            } else {
                WatchState::Stopped { message }
            }
        }
    }
}

impl<T> WatchedList<T> {
    /// Kubernetes can list one namespace or all of them, but not a few. So
    /// those are watched one by one, and this makes one list of them. Pass
    /// them in the order of their namespaces, to keep the items sorted.
    pub fn combine<'a>(lists: impl IntoIterator<Item = &'a Self>) -> Self
    where
        T: 'a,
    {
        let lists: Vec<_> = lists.into_iter().collect();
        let items = lists.iter().flat_map(|list| list.items.iter().cloned());
        Self {
            items: items.collect(),
            state: WatchState::combine(lists.iter().map(|list| &list.state)),
        }
    }
}

/// Follows a cluster's resources of one kind until it is dropped.
#[must_use = "dropping a Watch stops it"]
pub struct Watch<T> {
    pub(crate) lists: Receiver<WatchedList<T>>,
    pub(crate) task: JoinHandle<()>,
}

pub type PodWatch = Watch<PodRow>;

impl<T> Watch<T> {
    /// Waits for the next change. Skips to the newest list if several were
    /// ready. Returns `None` once the watch has stopped.
    ///
    /// Works on any executor, like [`BackendTask`](crate::BackendTask).
    pub async fn next(&mut self) -> Option<WatchedList<T>> {
        self.lists.changed().await.ok()?;
        let list = self.lists.borrow_and_update();
        Some(WatchedList {
            items: list.items.clone(),
            state: list.state.clone(),
        })
    }
}

impl<T> Drop for Watch<T> {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// `limit` is how long the cluster may take to answer while listing.
pub(crate) fn pods(
    runtime: &Runtime,
    client: Client,
    namespace: Option<&str>,
    limit: Duration,
) -> PodWatch {
    let (api, action) = match namespace {
        Some(name) => (
            Api::namespaced(client, name),
            format!("list pods in namespace {name}"),
        ),
        None => (
            Api::all(client),
            "list pods in all namespaces. Choose one namespace instead".to_owned(),
        ),
    };
    let all = watcher::Config::default();
    start(runtime, api, action, all, limit, |pod: &Pod| {
        PodRow::new(pod)
    })
}

/// Follows the pods that another resource is about.
pub(crate) fn pods_of<T: PartialEq + Send + Sync + 'static>(
    runtime: &Runtime,
    client: Client,
    filter: &PodFilter,
    limit: Duration,
    convert: fn(&Pod) -> T,
) -> Watch<T> {
    let mut config = watcher::Config::default();
    if let Some(labels) = &filter.labels {
        config = config.labels(labels);
    }
    if let Some(node) = &filter.node {
        config = config.fields(&format!("spec.nodeName={node}"));
    }
    let (api, action) = match &filter.namespace {
        Some(name) => (
            Api::namespaced(client, name),
            format!("see the pods in namespace {name}"),
        ),
        None => (
            Api::all(client),
            "see the pods in all namespaces".to_owned(),
        ),
    };
    start(runtime, api, action, config, limit, convert)
}

/// Follows one pod. Asking for a list with one name in it instead of for the
/// pod itself also says when it is deleted, and when it comes back.
pub(crate) fn pod(
    runtime: &Runtime,
    client: Client,
    namespace: &str,
    name: &str,
    limit: Duration,
) -> Watch<PodDetails> {
    let api = Api::namespaced(client, namespace);
    let action = format!("see the pods in namespace {namespace}");
    let config = watcher::Config::default().fields(&format!("metadata.name={name}"));
    start(runtime, api, action, config, limit, |pod: &Pod| {
        PodDetails::new(pod)
    })
}

/// Follows one resource of any kind.
pub(crate) fn resource(
    runtime: &Runtime,
    client: Client,
    about: &ResourceRef,
    limit: Duration,
) -> Watch<ResourceDetails> {
    if about.kind == ResourceKind::release() {
        return release(
            runtime,
            client,
            about,
            MOST_REVISIONS,
            limit,
            Found::details,
        );
    }
    let path = DynamicObject::url_path(&about.kind.api(), about.namespace());
    let (kind, selector) = (about.kind.clone(), about.selector());
    follow(
        runtime,
        about.action(),
        limit,
        move || {
            let selector = Selector::fields(selector.clone());
            table::follow(client.clone(), path.clone(), selector, true).boxed()
        },
        table_key,
        move |row| ResourceDetails::new(row, &kind),
    )
}

/// Follows what Helm installed.
pub(crate) fn releases(
    runtime: &Runtime,
    client: Client,
    namespace: Option<&str>,
    limit: Duration,
) -> Watch<ResourceRow> {
    let action = match namespace {
        Some(name) => format!("list the Secrets in namespace {name}. That is {HELM_PLACE}"),
        None => format!(
            "list the Secrets in all namespaces. That is {HELM_PLACE}. Choose one namespace instead"
        ),
    };
    let namespace = namespace.map(str::to_owned);
    follow(
        runtime,
        action,
        limit,
        move || releases::follow(client.clone(), namespace.as_deref(), None, 1).boxed(),
        Found::key,
        Found::row,
    )
}

const HELM_PLACE: &str = "where Helm keeps its releases";

/// Follows one release. `convert` picks what to know about it.
fn release<T: PartialEq + Send + Sync + 'static>(
    runtime: &Runtime,
    client: Client,
    about: &ResourceRef,
    most: usize,
    limit: Duration,
    convert: fn(&Found) -> T,
) -> Watch<T> {
    let ResourceRef {
        namespace, name, ..
    } = about.clone();
    follow(
        runtime,
        format!("see the Secrets in namespace {namespace}. That is {HELM_PLACE}"),
        limit,
        move || releases::follow(client.clone(), Some(&namespace), Some(&name), most).boxed(),
        Found::key,
        convert,
    )
}

/// Follows the values that someone gave to Helm for a release.
pub(crate) fn release_values(
    runtime: &Runtime,
    client: Client,
    about: &ResourceRef,
    limit: Duration,
) -> Watch<Manifest> {
    release(runtime, client, about, 1, limit, Found::values)
}

/// Follows everything that Kubernetes knows about one resource, also the fields
/// that this version of PodSight has never heard of.
pub(crate) fn manifest(
    runtime: &Runtime,
    client: Client,
    about: &ResourceRef,
    limit: Duration,
) -> Watch<Manifest> {
    if about.kind == ResourceKind::release() {
        return release(runtime, client, about, 1, limit, Found::manifest);
    }
    let kind = about.kind.api();
    let api = match about.namespace() {
        Some(namespace) => Api::namespaced_with(client, namespace, &kind),
        None => Api::all_with(client, &kind),
    };
    let config = watcher::Config::default().fields(&about.selector());
    start(
        runtime,
        api,
        about.action(),
        config,
        limit,
        move |object: &DynamicObject| Manifest::new(object, &kind),
    )
}

pub(crate) fn events(
    runtime: &Runtime,
    client: Client,
    about: &ResourceRef,
    uid: &str,
    limit: Duration,
) -> Watch<PodEvent> {
    let (namespace, selector) = match about.namespace() {
        Some(namespace) => (namespace, format!("involvedObject.uid={uid}")),
        // Events always need a namespace. And a node reports its own events
        // with its name as the uid.
        None => (
            "default",
            format!(
                "involvedObject.kind={},involvedObject.name={}",
                about.kind.name, about.name
            ),
        ),
    };
    let api = Api::namespaced(client, namespace);
    let action = format!("see the events in namespace {namespace}");
    start(
        runtime,
        api,
        action,
        watcher::Config::default().fields(&selector),
        limit,
        |event: &api::Event| PodEvent::new(event),
    )
}

pub(crate) fn namespaces(runtime: &Runtime, client: Client, limit: Duration) -> Watch<String> {
    let action = "list namespaces".to_owned();
    start(
        runtime,
        Api::all(client),
        action,
        watcher::Config::default(),
        limit,
        |namespace: &Namespace| namespace.name_any(),
    )
}

/// Follows what a list of any kind shows.
pub(crate) fn resources(
    runtime: &Runtime,
    client: Client,
    kind: &ResourceKind,
    namespace: Option<&str>,
    limit: Duration,
) -> Watch<ResourceRow> {
    if *kind == ResourceKind::release() {
        return releases(runtime, client, namespace, limit);
    }
    let namespace = namespace.filter(|_| kind.is_namespaced);
    let title = kind.noun();
    let action = match namespace {
        Some(name) => format!("list {title} in namespace {name}"),
        None if kind.is_namespaced => {
            format!("list {title} in all namespaces. Choose one namespace instead")
        }
        None => format!("list {title}"),
    };
    let path = DynamicObject::url_path(&kind.api(), namespace);
    let (kind, with_objects) = (kind.clone(), kind.has_health());
    follow(
        runtime,
        action,
        limit,
        // Whole objects are much larger, so only when we need them.
        move || {
            table::follow(
                client.clone(),
                path.clone(),
                Selector::default(),
                with_objects,
            )
            .boxed()
        },
        table_key,
        move |row| ResourceRow::new(row, &kind),
    )
}

fn table_key(row: &TableRow) -> (String, String) {
    let of = |field| row.metadata(field).unwrap_or_default().to_owned();
    (of("namespace"), of("name"))
}

/// `config` can limit the list to resources with a certain label or field.
/// `convert` picks what the UI needs. The rest of each resource is dropped.
fn start<K, T>(
    runtime: &Runtime,
    api: Api<K>,
    action: String,
    config: watcher::Config,
    limit: Duration,
    convert: impl Fn(&K) -> T + Send + 'static,
) -> Watch<T>
where
    K: Resource + Clone + Debug + DeserializeOwned + Send + Sync + 'static,
    T: PartialEq + Send + Sync + 'static,
{
    follow(
        runtime,
        action,
        limit,
        move || {
            let config = config.clone().timeout(WATCH_SECONDS);
            watcher(api.clone(), config).map_err(Error::from).boxed()
        },
        |item: &K| (item.namespace().unwrap_or_default(), item.name_any()),
        convert,
    )
}

/// `events` starts over with a complete list. `key` is the namespace and name.
fn follow<K, T>(
    runtime: &Runtime,
    action: String,
    limit: Duration,
    events: impl Fn() -> Events<K> + Send + 'static,
    key: fn(&K) -> (String, String),
    convert: impl Fn(&K) -> T + Send + 'static,
) -> Watch<T>
where
    K: Send + 'static,
    T: PartialEq + Send + Sync + 'static,
{
    let (sender, lists) = channel(WatchedList {
        items: Vec::new(),
        state: WatchState::Loading,
    });
    let follower = Follower {
        events: Box::new(events),
        action,
        limit,
        key,
        convert: Box::new(convert),
        items: BTreeMap::new(),
        sender,
        sent: Instant::now(),
        live_since: None,
    };
    Watch {
        lists,
        task: runtime.spawn(follower.run()),
    }
}

/// Sorted by namespace, then name.
type Items<T> = BTreeMap<(String, String), Arc<T>>;

type Events<K> = BoxStream<'static, Result<Event<K>>>;

struct Follower<K, T> {
    events: Box<dyn Fn() -> Events<K> + Send>,
    /// What needs permission, for messages.
    action: String,
    limit: Duration,
    key: fn(&K) -> (String, String),
    convert: Box<dyn Fn(&K) -> T + Send>,
    items: Items<T>,
    sender: Sender<WatchedList<T>>,
    sent: Instant,
    /// When the current connection delivered its first complete list.
    live_since: Option<Instant>,
}

impl<K, T: PartialEq> Follower<K, T> {
    async fn run(mut self) {
        let mut was_live = false;
        let mut failures = 0;
        loop {
            self.live_since = None;
            let error = self.follow().await;
            was_live |= self.live_since.is_some();
            // A connection that keeps failing right away should not start over
            // with short delays, because each attempt lists everything.
            if self
                .live_since
                .is_some_and(|since| since.elapsed().as_secs() > 30)
            {
                failures = 0;
            }
            failures += 1;

            let refused = error.is_status(403) || matches!(error, Error::Unauthorized);
            let is_final = error.is_login() || refused && (!was_live || failures >= REFUSALS);
            // Kubernetes only remembers recent changes. When it forgot where
            // we were, we list again, but nothing is wrong.
            let is_routine = error.is_status(410);
            let error = if error.is_status(403) {
                Error::Forbidden(self.action.clone())
            } else {
                error
            };
            tracing::warn!(%error, failures, is_final, action = self.action, "a watch broke");
            let message = error.to_string();
            if is_final {
                self.send(WatchState::Stopped { message });
                return;
            }
            if !is_routine {
                self.send(WatchState::Reconnecting { message });
            }
            let delay = RETRY_SECONDS[(failures - 1).min(RETRY_SECONDS.len() - 1)];
            sleep(Duration::from_secs(delay)).await;
        }
    }

    /// Lists everything and then follows changes until something goes wrong.
    ///
    /// kube-rs can continue after most errors by itself, but doesn't say when
    /// it has. Starting over instead gives a complete list, which proves that
    /// what is on screen is right again.
    async fn follow(&mut self) -> Error {
        let mut events = (self.events)();
        let mut listing = Some(Items::new());
        let mut changed = false;
        loop {
            let deadline = if listing.is_some() {
                Some(Instant::now() + self.limit)
            } else {
                changed.then(|| self.sent + PACE)
            };
            // Checked here as well, because events that keep coming would
            // never let the timeout below end.
            if listing.is_none() && deadline.is_some_and(|at| at <= Instant::now()) {
                self.send(WatchState::Live);
                changed = false;
                continue;
            }
            let event = match deadline {
                Some(deadline) => match timeout_at(deadline, events.next()).await {
                    Ok(event) => event,
                    Err(_) if listing.is_some() => return Error::ServerTimeout(self.limit),
                    Err(_) => continue,
                },
                None => events.next().await,
            };
            match event {
                Some(Ok(Event::Init)) => listing = Some(Items::new()),
                Some(Ok(Event::InitApply(item))) => {
                    let (key, row) = self.entry(&item);
                    listing.get_or_insert_default().insert(key, row);
                }
                Some(Ok(Event::InitDone)) => {
                    self.items = listing.take().unwrap_or_default();
                    self.live_since = Some(Instant::now());
                    self.send(WatchState::Live);
                }
                Some(Ok(Event::Apply(item))) => {
                    let (key, row) = self.entry(&item);
                    // Most updates change nothing that the list shows.
                    changed |= self.items.get(&key) != Some(&row);
                    self.items.insert(key, row);
                }
                Some(Ok(Event::Delete(item))) => {
                    changed |= self.items.remove(&(self.key)(&item)).is_some();
                }
                Some(Err(error)) => return error,
                None => return Error::WatchFailed,
            }
        }
    }

    fn entry(&self, item: &K) -> ((String, String), Arc<T>) {
        ((self.key)(item), Arc::new((self.convert)(item)))
    }

    fn send(&mut self, state: WatchState) {
        self.sent = Instant::now();
        self.sender.send_replace(WatchedList {
            items: self.items.values().cloned().collect(),
            state,
        });
    }
}

impl From<watcher::Error> for Error {
    fn from(error: watcher::Error) -> Self {
        match error {
            watcher::Error::InitialListFailed(error)
            | watcher::Error::WatchStartFailed(error)
            | watcher::Error::WatchFailed(error) => error.into(),
            watcher::Error::WatchError(status) => kube::Error::Api(status).into(),
            watcher::Error::NoResourceVersion => Self::WatchFailed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(items: &[&'static str], state: WatchState) -> WatchedList<&'static str> {
        WatchedList {
            items: items.iter().copied().map(Arc::new).collect(),
            state,
        }
    }

    fn reconnecting(message: &str) -> WatchState {
        let message = message.to_owned();
        WatchState::Reconnecting { message }
    }

    fn stopped(message: &str) -> WatchState {
        let message = message.to_owned();
        WatchState::Stopped { message }
    }

    #[test]
    fn several_lists_become_one() {
        use WatchState::{Live, Loading};

        let combine = |states: &[WatchState]| {
            let lists: Vec<_> = states
                .iter()
                .zip(["a", "b", "c"])
                .map(|(state, item)| list(&[item], state.clone()))
                .collect();
            let all = WatchedList::combine(&lists);
            assert_eq!(all.items.len(), states.len(), "no items get lost");
            all.state
        };
        assert_eq!(combine(&[Live, Live]), Live);
        assert_eq!(combine(&[Live, Loading, stopped("x")]), Loading);
        assert_eq!(
            combine(&[Live, reconnecting("x"), stopped("y")]),
            reconnecting("x")
        );
        assert_eq!(
            combine(&[reconnecting("x"), reconnecting("x")]),
            reconnecting("x")
        );
        assert_eq!(
            combine(&[stopped("x"), stopped("y"), stopped("x")]),
            stopped("x; y")
        );
        assert_eq!(
            combine(&[Live, stopped("x")]),
            WatchState::Incomplete {
                message: "x".to_owned()
            }
        );
    }
}
