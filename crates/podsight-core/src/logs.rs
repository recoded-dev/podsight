//! Follows what a container writes.
//!
//! Logs can hold passwords, so nothing here may write a line to disk or to
//! `tracing`.

use std::{
    collections::{HashSet, VecDeque},
    pin::pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use futures_util::{
    AsyncReadExt,
    future::{Either, select},
};
use k8s_openapi::{api::core::v1::Pod, jiff::Timestamp};
use kube::{Api, Client, api::LogParams};
use tokio::{
    runtime::Runtime,
    sync::Notify,
    task::JoinHandle,
    time::{Instant, timeout, timeout_at},
};

use crate::{
    Error, Result,
    watch::{PACE, REFUSALS, RETRY_SECONDS},
};

/// How many lines to load at first.
const FIRST_LINES: i64 = 1_000;
/// Longer lines are cut, because one of many megabytes would freeze the app.
const MAX_LINE_BYTES: usize = 10_000;
/// A container that stopped usually starts again, or the connection only
/// reached its maximum age. So look once more after this time.
const SECOND_LOOK: Duration = Duration::from_secs(2);

/// Which of a pod's logs to read. Kubernetes keeps those of two runs of each
/// container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogSource {
    /// With several, each line starts with the name of its container.
    pub containers: Vec<String>,
    /// From before the containers were last started again.
    pub is_previous: bool,
}

/// The newest lines, oldest first. Drops the oldest ones above a maximum.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogLines(VecDeque<String>);

impl LogLines {
    pub const MAX: usize = 10_000;

    pub fn push(&mut self, line: String) {
        if self.0.len() == Self::MAX {
            self.0.pop_front();
        }
        self.0.push_back(line);
    }

    pub fn append(&mut self, lines: Self) {
        for line in lines.0 {
            self.push(line);
        }
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LogState {
    #[default]
    Loading,
    Live,
    /// The container stopped. More follows after [`LogStream::resume`].
    Ended,
    /// There are no logs, because the container has not run. The message is
    /// from Kubernetes.
    NoLogs {
        message: String,
    },
    /// The connection is gone. PodSight keeps trying to get it back.
    Reconnecting {
        message: String,
    },
    /// The user has to do something first, such as signing in again.
    Stopped {
        message: String,
    },
}

/// What was added since the last time, and how things are now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogNews {
    pub lines: LogLines,
    pub state: LogState,
}

/// Follows the logs of some containers of a pod until it is dropped.
#[must_use = "dropping a LogStream stops it"]
pub struct LogStream {
    shared: Arc<Shared>,
    tasks: Vec<JoinHandle<()>>,
}

struct Shared {
    news: Mutex<Vec<ContainerNews>>,
    changed: Notify,
    /// For each container, in the same order.
    resume: Vec<Notify>,
}

impl Shared {
    fn news(&self) -> MutexGuard<'_, Vec<ContainerNews>> {
        self.news.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct ContainerNews {
    container: String,
    /// What each line starts with.
    prefix: String,
    /// With the newest time so far, so that sorting by it never changes the
    /// order within one container.
    lines: VecDeque<(Option<Timestamp>, String)>,
    state: LogState,
}

/// Puts the lines of all containers in the order in which they were written.
fn merge(news: &mut [ContainerNews]) -> LogLines {
    let mut all = Vec::new();
    for news in news {
        let prefix = &news.prefix;
        let lines = news.lines.drain(..);
        all.extend(lines.map(|(at, line)| (at, format!("{prefix}{line}"))));
    }
    all.sort_by_key(|(at, _)| *at);
    let mut lines = LogLines::default();
    for (_, line) in all {
        lines.push(line);
    }
    lines
}

/// The state of all containers together. Problems come first, and otherwise
/// one container that writes is enough to be live.
fn combine<'a>(states: impl Iterator<Item = &'a LogState> + Clone) -> LogState {
    let rank = |state: &LogState| match state {
        LogState::Loading => 0,
        LogState::Stopped { .. } => 1,
        LogState::Reconnecting { .. } => 2,
        LogState::Live => 3,
        LogState::Ended => 4,
        LogState::NoLogs { .. } => 5,
    };
    states
        .min_by_key(|state| rank(state))
        .cloned()
        .unwrap_or_default()
}

impl LogStream {
    /// Waits for new lines or another state. If nobody asks for a while, only
    /// the newest lines are kept.
    ///
    /// Works on any executor, like [`BackendTask`](crate::BackendTask).
    pub async fn next(&self) -> LogNews {
        loop {
            self.shared.changed.notified().await;
            let mut news = self.shared.news();
            let state = combine(news.iter().map(|news| &news.state));
            // Wait for the first lines of every container, because the ones
            // that come first may not be the oldest.
            if state != LogState::Loading {
                let lines = merge(&mut news);
                return LogNews { lines, state };
            }
        }
    }

