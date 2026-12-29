use std::{collections::BTreeMap, pin::pin, sync::Arc, time::Duration};

use futures_util::StreamExt;
use k8s_openapi::api::core::v1::Pod;
use kube::{
    Api, Client,
    runtime::watcher::{self, Event, watcher},
};
use tokio::{
    runtime::Runtime,
    sync::watch::{Receiver, Sender, channel},
    task::JoinHandle,
    time::{Instant, sleep, timeout_at},
};

use crate::{Error, PodRow};

/// How long a watch request stays open before kube-rs starts the next one.
/// A connection that dies silently, for example when the computer sleeps, is
/// only noticed after this time. kube-rs would wait almost five minutes.
const WATCH_SECONDS: u32 = 30;
/// The least time between two updates, so that a busy cluster causes at most
/// ten redraws a second.
const PACE: Duration = Duration::from_millis(100);
/// How long to wait before each new attempt. The last one repeats.
const RETRY_SECONDS: [u64; 4] = [1, 2, 5, 10];
/// A restarting cluster can refuse everyone for a moment. A refusal is final
/// after this many attempts in a row.
const REFUSALS: usize = 5;

/// The pods of a cluster at one moment, sorted by namespace and name.
#[derive(Clone, Debug, Default)]
pub struct PodList {
    pub pods: Vec<Arc<PodRow>>,
    pub state: WatchState,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum WatchState {
    /// Waiting for the first complete list.
    #[default]
    Loading,
    Live,
    /// The connection is gone, so the pods may be out of date. PodSight keeps
    /// trying to get it back.
    Reconnecting {
        message: String,
    },
    /// The user has to do something first, such as signing in again.
    Stopped {
        message: String,
    },
}

/// Follows a cluster's pods until it is dropped.
#[must_use = "dropping a PodWatch stops it"]
pub struct PodWatch {
    lists: Receiver<PodList>,
    task: JoinHandle<()>,
}

impl PodWatch {
    /// Waits for the next change. Skips to the newest list if several were
    /// ready. Returns `None` once the watch has stopped.
    ///
    /// Works on any executor, like [`BackendTask`](crate::BackendTask).
    pub async fn next(&mut self) -> Option<PodList> {
        self.lists.changed().await.ok()?;
        Some(self.lists.borrow_and_update().clone())
    }
}

impl Drop for PodWatch {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// `limit` is how long the cluster may take to answer while listing pods.
pub(crate) fn pods(
    runtime: &Runtime,
    client: Client,
    namespace: Option<&str>,
    limit: Duration,
) -> PodWatch {
    let (sender, lists) = channel(PodList::default());
    let (api, place) = match namespace {
        Some(name) => (Api::namespaced(client, name), format!("namespace {name}")),
        None => (Api::all(client), "all namespaces".to_owned()),
    };
    let follower = Follower {
        api,
        place,
        limit,
        pods: BTreeMap::new(),
        sender,
        sent: Instant::now(),
        live_since: None,
    };
    PodWatch {
        lists,
        task: runtime.spawn(follower.run()),
    }
}

type Pods = BTreeMap<(String, String), Arc<PodRow>>;

struct Follower {
    api: Api<Pod>,
    /// Where the pods are, for messages.
    place: String,
    limit: Duration,
    pods: Pods,
    sender: Sender<PodList>,
    sent: Instant,
    /// When the current connection delivered its first complete list.
    live_since: Option<Instant>,
}

impl Follower {
    async fn run(mut self) {
        let mut was_live = false;
        let mut failures = 0;
        loop {
            self.live_since = None;
            let error = self.follow().await;
            was_live |= self.live_since.is_some();
            // A connection that keeps failing right away should not start over
            // with short delays, because each attempt lists all pods.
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
                Error::Forbidden(format!("list pods in {}", self.place))
            } else {
                error
            };
            tracing::warn!(%error, failures, is_final, "the pod watch broke");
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

    /// Lists all pods and then follows changes until something goes wrong.
    ///
    /// kube-rs can continue after most errors by itself, but doesn't say when
    /// it has. Starting over instead gives a complete list, which proves that
    /// the pods on screen are right again.
    async fn follow(&mut self) -> Error {
        let config = watcher::Config::default().timeout(WATCH_SECONDS);
        let mut events = pin!(watcher(self.api.clone(), config));
        let mut listing = Some(Pods::new());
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
                Some(Ok(Event::Init)) => listing = Some(Pods::new()),
                Some(Ok(Event::InitApply(pod))) => {
                    let (key, row) = entry(&pod);
                    listing.get_or_insert_default().insert(key, row);
                }
                Some(Ok(Event::InitDone)) => {
                    self.pods = listing.take().unwrap_or_default();
                    self.live_since = Some(Instant::now());
                    self.send(WatchState::Live);
                }
                Some(Ok(Event::Apply(pod))) => {
                    let (key, row) = entry(&pod);
                    // Most updates change nothing that the list shows.
                    changed |= self.pods.get(&key) != Some(&row);
                    self.pods.insert(key, row);
                }
                Some(Ok(Event::Delete(pod))) => {
                    changed |= self.pods.remove(&entry(&pod).0).is_some();
                }
                Some(Err(error)) => return error.into(),
                None => return Error::WatchFailed,
            }
        }
    }

    fn send(&mut self, state: WatchState) {
        self.sent = Instant::now();
        self.sender.send_replace(PodList {
            pods: self.pods.values().cloned().collect(),
            state,
        });
    }
}

fn entry(pod: &Pod) -> ((String, String), Arc<PodRow>) {
    let row = PodRow::new(pod);
    ((row.namespace.clone(), row.name.clone()), Arc::new(row))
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
