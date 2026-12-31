//! How workloads and nodes are doing, in plain words.
//!
//! The rules follow what a real cluster reports. `kubectl` shows the same
//! numbers, but leaves it to the user to see what is wrong with them: during an
//! update that is stuck, a Deployment has all the pods it needs, 3 of 3.

use std::time::{Duration, SystemTime};

use k8s_openapi::serde_json::Value;

use crate::{
    Explanation, Health, ResourceKind, health::State, releases::status_text, resources::time,
};

/// Of a resource whose kind has a health.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    /// A few words, such as `Partly ready`.
    pub text: String,
    state: State,
    explanation: Option<Explanation>,
}

impl Status {
    /// Time alone can change the answer, so ask again now and then.
    pub fn health(&self, now: SystemTime) -> Health {
        self.state.health(now)
    }

    /// What is wrong, if anything is.
    pub fn explanation(&self, now: SystemTime) -> Option<&Explanation> {
        let is_wrong = self.health(now) == Health::NeedsAttention;
        self.explanation.as_ref().filter(|_| is_wrong)
    }

    fn fine(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            state: State::Fine,
            explanation: None,
        }
    }

    fn new(text: &str, state: State, explanation: Explanation) -> Self {
        Self {
            text: text.to_owned(),
            state,
            explanation: Some(explanation),
        }
    }

    pub(crate) fn of(kind: &ResourceKind, object: &Value) -> Option<Self> {
        let object = Object(object);
        Some(match &*kind.key() {
            "deployments.apps" => pods_of(&object, Workload::Deployment),
            "statefulsets.apps" => pods_of(&object, Workload::StatefulSet),
            "daemonsets.apps" => pods_of(&object, Workload::DaemonSet),
            "replicasets.apps" => pods_of(&object, Workload::ReplicaSet),
            "jobs.batch" => job(&object),
            "cronjobs.batch" => cron_job(&object),
            "nodes" => node(&object),
            "releases.helm.sh" => release(&object),
            _ => return None,
        })
    }
}

/// The kinds that [`Status::of`] knows.
pub(crate) const WITH_HEALTH: [&str; 8] = [
    "deployments.apps",
    "statefulsets.apps",
    "daemonsets.apps",
    "replicasets.apps",
    "jobs.batch",
    "cronjobs.batch",
    "nodes",
    "releases.helm.sh",
];

/// How much longer than other things Helm may take. It can wait until everything
/// works, by default for 5 minutes.
const HELM_WAITS: Duration = Duration::from_secs(4 * 60);

struct Object<'a>(&'a Value);

impl<'a> Object<'a> {
    fn count(&self, path: &str) -> Option<u64> {
        self.0.pointer(path)?.as_u64()
    }

    fn is_true(&self, path: &str) -> bool {
        self.0.pointer(path).and_then(Value::as_bool) == Some(true)
    }

    fn text(&self, path: &str) -> Option<&'a str> {
        self.0.pointer(path)?.as_str()
    }

    fn condition(&self, kind: &str) -> Option<Object<'a>> {
        let conditions = self.0.pointer("/status/conditions")?.as_array()?;
        let mut conditions = conditions.iter().map(Object);
        conditions.find(|condition| condition.text("/type") == Some(kind))
    }

    /// What Kubernetes says about a condition that is true.
    fn problem(&self, kind: &str) -> Option<String> {
        let condition = self.condition(kind)?;
        let is_true = condition.text("/status") == Some("True");
        is_true.then(|| sentence(condition.text("/message").unwrap_or_default()))
    }

    /// When the status last changed. Not every kind says so itself, but
    /// Kubernetes notes for each part of an object who changed it and when.
    fn changed(&self) -> SystemTime {
        let managers = self.0.pointer("/metadata/managedFields");
        let managers = managers.and_then(Value::as_array).into_iter().flatten();
        let of_status = managers
            .map(Object)
            .filter(|manager| manager.text("/subresource") == Some("status"))
            .filter_map(|manager| time(manager.text("/time")?));
        let created = || time(self.text("/metadata/creationTimestamp")?);
        let changed = of_status.max().or_else(created);
        changed.unwrap_or(SystemTime::UNIX_EPOCH)
    }
}