    /// Asks for all logs again, from where they ended. For when the connection
    /// may have died without a word.
    pub fn resume(&self) {
        for resume in &self.shared.resume {
            resume.notify_one();
        }
    }

    /// Call this when a container runs. If its logs had ended, or had not
    /// started, they continue.
    pub fn container_runs(&self, container: &str) {
        let news = self.shared.news();
        for (news, resume) in news.iter().zip(&self.shared.resume) {
            let has_ended = matches!(news.state, LogState::Ended | LogState::NoLogs { .. });
            if news.container == container && has_ended {
                resume.notify_one();
            }
        }
    }
}

impl Drop for LogStream {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// `limit` is how long the cluster may take to answer.
pub(crate) fn follow(
    runtime: &Runtime,
    client: Client,
    namespace: &str,
    pod: &str,
    source: LogSource,
    limit: Duration,
) -> LogStream {
    let LogSource {
        containers,
        is_previous,
    } = source;
    let width = containers.iter().map(|name| name.len()).max().unwrap_or(0);
    let prefix = |name: &str| match containers.len() {
        1 => String::new(),
        _ => format!("{name:width$} | "),
    };
    let news = containers.iter().map(|name| ContainerNews {
        container: name.clone(),
        prefix: prefix(name),
        lines: VecDeque::new(),
        state: LogState::Loading,
    });
    let shared = Arc::new(Shared {
        news: Mutex::new(news.collect()),
        changed: Notify::new(),
        resume: containers.iter().map(|_| Notify::new()).collect(),
    });
    let followers = containers
        .into_iter()
        .enumerate()
        .map(|(place, container)| {
            let follower = Follower {
                api: Api::namespaced(client.clone(), namespace),
                pod: pod.to_owned(),
                container,
                is_previous,
                limit,
                shared: shared.clone(),
                place,
                newest: None,
                recent: HashSet::new(),
                repeats: HashSet::new(),
                live_since: None,
            };
            runtime.spawn(follower.run())
        });
    let tasks = followers.collect();
    LogStream { shared, tasks }
}

/// Follows one container.
struct Follower {
    api: Api<Pod>,
    pod: String,
    container: String,
    is_previous: bool,
    limit: Duration,
    shared: Arc<Shared>,
    /// Which one of the containers in `shared` this is.
    place: usize,
    /// The newest time of a line. Not always that of the last line: normal and
    /// error output are recorded apart, and can arrive in another order.
    newest: Option<Timestamp>,
    /// The lines from the same second as the newest one, or later.
    recent: HashSet<(Timestamp, String)>,
    /// Those of them that come again on this connection.
    repeats: HashSet<(Timestamp, String)>,
    /// When the current connection started to deliver.
    live_since: Option<Instant>,
}

enum End {
    /// The server closed the logs, because the container stopped.
    Closed,
    /// Someone asked to start again.
    Resumed,
}

impl Follower {
    async fn run(mut self) {
        let shared = self.shared.clone();
        let resume = &shared.resume[self.place];
        let mut has_looked_twice = false;
        let mut was_live = false;
        let mut failures = 0;
        loop {
            self.live_since = None;
            let result = self.read().await;
            was_live |= self.live_since.is_some();
            let was_long = |since: Instant| since.elapsed() > Duration::from_secs(30);
            if self.live_since.is_some_and(was_long) {
                failures = 0;
                has_looked_twice = false;
            }
            let error = match result {
                Ok(End::Resumed) => continue,
                Ok(End::Closed) => {
                    self.send(LogState::Ended);
                    if self.is_previous {
                        return;
                    }
                    if has_looked_twice {
                        resume.notified().await;
                        has_looked_twice = false;
                    } else {
                        has_looked_twice = timeout(SECOND_LOOK, resume.notified()).await.is_err();
                    }
                    continue;
                }
                Err(error) => error,
            };
            // Kubernetes answers 400 for a container that has not run, and 404
            // when the pod is gone. Another one may get its name.
            if let Some(message) = error.message_of(&[400, 404]) {
                self.send(LogState::NoLogs { message });
                resume.notified().await;
                continue;
            }
            failures += 1;
            let refused = error.is_status(403) || matches!(error, Error::Unauthorized);
            let is_final = error.is_login() || refused && (!was_live || failures >= REFUSALS);
            let error = if error.is_status(403) {
                let namespace = self.api.namespace().unwrap_or_default();
                Error::Forbidden(format!("read the logs in namespace {namespace}"))
            } else {
                error
            };
            tracing::warn!(%error, failures, is_final, "following logs broke");
            let message = error.to_string();
            if is_final {
                self.send(LogState::Stopped { message });
                return;
            }
            self.send(LogState::Reconnecting { message });
            let delay = RETRY_SECONDS[(failures - 1).min(RETRY_SECONDS.len() - 1)];
            // Whether it took the whole time or someone asked makes no difference.
            let _ = timeout(Duration::from_secs(delay), resume.notified()).await;
        }
    }

