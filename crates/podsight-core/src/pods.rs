use std::time::{Duration, SystemTime};

use k8s_openapi::{
    api::core::v1::{ContainerState, ContainerStateTerminated, ContainerStatus, Pod, PodStatus},
    apimachinery::pkg::apis::meta::v1::Time,
};

/// How long a pod may take to start, stop or recover before that is a problem.
/// Without it, every normal deploy would briefly show up as one.
const PATIENCE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    /// The pod is failing, or takes too long to start or stop.
    NeedsAttention,
    /// Starting or stopping, and still within the normal time.
    Changing,
    /// Running, or finished without an error.
    Healthy,
}

/// What the pod list shows about one pod.
///
/// Only holds what is shown. A whole pod can contain passwords in its
/// environment variables, so it never leaves this crate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PodRow {
    pub name: String,
    pub namespace: String,
    /// The word `kubectl get pods` shows, such as `CrashLoopBackOff`.
    pub status: String,
    pub restarts: u32,
    pub created: Option<SystemTime>,
    /// Missing until the pod is assigned to a node.
    pub node: Option<String>,
    condition: Condition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Condition {
    Fine,
    Failing,
    /// Starting or stopping, which is only a problem when it takes long.
    Changing {
        since: SystemTime,
    },
    /// Running again after a crash. Counts as a problem until it has kept
    /// running for a while, so a crashing pod doesn't jump between groups.
    Recovering {
        since: SystemTime,
    },
}

impl PodRow {
    pub(crate) fn new(pod: &Pod) -> Self {
        let status = pod.status.clone().unwrap_or_default();
        let (reason, restarts) = summarize(pod, &status);
        Self {
            name: pod.metadata.name.clone().unwrap_or_default(),
            namespace: pod.metadata.namespace.clone().unwrap_or_default(),
            condition: condition(pod, &status, &reason),
            status: reason,
            restarts,
            created: pod.metadata.creation_timestamp.as_ref().map(system_time),
            node: pod.spec.as_ref().and_then(|spec| spec.node_name.clone()),
        }
    }

    /// Time alone can change the answer, so ask again now and then.
    pub fn health(&self, now: SystemTime) -> Health {
        let elapsed = |since| now.duration_since(since).unwrap_or_default();
        match self.condition {
            Condition::Changing { since } if elapsed(since) <= PATIENCE => Health::Changing,
            Condition::Recovering { since } if elapsed(since) > PATIENCE => Health::Healthy,
            Condition::Fine => Health::Healthy,
            Condition::Failing | Condition::Changing { .. } | Condition::Recovering { .. } => {
                Health::NeedsAttention
            }
        }
    }

    pub fn needs_attention(&self, now: SystemTime) -> bool {
        self.health(now) == Health::NeedsAttention
    }

    /// The pod's age, short enough for a table.
    pub fn age(&self, now: SystemTime) -> Option<String> {
        Some(age(self.created?, now))
    }
}

/// The status word and restart count, by the same rules as kubectl's
/// `printPod`, so both tools say the same about a pod.
fn summarize(pod: &Pod, status: &PodStatus) -> (String, u32) {
    let mut reason = status
        .reason
        .clone()
        .filter(|reason| !reason.is_empty())
        .or_else(|| status.phase.clone())
        .unwrap_or_else(|| "Unknown".to_owned());
    if status
        .conditions
        .iter()
        .flatten()
        .any(|c| c.type_ == "PodScheduled" && c.reason.as_deref() == Some("SchedulingGated"))
    {
        reason = "SchedulingGated".to_owned();
    }

    let init_specs = pod
        .spec
        .as_ref()
        .and_then(|spec| spec.init_containers.as_deref())
        .unwrap_or_default();
    // Sidecars are init containers that keep running next to the others.
    let is_sidecar = |container: &ContainerStatus| {
        init_specs.iter().any(|spec| {
            spec.name == container.name && spec.restart_policy.as_deref() == Some("Always")
        })
    };
    let mut init_restarts = 0;
    let mut sidecar_restarts = 0;
    let mut initializing = false;
    for (index, container) in status.init_container_statuses.iter().flatten().enumerate() {
        init_restarts += container.restart_count;
        if is_sidecar(container) {
            sidecar_restarts += container.restart_count;
        }
        let state = container.state.clone().unwrap_or_default();
        let sidecar_started = is_sidecar(container) && container.started == Some(true);
        if state.terminated.as_ref().is_some_and(|t| t.exit_code == 0) || sidecar_started {
            continue;
        }
        reason = if let Some(terminated) = &state.terminated {
            format!("Init:{}", exit_reason(terminated))
        } else {
            match waiting_reason(&state) {
                Some(waiting) if waiting != "PodInitializing" => format!("Init:{waiting}"),
                _ => format!("Init:{index}/{}", init_specs.len()),
            }
        };
        initializing = true;
        break;
    }

    let mut restarts = init_restarts;
    if !initializing || is_true(status, "Initialized") {
        restarts = sidecar_restarts;
        let mut has_running = false;
        for container in status.container_statuses.iter().flatten().rev() {
            restarts += container.restart_count;
            let state = container.state.clone().unwrap_or_default();
            if let Some(waiting) = waiting_reason(&state) {
                reason = waiting.to_owned();
            } else if let Some(terminated) = &state.terminated {
                reason = exit_reason(terminated);
            } else if container.ready && state.running.is_some() {
                has_running = true;
            }
        }
        if reason == "Completed" && has_running {
            reason = if is_true(status, "Ready") {
                "Running".to_owned()
            } else {
                "NotReady".to_owned()
            };
        }
    }

    if pod.metadata.deletion_timestamp.is_some() {
        if status.reason.as_deref() == Some("NodeLost") {
            reason = "Unknown".to_owned();
        } else if !matches!(status.phase.as_deref(), Some("Succeeded" | "Failed")) {
            reason = "Terminating".to_owned();
        }
    }
    (reason, u32::try_from(restarts).unwrap_or_default())
}

