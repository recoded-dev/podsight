use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use crate::{
    Container, ContainerRole, ContainerState, Exit, Health, PodDetails, PodEvent, newest_first,
};

/// Why a pod has a problem, for someone who doesn't know Kubernetes well.
#[derive(Clone, Debug, PartialEq)]
pub struct Explanation {
    pub title: String,
    pub cause: String,
    pub next_step: String,
    /// The output that says more.
    pub logs: Option<LogsHint>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogsHint {
    pub container: String,
    /// From before the container was started again.
    pub is_previous: bool,
}

/// Returns `None` if nothing is wrong, or if it is too early to tell.
///
/// A cause that PodSight doesn't know is explained in Kubernetes' own words. It
/// never guesses, because a wrong explanation costs more time than none.
pub fn explain(pod: &PodDetails, events: &[Arc<PodEvent>], now: SystemTime) -> Option<Explanation> {
    let health = pod.row.health(now);
    if health == Health::Healthy {
        return None;
    }
    let find = |explain: &dyn Fn(&Container) -> Option<Explanation>| {
        pod.containers.iter().find_map(explain)
    };
    scheduling(pod)
        .or_else(|| find(&|container| image(container, events)))
        .or_else(|| find(&|container| config(container)))
        .or_else(|| find(&|container| crash(container, events)))
        // These can be normal for a moment.
        .or_else(|| {
            let is_late = health == Health::NeedsAttention;
            is_late
                .then(|| find(&|container| not_ready(container, events)))
                .flatten()
        })
        .or_else(|| {
            let is_late = health == Health::NeedsAttention;
            is_late.then(|| in_their_words(pod, events))
        })
}

fn scheduling(pod: &PodDetails) -> Option<Explanation> {
    let mut conditions = pod.conditions.iter();
    let message = conditions
        .find(|condition| condition.kind == "PodScheduled" && !condition.is_met)?
        .message
        .as_deref()?;
    // What follows is about making room by stopping other pods.
    let message = message.split(" preemption:").next().unwrap_or(message);

    // One message can give a different reason for each node.
    let mut reasons = Vec::new();
    let mut add = |cause: String, step: &str| reasons.push((cause, step.to_owned()));
    for (word, name) in [("cpu", "CPU"), ("memory", "memory")] {
        if message.contains(&format!("Insufficient {word}")) {
            add(
                format!("The pod asks for more {name} than any node that it may use has free."),
                &format!(
                    "Lower resources.requests.{word} of the pod, stop other pods, or add a larger node."
                ),
            );
        }
    }
    if message.contains("Too many pods") {
        add(
            "There are nodes that already run as many pods as they may.".to_owned(),
            "Stop other pods, or add a node.",
        );
    }
    if message.contains("node affinity/selector") || message.contains("node selector") {
        add(
            "The pod only accepts nodes with certain labels, and there are nodes without them."
                .to_owned(),
            "Compare nodeSelector and affinity in the pod's YAML with the labels of the nodes.",
        );
    }
    if message.contains("untolerated taint") {
        add(
            "There are nodes that refuse pods like this one, because of a taint.".to_owned(),
            "Add a matching toleration to the pod if it belongs there. A node that isn't ready refuses all pods.",
        );
    }
    if message.contains("persistentvolumeclaim") && message.contains("not found") {
        let claim = quoted(message, "persistentvolumeclaim ").unwrap_or("it asks for");
        add(
            format!("The pod needs storage, but the PersistentVolumeClaim {claim} does not exist."),
            "Create the claim in the same namespace, or correct its name in the pod's volumes.",
        );
    }
    if message.contains("unbound immediate PersistentVolumeClaims") {
        add(
            "The pod waits for storage. Its PersistentVolumeClaim has no volume yet.".to_owned(),
            "Look at the events of the claim. Its storage class may be missing or misspelled.",
        );
    }
    if reasons.is_empty() {
        reasons.push((
            format!("Kubernetes says: {}", sentence(message)),
            "Change what the pod asks for, or the nodes, so that one of them fits.".to_owned(),
        ));
    }
    let (causes, steps): (Vec<_>, Vec<_>) = reasons.into_iter().unzip();
    Some(Explanation {
        title: "No node can run this pod".to_owned(),
        cause: causes.join(" "),
        next_step: steps.join(" "),
        logs: None,
    })
}

fn image(container: &Container, events: &[Arc<PodEvent>]) -> Option<Explanation> {
    let ContainerState::Waiting {
        reason: Some(reason),
        message,
    } = &container.state
    else {
        return None;
    };
    let image = &container.image;
    let told = message.clone().unwrap_or_default();
    // Between two attempts, some versions only say the reason in the events.
    let events = about(container, events)
        .filter(|event| event.reason == "Failed" && event.message.starts_with("Failed to pull"))
        .map(|event| event.message.clone());
    let all = [told.clone()]
        .into_iter()
        .chain(events)
        .collect::<Vec<_>>()
        .join("\n");
    let says = |words: &[&str]| {
        let all = all.to_lowercase();
        words.iter().any(|word| all.contains(word))
    };

    let (cause, next_step) = match reason.as_str() {
        "InvalidImageName" => (
            format!("{image} is not a valid name for an image."),
            "Correct the image in the resource that creates the pod.",
        ),
        "ErrImageNeverPull" => (
            format!(
                "The image {image} is not on the node, and the pod's imagePullPolicy forbids downloading it."
            ),
            "Load the image onto the node, or change imagePullPolicy to IfNotPresent.",
        ),
        // The longer words come first, because a refusal can also contain
        // "does not exist".
        "ErrImagePull" | "ImagePullBackOff" if says(&["toomanyrequests", "too many requests"]) => (
            format!(
                "The registry of {image} allows only so many downloads, and that limit is reached."
            ),
            "Wait until the limit resets, or sign in to the registry with an imagePullSecret.",
        ),
        "ErrImagePull" | "ImagePullBackOff"
            if says(&[
                "denied",
                "unauthorized",
                "authorization failed",
                "forbidden",
            ]) =>
        {
            (
                format!(
                    "The registry refuses to give {image}. The image is private, or its name is wrong."
                ),
                "Check the name for typing errors. If the image is private, add an imagePullSecret to the pod.",
            )
        }
        "ErrImagePull" | "ImagePullBackOff"
            if says(&[
                "connection refused",
                "no such host",
                "timeout",
                "deadline exceeded",
                "no route to host",
                "network is unreachable",
            ]) =>
        {
            (
                format!("The node cannot reach the registry of {image}."),
                "Check the registry's address in the image name, and whether the node can reach it.",
            )
        }
        "ErrImagePull" | "ImagePullBackOff" if says(&["x509", "certificate"]) => (
            format!("The node does not trust the certificate of the registry of {image}."),
            "Install the registry's certificate on the nodes, or give the registry a trusted one.",
        ),
        "ErrImagePull" | "ImagePullBackOff" if says(&["not found", "manifest unknown"]) => (
            format!(
                "The registry does not have the image {image}. The part after the colon may be wrong."
            ),
            "Check which tags the registry has, and correct the image in the resource that creates the pod.",
        ),
        "ErrImagePull" | "ImagePullBackOff" => (
            format!(
                "Kubernetes cannot download {image}. It says: {}",
                sentence(&told)
            ),
            "Check the name of the image and whether its registry works.",
        ),
        _ => return None,
    };
    Some(Explanation {
        title: "The image cannot be downloaded".to_owned(),
        cause,
        next_step: next_step.to_owned(),
        logs: None,
    })
}

fn config(container: &Container) -> Option<Explanation> {
    let ContainerState::Waiting {
        reason: Some(reason),
        message: Some(message),
    } = &container.state
    else {
        return None;
    };
    if reason != "CreateContainerConfigError" {
        return None;
    }
    let missing = [("configmap ", "ConfigMap"), ("secret ", "Secret")]
        .into_iter()
        .find_map(|(word, kind)| Some((kind, quoted(message, word)?)))
        .filter(|_| message.ends_with("not found"));
    let (cause, next_step) = match missing {
        Some((kind, name)) => (
            format!(
                "{} needs the {kind} {name}, which does not exist in this namespace.",
                subject(container)
            ),
            format!("Create the {kind}, or correct its name in the resource that creates the pod."),
        ),
        None => (
            format!("Kubernetes says: {}", sentence(message)),
            "Correct the container's settings in the resource that creates the pod.".to_owned(),
        ),
    };
    Some(Explanation {
        title: "The container's settings are incomplete".to_owned(),
        cause,
        next_step,
        logs: None,
    })
}

/// How a container stopped that is not running, or not for long.
fn crash(container: &Container, events: &[Arc<PodEvent>]) -> Option<Explanation> {
    let (exit, is_previous) = match (&container.state, &container.last_exit) {
        // While it waits, the one that stopped is the previous one, but its
        // output is still that of the current one for Kubernetes.
        (ContainerState::Stopped(exit), _) => (exit, false),
        (ContainerState::Waiting { reason, .. }, Some(exit))
            if matches!(
                reason.as_deref(),
                Some("CrashLoopBackOff" | "RunContainerError" | "CreateContainerError")
            ) =>
        {
            (exit, false)
        }
        // It started again, but nothing says yet that it works this time.
        (ContainerState::Running, Some(exit)) if !container.is_ready => (exit, true),
        _ => return None,
    };
    // A container that has done its work, not one that keeps being restarted.
    if exit.code == 0 && (container.restarts == 0 || container.role == ContainerRole::Setup) {
        return None;
    }
    let who = subject(container);
    let logs = Some(LogsHint {
        container: container.name.clone(),
        is_previous,
    });

    if exit.reason == "OOMKilled" {
        let limit = match &container.memory_limit {
            Some(limit) => format!("its limit of {limit}"),
            None => "the node had left".to_owned(),
        };
        return Some(Explanation {
            title: "The container ran out of memory".to_owned(),
            cause: format!("{who} used more memory than {limit}, so it was stopped."),
            next_step: "Raise resources.limits.memory if the program needs this much. If its use keeps growing, look for a leak.".to_owned(),
            logs,
        });
    }
    if let Some(message) = exit.message.as_deref().filter(|_| {
        matches!(
            exit.reason.as_str(),
            "StartError" | "ContainerCannotRun" | "RunContainerError"
        )
    }) {
        return Some(cannot_start(&who, message));
    }
    if let Some(probe) = failed_probe(container, exit, events) {
        return Some(probe);
    }
    if exit.code == 0 {
        return Some(Explanation {
            title: "The program keeps finishing".to_owned(),
            cause: format!(
                "{who} ends without an error, but Kubernetes expects it to keep running and starts it again and again."
            ),
            next_step: "Use a Job if it only has to run once. Otherwise, check that its command starts something that keeps running.".to_owned(),
            logs,
        });
    }
    let (cause, next_step) = match exit.code {
        127 => (
            "The command that it runs was not found.",
            "Check the container's command, and read its logs.",
        ),
        126 => (
            "The command that it runs may not be executed.",
            "Check the container's command and the permissions of that file.",
        ),
        139 => (
            "It read memory that isn't its own, which is a bug in the program or a library.",
            "Read the logs from before the crash, and check that the image fits the node's processor.",
        ),
        137 => (
            "Something stopped it by force.",
            "Read its logs, and look at the events below for what stopped it.",
        ),
        _ => (
            "Only the program itself knows why.",
            "Read the logs from before the crash. The reason is usually in the last lines.",
        ),
    };
    let outcome = if container.role == ContainerRole::Setup {
        " The other containers wait until it succeeds."
    } else {
        ""
    };
    Some(Explanation {
        title: match container.role {
            ContainerRole::Setup => "A setup step fails".to_owned(),
            _ => "The program keeps crashing".to_owned(),
        },
        cause: format!(
            "{who} stopped with exit code {}. {cause}{outcome}",
            exit.code
        ),
        next_step: next_step.to_owned(),
        logs,
    })
}

fn cannot_start(who: &str, message: &str) -> Explanation {
    // `exec: "/app/server": stat /app/server: no such file or directory`
    let program = quoted(message, "exec: ").unwrap_or("the program");
    let is_missing = message.contains("no such file") || message.contains("not found");
    let (cause, next_step) = if is_missing {
        (
            format!("{who} should run {program}, but its image does not contain that."),
            "Correct the container's command, or use an image that has the program.",
        )
    } else if message.contains("permission denied") {
        (
            format!("{who} should run {program}, but that file is not executable."),
            "Make the file executable when the image is built, or correct the command.",
        )
    } else {
        (
            format!("Kubernetes says: {}", sentence(message)),
            "Check the container's command and security settings.",
        )
    };
    Explanation {
        title: "The program cannot be started".to_owned(),
        cause,
        next_step: next_step.to_owned(),
        // It never ran, so there are none.
        logs: None,
    }
}

/// How long a container can take to stop after a failed probe. The default is
/// 30 seconds, but pods can ask for more.
const STOPPING: Duration = Duration::from_secs(300);

/// A liveness or startup probe that made Kubernetes stop the container.
fn failed_probe(
    container: &Container,
    exit: &Exit,
    events: &[Arc<PodEvent>],
) -> Option<Explanation> {
    let killing = newest(about(container, events).filter(|event| event.reason == "Killing"))?;
    // The probe may have failed earlier, while the program now stops by itself.
    // The time alone doesn't tell: Kubernetes reports only so many events about
    // one pod, so after a few restarts it no longer mentions each failure. But
    // then the exit code still says that something else stopped the program.
    let is_recent = match (killing.at, exit.at) {
        (Some(killed), Some(stopped)) => {
            stopped.duration_since(killed).unwrap_or_default() <= STOPPING
        }
        _ => true,
    };
    // Stopped by force, when asked to, and when asked to without saying so.
    let was_stopped = matches!(exit.code, 137 | 143 | 0);
    if !is_recent && !was_stopped {
        return None;
    }
    let who = subject(container);
    let (title, probe, meaning, step) = if killing.message.contains("failed liveness probe") {
        (
            "The liveness probe fails",
            "Liveness",
            "so Kubernetes considers it stuck and restarts it again and again",
            "Check that the program answers at the probe's address. If it only needs more time to start, add a startup probe.",
        )
    } else if killing.message.contains("failed startup probe") {
        (
            "The startup probe fails",
            "Startup",
            "so Kubernetes thinks that it never started and restarts it again and again",
            "Check that the program answers at the probe's address. If it only needs more time, raise the probe's failureThreshold.",
        )
    } else {
        return None;
    };
    let detail = probe_message(container, probe, events)
        .map(|message| format!(" {message}"))
        .unwrap_or_default();
    Some(Explanation {
        title: title.to_owned(),
        cause: format!("{who} does not pass its check, {meaning}.{detail}"),
        next_step: step.to_owned(),
        logs: Some(LogsHint {
            container: container.name.clone(),
            is_previous: container.state == ContainerState::Running,
        }),
    })
}

/// Running, but Kubernetes sends it no traffic.
fn not_ready(container: &Container, events: &[Arc<PodEvent>]) -> Option<Explanation> {
    if container.state != ContainerState::Running || container.is_ready {
        return None;
    }
    let who = subject(container);
    let hint = Some(LogsHint {
        container: container.name.clone(),
        is_previous: false,
    });
    if let Some(message) = probe_message(container, "Readiness", events) {
        return Some(Explanation {
            title: "The readiness probe fails".to_owned(),
            cause: format!(
                "{who} runs, but does not pass its check, so it gets no traffic. {message}"
            ),
            next_step: "Check that the program answers what the probe asks. Its logs may say what it waits for.".to_owned(),
            logs: hint,
        });
    }
    let message = probe_message(container, "Startup", events)?;
    Some(Explanation {
        title: "The startup probe fails".to_owned(),
        cause: format!("{who} runs, but its check says that it has not started yet. {message}"),
        next_step: "Check that the program answers at the probe's address. Kubernetes restarts it if this takes too long.".to_owned(),
        logs: hint,
    })
}

/// What a probe got instead of a good answer, in a sentence.
fn probe_message(container: &Container, probe: &str, events: &[Arc<PodEvent>]) -> Option<String> {
    let start = format!("{probe} probe ");
    let failed = about(container, events)
        .filter(|event| event.reason == "Unhealthy" && event.message.starts_with(&start));
    let message = &newest(failed)?.message;
    let detail = message.split_once(": ").map_or("", |(_, detail)| detail);
    Some(if detail.contains("connection refused") {
        // `dial tcp 10.244.0.13:8080: connect: connection refused`
        let address = detail
            .rsplit_once("dial tcp ")
            .map_or("", |(_, rest)| rest)
            .split(": ")
            .next()
            .unwrap_or_default();
        match address.rsplit_once(':') {
            Some((_, port)) => format!("Nothing answers on port {port}."),
            None => "Nothing answers there.".to_owned(),
        }
    } else if let Some((_, code)) = detail.split_once("statuscode: ") {
        format!("It answers with HTTP status {}.", code.trim())
    } else if message.contains("timed out") || message.contains("deadline exceeded") {
        "It does not answer in time.".to_owned()
    } else if detail.trim().is_empty() {
        "The probe gives no reason.".to_owned()
    } else {
        format!("The probe says: {}", sentence(detail))
    })
}

/// For everything without an explanation of its own.
fn in_their_words(pod: &PodDetails, events: &[Arc<PodEvent>]) -> Explanation {
    let waiting = pod.containers.iter().find_map(|it| match &it.state {
        ContainerState::Waiting { message, .. } => message.clone(),
        _ => None,
    });
    let warning = newest(events.iter().filter(|event| event.is_warning));
    let words = pod
        .message
        .clone()
        .or(waiting)
        .or_else(|| warning.map(|event| event.message.clone()));
    Explanation {
        title: format!("This pod needs attention: {}", pod.row.status),
        cause: match words {
            Some(words) => format!("Kubernetes says: {}", sentence(&words)),
            None => "Kubernetes gives no reason.".to_owned(),
        },
        next_step: "Look at the containers and events below for what happened first.".to_owned(),
        logs: None,
    }
}

fn subject(container: &Container) -> String {
    match container.role {
        ContainerRole::Main => format!("The container {}", container.name),
        ContainerRole::Setup => format!("The setup container {}", container.name),
        ContainerRole::Sidecar => format!("The sidecar {}", container.name),
    }
}

fn about<'a>(
    container: &'a Container,
    events: &'a [Arc<PodEvent>],
) -> impl Iterator<Item = &'a Arc<PodEvent>> {
    let name = Some(container.name.as_str());
    events
        .iter()
        .filter(move |event| event.container.as_deref() == name)
}