fn sentence(text: &str) -> String {
    let mut letters = text.trim().chars();
    let first = letters.next().map(|first| first.to_uppercase());
    let mut text: String = first.into_iter().flatten().chain(letters).collect();
    if !text.is_empty() && !text.ends_with(['.', '!', '?']) {
        text.push('.');
    }
    text
}

fn explanation(
    title: impl Into<String>,
    cause: impl Into<String>,
    next_step: impl Into<String>,
) -> Explanation {
    Explanation {
        title: title.into(),
        cause: cause.into(),
        next_step: next_step.into(),
        logs: None,
    }
}

/// Of a release of Helm. What it says is about Helm's own work. The resources can
/// still break later.
fn release(object: &Object) -> Status {
    let status = object.text("/status").unwrap_or_default();
    let text = status_text(status);
    let of = |path: &str| object.text(path).unwrap_or_default();
    let (name, namespace) = (of("/metadata/name"), of("/metadata/namespace"));
    let revision = object.count("/revision").unwrap_or(0);
    let work = match status {
        "pending-install" => "an install",
        "pending-rollback" => "a rollback",
        "uninstalling" => "an uninstall",
        _ if revision == 1 => "an install",
        _ => "an upgrade",
    };
    // Helm can only go back to something that worked.
    let go_back = match object.count("/deployed") {
        Some(good) => format!("go back with: helm rollback {name} {good} -n {namespace}"),
        None => format!("remove it with: helm uninstall {name} -n {namespace}"),
    };
    match status {
        "failed" => {
            let resources = if revision == 1 {
                "Some of the resources below can be missing."
            } else {
                "Some of the resources below can be from the new version and some from the old one."
            };
            let message = of("/description");
            // What the versions of Helm say when it waited in vain.
            let is_late = ["context deadline exceeded", "timed out waiting"]
                .iter()
                .any(|text| message.contains(text));
            let (cause, solve) = if is_late {
                (
                    "Not everything in it was ready in time. Helm only waits for a while, \
                     usually 5 minutes."
                        .to_owned(),
                    "Open the workloads to see why they are not ready.",
                )
            } else {
                (sentence(message), "Solve the cause.")
            };
            let next_step = format!("{resources} {solve} Then run Helm again, or {go_back}");
            let title = format!("Helm could not finish {work}");
            let explanation = explanation(title, cause, next_step);
            Status::new(text, State::Failing, explanation)
        }
        "pending-install" | "pending-upgrade" | "pending-rollback" | "uninstalling" => {
            let next_step = format!(
                "Make sure that nobody is still running Helm for this release, for example in \
                 CI. Then {go_back}"
            );
            let explanation = explanation(
                format!("Helm started {work} and never finished it"),
                "This happens when Helm itself is stopped halfway. It then refuses the next \
                 upgrade, because it thinks that this one is still going on.",
                next_step,
            );
            let started = time(of("/changed")).unwrap_or(SystemTime::UNIX_EPOCH);
            let since = started + HELM_WAITS;
            Status::new(text, State::Changing { since }, explanation)
        }
        _ => Status::fine(text),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Workload {
    Deployment,
    StatefulSet,
    DaemonSet,
    ReplicaSet,
}

fn pods_of(object: &Object, workload: Workload) -> Status {
    let count = |path: &str| object.count(path).unwrap_or(0);
    let (wanted, ready) = if workload == Workload::DaemonSet {
        (
            count("/status/desiredNumberScheduled"),
            count("/status/numberReady"),
        )
    } else {
        // Kubernetes fills this in, so the usual value is only a fallback.
        let wanted = object.count("/spec/replicas").unwrap_or(1);
        (wanted, count("/status/readyReplicas"))
    };
    if let Some(message) = object.problem("ReplicaFailure") {
        let next_step = "Kubernetes refuses the pods before they exist, so there are no pods to look \
            at. Often a limit of the namespace (a ResourceQuota) is reached, or a rule forbids \
            something in the pods.";
        let explanation = explanation("Kubernetes cannot create its pods", message, next_step);
        return Status::new("Cannot create pods", State::Failing, explanation);
    }
    if wanted == 0 {
        return Status::fine(match workload {
            Workload::DaemonSet => "No matching nodes",
            _ => "Scaled to 0",
        });
    }

    let gave_up = object.condition("Progressing");
    let gave_up = gave_up.is_some_and(|condition| condition.text("/status") == Some("False"));
    let state = if gave_up {
        State::Failing
    } else {
        State::Changing {
            since: object.changed(),
        }
    };
    let look = "Look at its pods. The details of the ones that need attention say what is wrong.";

    // The other kinds can be told to wait with an update until someone deletes
    // a pod, and that doesn't need attention.
    if workload == Workload::Deployment {
        let updated = count("/status/updatedReplicas");
        let old = count("/status/replicas").saturating_sub(updated);
        if updated < wanted || old > 0 {
            if object.is_true("/spec/paused") && ready >= wanted {
                return Status::fine("Paused");
            }
            let mut cause = "The pods of the new version do not become ready".to_owned();
            if old > 0 && ready > 0 {
                let pods = if old == 1 {
                    "1 pod"
                } else {
                    &format!("{old} pods")
                };
                cause = format!("{cause}, so Kubernetes keeps {pods} of the old version");
            }
            let (text, title) = if gave_up {
                ("Update is stuck", "The update is stuck")
            } else {
                ("Updating", "The update takes long")
            };
            return Status::new(text, state, explanation(title, format!("{cause}."), look));
        }
    }
    if ready >= wanted {
        return Status::fine("Ready");
    }
    let missing = wanted - ready;
    let title = match (ready, missing) {
        (0, 1) => "Its pod is not ready".to_owned(),
        (0, _) => format!("None of its {wanted} pods is ready"),
        (_, 1) => format!("1 of {wanted} pods is not ready"),
        _ => format!("{missing} of {wanted} pods are not ready"),
    };
    let waits = workload == Workload::StatefulSet && count("/status/replicas") < wanted;
    let cause = if waits {
        "The pods of a StatefulSet start one after the other. Each one waits until the one \
        before it is ready."
    } else {
        "A pod is ready once its containers run and pass their checks."
    };
    let text = if ready == 0 {
        "Not ready"
    } else {
        "Partly ready"
    };
    Status::new(text, state, explanation(title, cause, look))
}

fn job(object: &Object) -> Status {
    let count = |path: &str| object.count(path).unwrap_or(0);
    let limit = object.count("/spec/backoffLimit").unwrap_or(6);
    let look = "Read the logs of its pods, if they are still there.";
    if object.problem("Complete").is_some() {
        return Status::fine("Finished");
    }
    if let Some(message) = object.problem("Failed") {
        let failed = object.condition("Failed");
        let cause = match failed.and_then(|failed| failed.text("/reason")) {
            Some("BackoffLimitExceeded") if limit == 0 => {
                "Its pod failed, and the Job allows no second attempt.".to_owned()
            }
            Some("BackoffLimitExceeded") => {
                "Its pods kept failing, so Kubernetes stopped trying.".to_owned()
            }
            Some("DeadlineExceeded") => match object.count("/spec/activeDeadlineSeconds") {
                Some(most) => format!("It took longer than the {most} seconds that it may take."),
                None => message,
            },
            _ => message,
        };
        let explanation = explanation("The Job failed", cause, look);
        return Status::new("Failed", State::Failing, explanation);
    }
    if object.is_true("/spec/suspend") {
        return Status::fine("Suspended");
    }
    let failed = count("/status/failed");
    if failed > 0 {
        let title = if failed == 1 {
            "One of its pods failed".to_owned()
        } else {
            format!("{failed} of its pods failed")
        };
        let cause = format!(
            "Kubernetes starts another one each time, until more than {limit} have failed."
        );
        return Status::new("Retrying", State::Failing, explanation(title, cause, look));
    }
    let active = count("/status/active");
    let since = object.changed();
    if active == 0 {
        let cause = "Kubernetes has not created a pod for it yet.";
        let explanation = explanation("The Job has not started", cause, "Look at its events.");
        return Status::new("Starting", State::Changing { since }, explanation);
    }
    // Older versions don't say how many are ready.
    if object.count("/status/ready") == Some(0) {
        let look = "Look at its pods. Their details say what is wrong.";
        let explanation = explanation("Its pod does not start", "None of its pods runs.", look);
        return Status::new("Starting", State::Changing { since }, explanation);
    }
    Status::fine("Running")
}

fn cron_job(object: &Object) -> Status {
    if object.is_true("/spec/suspend") {
        return Status::fine("Suspended");
    }
    let active = object.0.pointer("/status/active").and_then(Value::as_array);
    if active.is_some_and(|active| !active.is_empty()) {
        return Status::fine("Running");
    }
    let last = |path| time(object.text(path)?);
    let started = last("/status/lastScheduleTime");
    // Nothing is running anymore, so the last one should have succeeded since.
    if started > last("/status/lastSuccessfulTime") {
        let explanation = explanation(
            "The last run did not succeed",
            "It started on time, but it failed or was stopped before it finished.",
            "Look at its Jobs. The details of the last one say why.",
        );
        return Status::new("Last run failed", State::Failing, explanation);
    }
    Status::fine("Scheduled")
}

/// A node reports these itself.
const SHORTAGES: [(&str, &str, &str, &str, &str); 4] = [
    (
        "DiskPressure",
        "Low on disk space",
        "The node is low on disk space",
        "Until there is more, Kubernetes stops pods on this node and starts no new ones.",
        "Free some space on the node, or give it a bigger disk. Old images and logs often take \
        the most.",
    ),
    (
        "MemoryPressure",
        "Low on memory",
        "The node is low on memory",
        "Until there is more, Kubernetes stops pods on this node to free some.",
        "Find the pods on this node that use the most memory. Give them a limit, or move some to \
        another node.",
    ),
    (
        "PIDPressure",
        "Too many processes",
        "The node runs too many processes",
        "Until there are fewer, Kubernetes stops pods on this node.",
        "Find the pod that starts so many processes. It often is one that never cleans up after \
        itself.",
    ),
    (
        "NetworkUnavailable",
        "No network",
        "The network of the node is not set up",
        "Pods on this node cannot reach the others.",
        "Look at the pods of the network plugin. They usually run in the namespace kube-system.",
    ),
];

fn node(object: &Object) -> Status {
    let ready = object.condition("Ready");
    let answer = ready.as_ref().and_then(|ready| ready.text("/status"));
    if answer != Some("True") {
        let reason = ready.as_ref().and_then(|ready| ready.text("/message"));
        // The control plane fills this in when a node stops reporting.
        if answer == Some("Unknown") {
            let explanation = explanation(
                "The node does not report anymore",
                "It may be switched off, or cut off from the network. After about five minutes, \
                Kubernetes starts its pods on other nodes, if they can run there.",
                "Check that the machine runs and can reach the control plane of the cluster.",
            );
            return Status::new("Not reachable", State::Failing, explanation);
        }
        let since = ready.and_then(|ready| time(ready.text("/lastTransitionTime")?));
        let since = since.unwrap_or_else(|| object.changed());
        let explanation = explanation(
            "The node cannot run pods",
            reason.map_or_else(|| "It has not said why.".to_owned(), sentence),
            "Look at the pods in the namespace kube-system on this node, and at the logs of the \
            kubelet on the machine itself.",
        );
        return Status::new("Not ready", State::Changing { since }, explanation);
    }
    for (kind, text, title, cause, next_step) in SHORTAGES {
        if object.problem(kind).is_some() {
            let explanation = explanation(title, cause, next_step);
            return Status::new(text, State::Failing, explanation);
        }
    }
    // Someone did this on purpose, with `kubectl cordon` or `drain`.
    if object.is_true("/spec/unschedulable") {
        return Status::fine("Ready, no new pods");
    }
    Status::fine("Ready")
}

#[cfg(test)]
mod release_tests {
    use k8s_openapi::serde_json::json;

    use super::*;

    fn explain(object: Value) -> Explanation {
        let kind = ResourceKind::release();
        let status = Status::of(&kind, &object).expect("a status");
        let explanation = status.explanation(SystemTime::now());
        explanation.expect("an explanation").clone()
    }

    #[test]
    fn helm_says_too_little_when_it_waited_in_vain() {
        let failed = |description: &str| {
            json!({
                "metadata": { "name": "web", "namespace": "shop" },
                "status": "failed",
                "description": description,
                "revision": 1,
            })
        };
        let explanation = explain(failed("Release \"web\" failed: context deadline exceeded"));
        assert_eq!(explanation.title, "Helm could not finish an install");
        assert!(
            explanation
                .cause
                .starts_with("Not everything in it was ready")
        );
        let command = "remove it with: helm uninstall web -n shop";
        assert!(explanation.next_step.ends_with(command));
        assert_eq!(explain(failed("no such chart")).cause, "No such chart.");
    }

    #[test]
    fn a_stuck_upgrade_is_in_the_way() {
        let explanation = explain(json!({
            "metadata": { "name": "web", "namespace": "shop" },
            "status": "pending-upgrade",
            "changed": "2026-01-01T00:00:00Z",
            "revision": 4,
            "deployed": 3,
        }));
        assert_eq!(
            explanation.title,
            "Helm started an upgrade and never finished it"
        );
        let command = "go back with: helm rollback web 3 -n shop";
        assert!(explanation.next_step.ends_with(command));
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use k8s_openapi::serde_json::json;

    use super::*;

    const THEN: &str = "2026-01-01T12:00:00Z";

    fn status(key: &str, spec: Value, status: Value) -> Status {
        let (plural, group) = key.split_once('.').unwrap_or((key, ""));
        let kind = ResourceKind::new(group, "v1", plural, "", true);
        assert!(kind.has_health());
        let object = json!({
            "metadata": {
                "name": "web",
                "creationTimestamp": "2025-01-01T00:00:00Z",
                "managedFields": [
                    { "manager": "kubectl", "time": "2025-06-01T00:00:00Z" },
                    { "manager": "controller", "subresource": "status", "time": THEN },
                ],
            },
            "spec": spec,
            "status": status,
        });
        Status::of(&kind, &object).expect("a status")
    }

    /// The status some seconds after it last changed, with the title of what
    /// is wrong.
    fn after(status: &Status, seconds: u64) -> (&str, Health, &str) {
        let now = time(THEN).expect("a time") + Duration::from_secs(seconds);
        let title = status.explanation(now).map_or("", |it| &it.title);
        (&status.text, status.health(now), title)
    }

    fn condition(kind: &str, status: &str) -> Value {
        json!({ "type": kind, "status": status, "message": "words", "lastTransitionTime": THEN })
    }

    #[test]
    fn a_normal_restart_is_not_a_problem() {
        for key in ["deployments.apps", "statefulsets.apps", "replicasets.apps"] {
            let some = |ready: u64| {
                let counts = json!({ "replicas": 3, "updatedReplicas": 3, "readyReplicas": ready });
                status(key, json!({ "replicas": 3 }), counts)
            };
            let fine = ("Ready", Health::Healthy, "");
            assert_eq!(after(&some(3), 1000), fine);
            assert_eq!(after(&some(2), 5), ("Partly ready", Health::Changing, ""));
            assert_eq!(
                after(&some(2), 100),
                (
                    "Partly ready",
                    Health::NeedsAttention,
                    "1 of 3 pods is not ready"
                )
            );
            assert_eq!(after(&some(1), 100).2, "2 of 3 pods are not ready");
            assert_eq!(after(&some(0), 100).0, "Not ready");
            assert_eq!(after(&some(0), 100).2, "None of its 3 pods is ready");
            let none = status(key, json!({ "replicas": 0 }), json!({}));
            assert_eq!(after(&none, 1000), ("Scaled to 0", Health::Healthy, ""));
        }
    }

    #[test]
    fn a_daemon_set_wants_a_pod_on_each_node() {
        let on = |nodes: u64, ready: u64| {
            let counts = json!({ "desiredNumberScheduled": nodes, "numberReady": ready });
            status("daemonsets.apps", json!({}), counts)
        };
        assert_eq!(after(&on(2, 2), 100).0, "Ready");
        assert_eq!(after(&on(1, 0), 100).2, "Its pod is not ready");
        assert_eq!(after(&on(0, 0), 100).0, "No matching nodes");
    }

    #[test]
    fn a_stuck_update_has_all_the_pods_it_needs() {
        let update = |spec: Value, progressing: &str| {
            let counts = json!({
                "replicas": 4, "updatedReplicas": 1, "readyReplicas": 3,
                "conditions": [condition("Progressing", progressing)],
            });
            status("deployments.apps", spec, counts)
        };
        let stuck = update(json!({ "replicas": 3 }), "False");
        let title = "The update is stuck";
        assert_eq!(
            after(&stuck, 0),
            ("Update is stuck", Health::NeedsAttention, title)
        );
        assert_eq!(
            stuck.explanation.expect("one").cause,
            "The pods of the new version do not become ready, so Kubernetes keeps 3 pods of the \
            old version."
        );
        let busy = update(json!({ "replicas": 3 }), "True");
        assert_eq!(after(&busy, 5), ("Updating", Health::Changing, ""));
        assert_eq!(after(&busy, 100).2, "The update takes long");
        let paused = update(json!({ "replicas": 3, "paused": true }), "True");
        assert_eq!(after(&paused, 1000), ("Paused", Health::Healthy, ""));
    }

    #[test]
    fn pods_that_are_refused_are_explained() {
        let counts = json!({ "conditions": [condition("ReplicaFailure", "True")] });
        let refused = status("deployments.apps", json!({ "replicas": 2 }), counts);
        assert_eq!(after(&refused, 0).0, "Cannot create pods");
        assert_eq!(refused.explanation.expect("one").cause, "Words.");
    }

    #[test]
    fn jobs_end_well_or_not() {
        let job = |counts: Value| status("jobs.batch", json!({ "backoffLimit": 2 }), counts);
        let ended = |kind: &str| json!({ "failed": 1, "conditions": [condition(kind, "True")] });
        let fine = |text| (text, Health::Healthy, "");
        assert_eq!(after(&job(ended("Complete")), 1000), fine("Finished"));
        assert_eq!(
            after(&job(ended("Failed")), 0),
            ("Failed", Health::NeedsAttention, "The Job failed")
        );
        let running = job(json!({ "active": 1, "ready": 1 }));
        assert_eq!(after(&running, 1000), fine("Running"));
        let retrying = job(json!({ "active": 1, "ready": 1, "failed": 2 }));
        assert_eq!(
            after(&retrying, 0),
            ("Retrying", Health::NeedsAttention, "2 of its pods failed")
        );
        let starting = job(json!({ "active": 1, "ready": 0 }));
        assert_eq!(after(&starting, 5), ("Starting", Health::Changing, ""));
        assert_eq!(after(&starting, 100).2, "Its pod does not start");
        assert_eq!(after(&job(json!({})), 100).2, "The Job has not started");
    }

    #[test]
    fn a_cron_job_is_as_good_as_its_last_run() {
        let cron = |status_of: Value| status("cronjobs.batch", json!({}), status_of);
        let (early, late) = ("2026-01-01T10:00:00Z", "2026-01-01T11:00:00Z");
        let text = |status_of: Value| after(&cron(status_of), 0).0.to_owned();
        assert_eq!(text(json!({})), "Scheduled");
        let good = json!({ "lastScheduleTime": early, "lastSuccessfulTime": late });
        assert_eq!(text(good), "Scheduled");
        let bad = json!({ "lastScheduleTime": late, "lastSuccessfulTime": early });
        assert_eq!(text(bad.clone()), "Last run failed");
        assert_eq!(text(json!({ "lastScheduleTime": late })), "Last run failed");
        let mut busy = bad;
        busy["active"] = json!([{ "name": "web-1" }]);
        assert_eq!(text(busy), "Running");
    }

    #[test]
    fn nodes_say_what_they_lack() {
        let node = |spec: Value, conditions: &[Value]| {
            status("nodes", spec, json!({ "conditions": conditions }))
        };
        let ready = condition("Ready", "True");
        let fine = node(
            json!({}),
            &[condition("DiskPressure", "False"), ready.clone()],
        );
        assert_eq!(after(&fine, 1000), ("Ready", Health::Healthy, ""));
        let closed = node(
            json!({ "unschedulable": true }),
            std::slice::from_ref(&ready),
        );
        assert_eq!(
            after(&closed, 0),
            ("Ready, no new pods", Health::Healthy, "")
        );
        let full = node(json!({}), &[condition("DiskPressure", "True"), ready]);
        assert_eq!(after(&full, 0).0, "Low on disk space");
        let gone = node(json!({}), &[condition("Ready", "Unknown")]);
        assert_eq!(after(&gone, 0).1, Health::NeedsAttention);
        let new = node(json!({}), &[condition("Ready", "False")]);
        assert_eq!(after(&new, 5).1, Health::Changing);
        assert_eq!(after(&new, 100).2, "The node cannot run pods");
    }
}