fn condition(pod: &Pod, status: &PodStatus, reason: &str) -> Condition {
    let created = pod.metadata.creation_timestamp.as_ref().map(system_time);
    let changing = |since: Option<SystemTime>| Condition::Changing {
        since: since.unwrap_or(SystemTime::UNIX_EPOCH),
    };

    match status.phase.as_deref() {
        Some("Succeeded") => return Condition::Fine,
        Some("Failed") => return Condition::Failing,
        _ => {}
    }
    if reason == "Unknown" {
        return Condition::Failing;
    }
    // Set to the moment the pod should be gone, so after its grace period.
    if let Some(deadline) = &pod.metadata.deletion_timestamp {
        return changing(Some(system_time(deadline)));
    }

    let containers = || {
        let init = status.init_container_statuses.iter().flatten();
        init.chain(status.container_statuses.iter().flatten())
    };
    let is_failing = |container: &ContainerStatus| {
        let Some(state) = &container.state else {
            return false;
        };
        let cannot_start = waiting_reason(state)
            .is_some_and(|reason| !matches!(reason, "ContainerCreating" | "PodInitializing"));
        cannot_start || state.terminated.as_ref().is_some_and(|t| t.exit_code != 0)
    };
    if containers().any(is_failing) {
        return Condition::Failing;
    }

    let restarted_after_crash = |container: &ContainerStatus| {
        let crashed = container
            .last_state
            .as_ref()?
            .terminated
            .as_ref()?
            .exit_code
            != 0;
        let started = container
            .state
            .as_ref()?
            .running
            .as_ref()?
            .started_at
            .as_ref();
        crashed.then_some(system_time(started?))
    };
    if !is_true(status, "Ready") {
        let since = status
            .conditions
            .iter()
            .flatten()
            .find(|c| c.type_ == "Ready")
            .and_then(|c| c.last_transition_time.as_ref())
            .map(system_time);
        return changing(since.or(created));
    }
    match containers().filter_map(restarted_after_crash).max() {
        Some(since) => Condition::Recovering { since },
        None => Condition::Fine,
    }
}

fn is_true(status: &PodStatus, condition: &str) -> bool {
    let conditions = status.conditions.iter().flatten();
    conditions
        .into_iter()
        .any(|c| c.type_ == condition && c.status == "True")
}

pub(crate) fn waiting_reason(state: &ContainerState) -> Option<&str> {
    let reason = state.waiting.as_ref()?.reason.as_deref()?;
    (!reason.is_empty()).then_some(reason)
}

pub(crate) fn exit_reason(terminated: &ContainerStateTerminated) -> String {
    match (terminated.reason.as_deref(), terminated.signal) {
        (Some(reason), _) if !reason.is_empty() => reason.to_owned(),
        (_, Some(signal)) if signal != 0 => format!("Signal:{signal}"),
        _ => format!("ExitCode:{}", terminated.exit_code),
    }
}