    async fn read(&mut self) -> Result<End> {
        // With a time, Kubernetes counts in whole seconds. So the lines from
        // the same second come again, and `add` leaves them out.
        self.repeats = self.recent.clone();
        let params = LogParams {
            container: Some(self.container.clone()),
            follow: !self.is_previous,
            previous: self.is_previous,
            timestamps: true,
            since_time: self.newest,
            tail_lines: self.newest.is_none().then_some(FIRST_LINES),
            ..LogParams::default()
        };
        let stream = timeout(self.limit, self.api.log_stream(&self.pod, &params))
            .await
            .map_err(|_| Error::ServerTimeout(self.limit))??;
        let mut stream = pin!(stream);
        let shared = self.shared.clone();
        self.live_since = Some(Instant::now());
        let mut splitter = Splitter::default();
        let mut bytes = vec![0; 16 * 1024];
        // Also without any lines, the first news is that the logs are live. It
        // waits a moment, so that the first lines come along with it.
        let mut send_at = Some(Instant::now() + PACE);
        loop {
            // Checked here as well, because lines that keep coming would never
            // let the timeout below end.
            if send_at.is_some_and(|at| at <= Instant::now()) {
                self.send(LogState::Live);
                send_at = None;
            }
            let resumed = pin!(shared.resume[self.place].notified());
            let next = select(stream.read(&mut bytes), resumed);
            let next = match send_at {
                Some(at) => match timeout_at(at, next).await {
                    Ok(next) => next,
                    Err(_) => continue,
                },
                None => next.await,
            };
            let count = match next {
                Either::Left((count, _)) => count.map_err(|_| Error::WatchFailed)?,
                Either::Right(_) => return Ok(End::Resumed),
            };
            if count == 0 {
                self.add(splitter.rest());
                return Ok(End::Closed);
            }
            self.add(splitter.split(&bytes[..count]));
            send_at = send_at.or_else(|| Some(Instant::now() + PACE));
        }
    }

    /// Keeps the lines until the next time that something is sent.
    fn add(&mut self, lines: impl IntoIterator<Item = String>) {
        let mut news = self.shared.news();
        let news = &mut news[self.place];
        for line in lines {
            let parts = line.split_once(' ').unwrap_or((&line, ""));
            let (at, text) = match parts.0.parse::<Timestamp>() {
                Ok(at) => (Some(at), parts.1),
                // Kubernetes itself has something to say.
                Err(_) => (None, line.as_str()),
            };
            if let Some(at) = at {
                let entry = (at, text.to_owned());
                if self.repeats.remove(&entry) {
                    continue;
                }
                let newest = self.newest.map_or(at, |newest| newest.max(at));
                if self.newest.map(|it| it.as_second()) != Some(newest.as_second()) {
                    self.recent
                        .retain(|(at, _)| at.as_second() >= newest.as_second());
                }
                self.newest = Some(newest);
                self.recent.insert(entry);
            }
            if news.lines.len() == LogLines::MAX {
                news.lines.pop_front();
            }
            news.lines.push_back((self.newest, plain(text)));
        }
    }

    fn send(&self, state: LogState) {
        self.shared.news()[self.place].state = state;
        self.shared.changed.notify_one();
    }
}

/// Makes lines of the pieces that arrive.
#[derive(Default)]
struct Splitter {
    unfinished: Vec<u8>,
    is_cut: bool,
}

impl Splitter {
    fn split(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut pieces = bytes.split(|byte| *byte == b'\n');
        // What comes after the last line break is not a whole line yet.
        let unfinished = pieces.next_back().unwrap_or_default();
        let mut lines = Vec::new();
        for piece in pieces {
            self.keep(piece);
            lines.extend(self.take());
        }
        self.keep(unfinished);
        lines
    }