fn newest<'a>(events: impl Iterator<Item = &'a Arc<PodEvent>>) -> Option<Arc<PodEvent>> {
    newest_first(events.cloned().collect()).into_iter().next()
}

/// The text in quotes after a word.
fn quoted<'a>(text: &'a str, before: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(before)?;
    let (name, _) = rest.strip_prefix('"')?.split_once('"')?;
    Some(name)
}

/// Kubernetes' messages come with and without a full stop.
fn sentence(text: &str) -> String {
    let text = text.trim();
    if text.ends_with(['.', '!', '?']) {
        text.to_owned()
    } else {
        format!("{text}.")
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, fs, path::PathBuf};

    use k8s_openapi::{
        api::core::v1::{Event, Pod},
        serde_json::{self, Value, json},
    };

    use super::*;

    /// What a real cluster said about a manifest in `dev/failures`.
    /// `record.sh` there writes these files.
    fn recorded(name: &str) -> Value {
        let path = folder("tests/failures").join(format!("{name}.json"));
        let json = fs::read_to_string(path).expect("a recorded failure");
        serde_json::from_str(&json).expect("valid JSON")
    }

    fn folder(path: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(path)
    }

    fn explain_json(failure: &Value) -> Option<Explanation> {
        let pod: Pod = serde_json::from_value(failure["pod"].clone()).expect("a pod");
        let events: Vec<Event> = serde_json::from_value(failure["events"].clone()).expect("events");
        let events: Vec<_> = events
            .iter()
            .map(|event| Arc::new(PodEvent::new(event)))
            .collect();
        explain(&PodDetails::new(&pod), &events, SystemTime::now())
    }

    /// The manifest, and words from the title, the cause and the next step.
    const EXPECTED: [(&str, &str, &str, &str); 14] = [
        (
            "config-missing",
            "settings",
            "ConfigMap missing-config",
            "Create the ConfigMap",
        ),
        (
            "crash-command-missing",
            "cannot be started",
            "run /app/server",
            "command",
        ),
        ("crash-exit-code", "keeps crashing", "exit code 1", "logs"),
        (
            "crash-finished",
            "keeps finishing",
            "without an error",
            "Job",
        ),
        (
            "image-denied",
            "image",
            "refuses to give busybox-with-a-typo:1.37",
            "imagePullSecret",
        ),
        (
            "image-not-found",
            "image",
            "does not have the image busybox:no-such-tag",
            "tags",
        ),
        (
            "image-registry-unreachable",
            "image",
            "cannot reach the registry of localhost:1/app:1.0",
            "address",
        ),
        (
            "out-of-memory",
            "out of memory",
            "its limit of 32Mi",
            "limits.memory",
        ),
        (
            "pending-memory",
            "No node",
            "more memory",
            "requests.memory",
        ),
        (
            "pending-node-selector",
            "No node",
            "certain labels",
            "nodeSelector",
        ),
        (
            "pending-volume",
            "No node",
            "missing-claim does not exist",
            "Create the claim",
        ),
        (
            "probe-liveness",
            "liveness probe",
            "Nothing answers on port 8080.",
            "startup probe",
        ),
        (
            "probe-readiness",
            "readiness probe",
            "can't open '/tmp/ready'",
            "logs",
        ),
        (
            "probe-startup",
            "startup probe",
            "Nothing answers on port 8080.",
            "failureThreshold",
        ),
    ];

    fn check(name: &str, failure: &Value) {
        let (_, title, cause, step) = EXPECTED
            .into_iter()
            .find(|(expected, ..)| *expected == name)
            .expect("every failure has an expected explanation");
        let explanation = explain_json(failure).expect(name);
        assert!(explanation.title.contains(title), "{name}: {explanation:?}");
        assert!(explanation.cause.contains(cause), "{name}: {explanation:?}");
        assert!(
            explanation.next_step.contains(step),
            "{name}: {explanation:?}"
        );
    }

    #[test]
    fn every_manifest_is_explained() {
        let files = fs::read_dir(folder("../../dev/failures")).expect("the manifests");
        let manifests: BTreeSet<_> = files
            .map(|file| file.expect("a file").path())
            .filter(|path| path.extension().is_some_and(|it| it == "yaml"))
            .map(|path| {
                path.file_stem()
                    .expect("a name")
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        let expected = EXPECTED.map(|(name, ..)| name.to_owned());
        assert_eq!(manifests, BTreeSet::from(expected));
        for name in &manifests {
            check(name, &recorded(name));
        }
    }

    /// A container that crashes again and again is only sometimes in its
    /// back-off. The explanation must not come and go.
    #[test]
    fn crashes_are_explained_at_every_moment() {
        for (name, ..) in EXPECTED {
            let mut failure = recorded(name);
            let status = &mut failure["pod"]["status"];
            let Some(status) = status.pointer_mut("/containerStatuses/0") else {
                continue;
            };
            let last = status["lastState"].clone();
            if last["terminated"].is_null() {
                continue;
            }
            status["state"] = last;
            check(name, &failure);
            let running = json!({ "running": { "startedAt": "2026-01-01T12:00:00Z" } });
            failure["pod"]["status"]["containerStatuses"][0]["state"] = running;
            check(name, &failure);
        }
    }

    #[test]
    fn the_logs_from_before_the_crash_are_the_ones_to_read() {
        let mut failure = recorded("crash-exit-code");
        let logs = |failure: &Value| explain_json(failure).expect("a crash").logs;
        let hint = |is_previous| {
            let container = "app".to_owned();
            Some(LogsHint {
                container,
                is_previous,
            })
        };
        // Kubernetes counts a stopped container as the current one until the
        // next one starts.
        assert_eq!(logs(&failure), hint(false));
        failure["pod"]["status"]["containerStatuses"][0]["state"] = json!({ "running": {} });
        assert_eq!(logs(&failure), hint(true));
    }

    #[test]
    fn an_old_probe_failure_does_not_explain_a_new_crash() {
        let mut failure = recorded("probe-liveness");
        let last = &mut failure["pod"]["status"]["containerStatuses"][0]["lastState"];
        last["terminated"]["finishedAt"] = json!("2099-01-01T00:00:00Z");
        let explanation = explain_json(&failure).expect("a probe");
        assert_eq!(explanation.title, "The liveness probe fails");

        let last = &mut failure["pod"]["status"]["containerStatuses"][0]["lastState"];
        last["terminated"]["exitCode"] = json!(1);
        let explanation = explain_json(&failure).expect("a crash");
        assert_eq!(explanation.title, "The program keeps crashing");
    }

    #[test]
    fn several_reasons_for_no_node_are_all_named() {
        let mut failure = recorded("pending-memory");
        let conditions = failure["pod"]["status"]["conditions"].as_array_mut();
        for condition in conditions.expect("conditions") {
            condition["message"] = json!(
                "0/3 nodes are available: 1 node(s) had untolerated taint(s), 2 Insufficient cpu."
            );
        }
        let explanation = explain_json(&failure).expect("no node");
        assert!(explanation.cause.contains("CPU"));
        assert!(explanation.cause.contains("taint"));
    }

    #[test]
    fn an_unknown_problem_keeps_kubernetes_own_words() {
        let mut failure = recorded("pending-memory");
        failure["events"] = json!([]);
        failure["pod"]["status"] = json!({
            "phase": "Failed", "reason": "Evicted", "message": "The node was low on resource: ephemeral-storage",
        });
        let explanation = explain_json(&failure).expect("evicted");
        assert_eq!(explanation.title, "This pod needs attention: Evicted");
        assert_eq!(
            explanation.cause,
            "Kubernetes says: The node was low on resource: ephemeral-storage."
        );
    }

    #[test]
    fn a_healthy_pod_has_nothing_to_explain() {
        let mut failure = recorded("probe-readiness");
        failure["pod"]["status"] = json!({
            "phase": "Running", "conditions": [{ "type": "Ready", "status": "True" }],
        });
        assert_eq!(explain_json(&failure), None);
    }
}