/// How long ago something was, in one unit.
pub(crate) fn age(since: SystemTime, now: SystemTime) -> String {
    let minutes = now.duration_since(since).unwrap_or_default().as_secs() / 60;
    let hours = minutes / 60;
    match (minutes, hours) {
        (0, _) => "<1m".to_owned(),
        (_, 0) => format!("{minutes}m"),
        (_, 1..48) => format!("{hours}h"),
        _ => format!("{}d", hours / 24),
    }
}

pub(crate) fn system_time(time: &Time) -> SystemTime {
    time.0.into()
}

#[cfg(test)]
mod tests {
    use k8s_openapi::serde_json::{self, Value, json};

    use super::*;

    /// When every test pod was created.
    const CREATED: &str = "2026-01-01T12:00:00Z";

    fn row(spec: Value, status: Value) -> PodRow {
        row_with(json!({}), spec, status)
    }

    fn row_with(extra: Value, spec: Value, status: Value) -> PodRow {
        let mut metadata =
            json!({ "name": "web", "namespace": "shop", "creationTimestamp": CREATED });
        for (key, value) in extra.as_object().expect("an object") {
            metadata[key] = value.clone();
        }
        let pod = json!({ "metadata": metadata, "spec": spec, "status": status });
        PodRow::new(&serde_json::from_value::<Pod>(pod).expect("a valid pod"))
    }

    fn after(seconds: u64) -> SystemTime {
        let created: Time = serde_json::from_value(json!(CREATED)).expect("a time");
        system_time(&created) + Duration::from_secs(seconds)
    }

    fn container(state: Value) -> Value {
        json!({ "name": "app", "image": "", "imageID": "", "ready": false, "restartCount": 0, "state": state })
    }

    fn ready(is_ready: bool) -> Value {
        let status = if is_ready { "True" } else { "False" };
        json!([{ "type": "Ready", "status": status, "lastTransitionTime": CREATED }])
    }

    #[test]
    fn a_running_pod_is_healthy() {
        let mut app = container(json!({ "running": { "startedAt": CREATED } }));
        app["ready"] = json!(true);
        app["restartCount"] = json!(2);
        let row = row(
            json!({ "containers": [], "nodeName": "worker" }),
            json!({ "phase": "Running", "conditions": ready(true), "containerStatuses": [app] }),
        );

        assert_eq!((row.name.as_str(), row.namespace.as_str()), ("web", "shop"));
        assert_eq!((row.status.as_str(), row.restarts), ("Running", 2));
        assert_eq!(row.node.as_deref(), Some("worker"));
        assert!(!row.needs_attention(after(0)));
        assert!(!row.needs_attention(after(9999)));
    }

    #[test]
    fn containers_that_cannot_run_need_attention_at_once() {
        let failures = [
            (
                json!({ "waiting": { "reason": "CrashLoopBackOff" } }),
                "CrashLoopBackOff",
            ),
            (
                json!({ "waiting": { "reason": "ImagePullBackOff" } }),
                "ImagePullBackOff",
            ),
            (
                json!({ "terminated": { "exitCode": 1, "reason": "Error" } }),
                "Error",
            ),
            (
                json!({ "terminated": { "exitCode": 137, "reason": "OOMKilled" } }),
                "OOMKilled",
            ),
            (json!({ "terminated": { "exitCode": 3 } }), "ExitCode:3"),
        ];
        for (state, status) in failures {
            let row = row(
                json!({ "containers": [] }),
                json!({ "phase": "Running", "conditions": ready(false), "containerStatuses": [container(state)] }),
            );
            assert_eq!(row.status, status);
            assert!(row.needs_attention(after(0)), "{status}");
        }
    }

    #[test]
    fn a_starting_pod_gets_a_minute() {
        let creating = container(json!({ "waiting": { "reason": "ContainerCreating" } }));
        let starting = [
            (json!({ "phase": "Pending" }), "Pending"),
            (
                json!({ "phase": "Pending", "conditions": ready(false), "containerStatuses": [creating] }),
                "ContainerCreating",
            ),
            (
                json!({ "phase": "Running", "conditions": ready(false),
                    "containerStatuses": [container(json!({ "running": { "startedAt": CREATED } }))] }),
                "Running",
            ),
        ];
        for (state, status) in starting {
            let row = row(json!({ "containers": [] }), state);
            assert_eq!(row.status, status);
            assert!(!row.needs_attention(after(60)), "{status}");
            assert!(row.needs_attention(after(61)), "{status}");
        }
    }