    fn rest(&mut self) -> Option<String> {
        if self.unfinished.is_empty() {
            return None;
        }
        self.take()
    }

    fn keep(&mut self, bytes: &[u8]) {
        let room = MAX_LINE_BYTES - self.unfinished.len();
        self.is_cut |= bytes.len() > room;
        self.unfinished
            .extend_from_slice(&bytes[..bytes.len().min(room)]);
    }

    fn take(&mut self) -> Option<String> {
        let bytes = std::mem::take(&mut self.unfinished);
        let mut line = String::from_utf8_lossy(&bytes).into_owned();
        if std::mem::take(&mut self.is_cut) {
            line.push_str("… (PodSight cut this long line)");
        }
        Some(line)
    }
}

/// Without the codes that give text a colour in a terminal, and without other
/// characters that only control one.
fn plain(line: &str) -> String {
    const ESCAPE: char = '\u{1b}';
    let mut text = String::with_capacity(line.len());
    let mut letters = line.chars();
    while let Some(letter) = letters.next() {
        if letter != ESCAPE {
            if !letter.is_control() || letter == '\t' {
                text.push(letter);
            }
            continue;
        }
        match letters.next() {
            // Such as `[31m`: ends with a letter or a few other characters.
            Some('[') => {
                letters.find(|letter| ('@'..='~').contains(letter));
            }
            // Such as a window title: ends with a bell or another escape.
            Some(']') => {
                let end = letters.find(|letter| ['\u{7}', ESCAPE].contains(letter));
                if end == Some(ESCAPE) {
                    letters.next();
                }
            }
            _ => {}
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_problem_in_one_container_counts_for_all() {
        use LogState::{Ended, Live, Loading};
        let message = || "x".to_owned();
        let no_logs = || LogState::NoLogs { message: message() };
        let stopped = || LogState::Stopped { message: message() };
        let combined = |states: &[LogState]| combine(states.iter());
        assert_eq!(combined(&[Live, Loading]), Loading);
        assert_eq!(combined(&[Live, stopped()]), stopped());
        assert_eq!(combined(&[no_logs(), Ended, Live]), Live);
        assert_eq!(combined(&[no_logs(), Ended]), Ended);
        assert_eq!(combined(&[no_logs()]), no_logs());
    }

    #[test]
    fn lines_arrive_in_pieces() {
        let mut splitter = Splitter::default();
        assert_eq!(splitter.split(b"one\ntw"), ["one"]);
        assert_eq!(splitter.split("o\n\ncaf\u{e9}".as_bytes()), ["two", ""]);
        assert_eq!(splitter.rest(), Some("café".to_owned()));
        assert_eq!(splitter.rest(), None);

        // Two halves of one character.
        let bytes = "é\n".as_bytes();
        assert!(splitter.split(&bytes[..1]).is_empty());
        assert_eq!(splitter.split(&bytes[1..]), ["é"]);

        // Not text at all, but never a reason to stop.
        assert_eq!(splitter.split(b"\xff\xfe!\n"), ["\u{fffd}\u{fffd}!"]);
    }

    #[test]
    fn a_very_long_line_is_cut() {
        let mut splitter = Splitter::default();
        for _ in 0..5 {
            assert!(splitter.split(&[b'x'; 4_000]).is_empty());
        }
        let lines = splitter.split(b"\nnext\n");
        assert!(lines[0].len() < MAX_LINE_BYTES + 100);
        assert!(lines[0].ends_with("(PodSight cut this long line)"));
        assert_eq!(lines[1], "next");
    }

    #[test]
    fn terminal_codes_are_left_out() {
        let line = "\u{1b}[1;31mERROR\u{1b}[0m\tdisk full\r";
        assert_eq!(plain(line), "ERROR\tdisk full");
        assert_eq!(plain("\u{1b}]0;title\u{7}ready"), "ready");
        assert_eq!(plain("\u{1b}]0;title\u{1b}\\ready"), "ready");
        assert_eq!(plain("cut off \u{1b}[3"), "cut off ");
        assert_eq!(plain("[31m is not a code"), "[31m is not a code");
    }

    #[test]
    fn only_the_newest_lines_are_kept() {
        let mut lines = LogLines::default();
        for number in 0..LogLines::MAX {
            lines.push(number.to_string());
        }
        let mut more = LogLines::default();
        more.push("new".to_owned());
        lines.append(more);
        assert_eq!(lines.len(), LogLines::MAX);
        assert_eq!(lines.iter().next(), Some("1"));
        assert_eq!(lines.iter().last(), Some("new"));
    }
}