    #[test]
    fn a_restarted_pod_must_keep_running_for_a_minute() {
        let mut app = container(json!({ "running": { "startedAt": "2026-01-01T12:10:00Z" } }));
        app["ready"] = json!(true);
        app["lastState"] = json!({ "terminated": { "exitCode": 1 } });
        let row = row(
            json!({ "containers": [] }),
            json!({ "phase": "Running", "conditions": ready(true), "containerStatuses": [app] }),
        );

        assert_eq!(row.status, "Running");
        assert!(row.needs_attention(after(660)));
        assert!(!row.needs_attention(after(661)));
    }

    #[test]
    fn finished_pods_are_healthy_only_when_they_succeeded() {
        let done = |phase: &str, code: i32, reason: &str| {
            let state = json!({ "terminated": { "exitCode": code, "reason": reason } });
            row(
                json!({ "containers": [] }),
                json!({ "phase": phase, "conditions": ready(false), "containerStatuses": [container(state)] }),
            )
        };
        let completed = done("Succeeded", 0, "Completed");
        assert_eq!(completed.status, "Completed");
        assert!(!completed.needs_attention(after(9999)));

        let failed = done("Failed", 1, "Error");
        assert_eq!(failed.status, "Error");
        assert!(failed.needs_attention(after(0)));

        let evicted = row(
            json!({ "containers": [] }),
            json!({ "phase": "Failed", "reason": "Evicted" }),
        );
        assert_eq!(evicted.status, "Evicted");
        assert!(evicted.needs_attention(after(0)));
    }

    #[test]
    fn init_containers_show_their_progress_or_failure() {
        let spec = json!({ "containers": [], "initContainers": [{ "name": "app" }, { "name": "second" }] });
        let with_init = |state: Value| {
            row(
                spec.clone(),
                json!({ "phase": "Pending", "conditions": ready(false), "initContainerStatuses": [container(state)] }),
            )
        };
        let running = with_init(json!({ "running": {} }));
        assert_eq!(running.status, "Init:0/2");
        assert!(!running.needs_attention(after(60)));

        let failing = with_init(json!({ "waiting": { "reason": "CrashLoopBackOff" } }));
        assert_eq!(failing.status, "Init:CrashLoopBackOff");
        assert!(failing.needs_attention(after(0)));
    }

    #[test]
    fn a_running_sidecar_does_not_count_as_initializing() {
        let mut sidecar = container(json!({ "running": { "startedAt": CREATED } }));
        sidecar["started"] = json!(true);
        sidecar["restartCount"] = json!(3);
        let mut app = container(json!({ "running": { "startedAt": CREATED } }));
        app["ready"] = json!(true);
        let row = row(
            json!({ "containers": [], "initContainers": [{ "name": "app", "restartPolicy": "Always" }] }),
            json!({ "phase": "Running", "conditions": ready(true),
                "initContainerStatuses": [sidecar], "containerStatuses": [app] }),
        );

        assert_eq!((row.status.as_str(), row.restarts), ("Running", 3));
        assert!(!row.needs_attention(after(9999)));
    }

    #[test]
    fn a_pod_that_does_not_stop_in_time_needs_attention() {
        let row = row_with(
            json!({ "deletionTimestamp": "2026-01-01T12:00:30Z" }),
            json!({ "containers": [] }),
            json!({ "phase": "Running", "conditions": ready(true) }),
        );

        assert_eq!(row.status, "Terminating");
        assert!(!row.needs_attention(after(90)));
        assert!(row.needs_attention(after(91)));
    }

    #[test]
    fn ages_are_short() {
        let row = row(json!({ "containers": [] }), json!({}));
        let ages = [
            (0, "<1m"),
            (59, "<1m"),
            (60, "1m"),
            (3599, "59m"),
            (3600, "1h"),
            (47 * 3600, "47h"),
            (48 * 3600, "2d"),
        ];
        for (seconds, age) in ages {
            assert_eq!(row.age(after(seconds)).as_deref(), Some(age));
        }
        // The cluster's clock can be ahead of this computer's.
        assert_eq!(
            row.age(after(0) - Duration::from_secs(5)).as_deref(),
            Some("<1m")
        );
    }

    #[test]
    fn environment_variables_never_reach_a_row() {
        let row = row(
            json!({ "containers": [{ "name": "app", "env": [{ "name": "PASSWORD", "value": "fake-secret" }] }] }),
            json!({ "phase": "Running" }),
        );
        assert!(!format!("{row:?}").contains("fake-secret"));
    }
}
