use std::time::SystemTime;

use k8s_openapi::api::core::v1::{
    self as api, ContainerStateTerminated, ContainerStatus, Pod, PodStatus,
};

use crate::{
    Health, Link, PodRow, Setup,
    links::{makers_of_pod, needs_of_pod},
    pods::{age, exit_reason, system_time, waiting_reason},
    usage::quantity,
};

/// What the detail panel shows about one pod.
///
/// Like [`PodRow`], it leaves out everything that isn't shown, because a pod
/// can contain passwords in its environment variables.
#[derive(Clone, Debug, PartialEq)]
pub struct PodDetails {
    pub row: PodRow,
    /// Differs from that of an earlier pod with the same name.
    pub uid: String,
    pub ip: Option<String>,
    /// What created the pod, such as a Deployment and then its ReplicaSet.
    pub makers: Vec<Link>,
    /// The ConfigMaps, Secrets and storage that it uses.
    pub needs: Vec<Link>,
    /// In the order in which they start.
    pub containers: Vec<Container>,
    pub conditions: Vec<PodCondition>,
    /// Why the whole pod is in its state, such as when it was evicted.
    pub message: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Container {
    pub name: String,
    pub image: String,
    /// Tells exactly which image that was, because a tag can move to another
    /// one. Missing until the image is there.
    pub image_id: Option<ImageId>,
    /// Since when it runs.
    pub started: Option<SystemTime>,
    pub setup: Setup,
    /// As written in the pod, such as `512Mi`.
    pub memory_limit: Option<String>,
    /// The most it may use.
    pub limits: Limits,
    pub role: ContainerRole,
    pub state: ContainerState,
    pub is_ready: bool,
    pub restarts: u32,
    /// How it stopped the last time, if it was started again since.
    pub last_exit: Option<Exit>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ImageId {
    /// The same in every registry and cluster, such as `sha256:3f1…`.
    Digest(String),
    /// Only known to the node, for an image that never was in a registry.
    Local(String),
}

/// What a container may use at most. Without a limit, that is all of the node.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Limits {
    /// In cores.
    pub cpu: Option<f64>,
    /// In bytes.
    pub memory: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerRole {
    /// Does the pod's work.
    Main,
    /// Has to finish before the main containers start.
    Init,
    /// Starts before the main containers and keeps running next to them.
    Sidecar,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ContainerState {
    /// Kubernetes hasn't said anything about it yet.
    NotStarted,
    Waiting {
        reason: Option<String>,
        message: Option<String>,
    },
    Running,
    Stopped(Exit),
}

/// How a container stopped.
#[derive(Clone, Debug, PartialEq)]
pub struct Exit {
    /// Such as `Error`, `OOMKilled` or `Completed`.
    pub reason: String,
    pub code: i32,
    pub message: Option<String>,
    pub at: Option<SystemTime>,
}

/// One of the steps on a pod's way to being ready.
#[derive(Clone, Debug, PartialEq)]
pub struct PodCondition {
    /// Kubernetes' own name for it, such as `PodScheduled`.
    pub kind: String,
    /// In plain words.
    pub name: String,
    pub is_met: bool,
    /// Why not, if Kubernetes says so.
    pub message: Option<String>,
}

impl PodDetails {
    pub(crate) fn new(pod: &Pod) -> Self {
        let status = pod.status.clone().unwrap_or_default();
        Self {
            row: PodRow::new(pod),
            uid: pod.metadata.uid.clone().unwrap_or_default(),
            ip: status.pod_ip.clone().filter(|ip| !ip.is_empty()),
            makers: makers_of_pod(pod),
            needs: needs_of_pod(pod),
            containers: containers(pod, &status),
            conditions: conditions(&status),
            message: status.message.filter(|message| !message.is_empty()),
        }
    }
}

impl PodDetails {
    pub fn container(&self, name: &str) -> Option<&Container> {
        self.containers
            .iter()
            .find(|container| container.name == name)
    }

    /// Enough to tell it from the other pods with the same maker: `x7k2p` for
    /// `web-5d8f-x7k2p`. Those of a StatefulSet only differ in a number.
    pub fn short_name(&self) -> &str {
        let name = &self.row.name;
        match self.makers.last() {
            Some(maker) if maker.kind != "StatefulSet" => {
                name.rsplit_once('-').map_or(name, |(_, end)| end)
            }
            _ => name,
        }
    }

    /// The same pod as if it had only this container, to explain what is wrong
    /// with that one.
    pub fn only(&self, name: &str) -> Self {
        let mut only = self.clone();
        only.containers.retain(|container| container.name == name);
        only
    }

    /// The container whose logs most likely say what is going on: the first
    /// with a problem, else the init container that the others wait for.
    pub fn container_to_read(&self) -> Option<&Container> {
        let find = |is_right: fn(&Container) -> bool| {
            self.containers.iter().find(|container| is_right(container))
        };
        find(|container| container.status().0 == Health::NeedsAttention)
            .or_else(|| {
                find(|container| {
                    container.role == ContainerRole::Init
                        && container.state == ContainerState::Running
                })
            })
            .or_else(|| find(|container| container.role == ContainerRole::Main))
    }
}

fn containers(pod: &Pod, status: &PodStatus) -> Vec<Container> {
    let Some(spec) = &pod.spec else {
        return Vec::new();
    };
    let find = |list: &Option<Vec<ContainerStatus>>, name: &str| {
        let status = list.iter().flatten().find(|status| status.name == name);
        status.cloned()
    };
    let init = spec.init_containers.iter().flatten().map(|container| {
        let role = if container.restart_policy.as_deref() == Some("Always") {
            ContainerRole::Sidecar
        } else {
            ContainerRole::Init
        };
        let status = find(&status.init_container_statuses, &container.name);
        Container::new(pod, container, role, status)
    });
    let main = spec.containers.iter().map(|container| {
        let status = find(&status.container_statuses, &container.name);
        Container::new(pod, container, ContainerRole::Main, status)
    });
    init.chain(main).collect()
}

impl Container {
    fn new(
        pod: &Pod,
        spec: &api::Container,
        role: ContainerRole,
        status: Option<ContainerStatus>,
    ) -> Self {
        let status = status.unwrap_or_default();
        let state = status.state.unwrap_or_default();
        let last = status.last_state.and_then(|state| state.terminated);
        let limit = |of: &str| {
            let limits = spec.resources.as_ref()?.limits.as_ref()?;
            limits.get(of).map(|limit| limit.0.clone())
        };
        Self {
            name: spec.name.clone(),
            image: spec.image.clone().unwrap_or_default(),
            image_id: image_id(&status.image_id),
            started: state
                .running
                .as_ref()
                .and_then(|running| running.started_at.as_ref())
                .map(system_time),
            setup: Setup::new(pod, spec),
            limits: Limits {
                cpu: limit("cpu").and_then(|limit| quantity(&limit)),
                memory: limit("memory").and_then(|limit| quantity(&limit)),
            },
            memory_limit: limit("memory"),
            role,
            state: if let Some(exit) = &state.terminated {
                ContainerState::Stopped(Exit::new(exit))
            } else if state.running.is_some() {
                ContainerState::Running
            } else if let Some(waiting) = &state.waiting {
                ContainerState::Waiting {
                    reason: waiting_reason(&state).map(str::to_owned),
                    message: waiting.message.clone(),
                }
            } else {
                ContainerState::NotStarted
            },
            is_ready: status.ready,
            restarts: u32::try_from(status.restart_count).unwrap_or_default(),
            last_exit: last.as_ref().map(Exit::new),
        }
    }

    /// How long it runs, such as `3h`.
    pub fn age(&self, now: SystemTime) -> Option<String> {
        Some(age(self.started?, now))
    }

    /// What the container is doing, in plain words.
    pub fn status(&self) -> (Health, String) {
        match &self.state {
            ContainerState::NotStarted => (Health::Changing, "Not started yet".to_owned()),
            ContainerState::Running if self.is_ready || self.role == ContainerRole::Init => {
                (Health::Healthy, "Running".to_owned())
            }
            ContainerState::Running => (Health::Changing, "Running, not ready".to_owned()),
            ContainerState::Stopped(exit) if exit.code == 0 => {
                (Health::Healthy, "Finished".to_owned())
            }
            ContainerState::Stopped(exit) => (Health::NeedsAttention, exit.summary()),
            ContainerState::Waiting { reason, .. } => match reason.as_deref() {
                None | Some("ContainerCreating" | "PodInitializing") => {
                    (Health::Changing, "Waiting to start".to_owned())
                }
                Some("CrashLoopBackOff") => (
                    Health::NeedsAttention,
                    "Waiting before it starts again".to_owned(),
                ),
                Some("ErrImagePull" | "ImagePullBackOff" | "InvalidImageName") => (
                    Health::NeedsAttention,
                    "Its image cannot be downloaded".to_owned(),
                ),
                Some(reason) => (Health::NeedsAttention, format!("Cannot start: {reason}")),
            },
        }
    }
}

impl Exit {
    fn new(exit: &ContainerStateTerminated) -> Self {
        Self {
            reason: exit_reason(exit),
            code: exit.exit_code,
            message: exit.message.clone().filter(|message| !message.is_empty()),
            at: exit.finished_at.as_ref().map(system_time),
        }
    }

    /// Such as `5m`.
    pub fn age(&self, now: SystemTime) -> Option<String> {
        Some(age(self.at?, now))
    }

    /// Such as `Stopped with exit code 1`.
    pub fn summary(&self) -> String {
        match self.reason.as_str() {
            _ if self.code == 0 => "Finished without an error".to_owned(),
            "OOMKilled" => "Stopped: out of memory".to_owned(),
            _ => format!("Stopped with exit code {}", self.code),
        }
    }
}

/// Programs that run containers write this in different ways, such as
/// `docker.io/library/nginx@sha256:3f1…` or only `sha256:3f1…`.
fn image_id(text: &str) -> Option<ImageId> {
    if let Some((_, digest)) = text.rsplit_once('@') {
        return Some(ImageId::Digest(digest.to_owned()));
    }
    let start = text.find("sha256:")?;
    Some(ImageId::Local(text[start..].to_owned()))
}

/// In the order in which a pod normally gets there. Kubernetes doesn't keep
/// them in any order, and other programs can add their own.
const STEPS: [(&str, &str); 5] = [
    ("PodScheduled", "Has a node to run on"),
    (
        "PodReadyToStartContainers",
        "Network and storage are set up",
    ),
    ("Initialized", "Init containers have finished"),
    ("ContainersReady", "All containers are ready"),
    ("Ready", "Can receive traffic"),
];

fn conditions(status: &PodStatus) -> Vec<PodCondition> {
    let place = |kind: &str| STEPS.iter().position(|(step, _)| *step == kind);
    let mut conditions: Vec<_> = status.conditions.iter().flatten().collect();
    conditions.sort_by_key(|condition| place(&condition.type_).unwrap_or(STEPS.len()));
    let conditions = conditions.into_iter().map(|condition| {
        let is_met = condition.status == "True";
        PodCondition {
            kind: condition.type_.clone(),
            name: match place(&condition.type_) {
                Some(place) => STEPS[place].1.to_owned(),
                None => condition.type_.clone(),
            },
            is_met,
            message: condition
                .message
                .clone()
                .filter(|message| !message.is_empty()),
        }
    });
    conditions.collect()
}

#[cfg(test)]
mod tests {
    use k8s_openapi::serde_json::{self, Value, json};

    use super::*;

    fn details(pod: Value) -> PodDetails {
        PodDetails::new(&serde_json::from_value::<Pod>(pod).expect("a valid pod"))
    }

    #[test]
    fn the_logs_to_read_are_those_of_the_problem() {
        let to_read = |setup: Value, main: Value| {
            let status = |name: &str, state: Value| json!([{ "name": name, "image": "", "imageID": "", "ready": false, "restartCount": 0, "state": state }]);
            let details = details(json!({
                "spec": {
                    "initContainers": [{ "name": "migrate" }],
                    "containers": [{ "name": "app" }, { "name": "proxy" }],
                },
                "status": {
                    "initContainerStatuses": status("migrate", setup),
                    "containerStatuses": status("app", main),
                },
            }));
            details.container_to_read().map(|found| found.name.clone())
        };
        let running = || json!({ "running": {} });
        let finished = json!({ "terminated": { "exitCode": 0 } });
        let failed = json!({ "terminated": { "exitCode": 1 } });
        let waiting = || json!({ "waiting": { "reason": "PodInitializing" } });
        assert_eq!(to_read(finished, running()).as_deref(), Some("app"));
        assert_eq!(to_read(running(), waiting()).as_deref(), Some("migrate"));
        assert_eq!(to_read(failed, waiting()).as_deref(), Some("migrate"));
    }

    #[test]
    fn containers_are_listed_in_the_order_they_start() {
        let details = details(json!({
            "metadata": {
                "name": "web",
                "ownerReferences": [
                    { "apiVersion": "v1", "kind": "ReplicaSet", "name": "web-7d", "uid": "1", "controller": true }
                ],
            },
            "spec": {
                "initContainers": [
                    { "name": "migrate", "image": "shop/migrate:2" },
                    { "name": "proxy", "image": "envoy:1", "restartPolicy": "Always" },
                ],
                "containers": [{ "name": "app", "image": "shop/app:2" }],
            },
            "status": {
                "initContainerStatuses": [
                    { "name": "migrate", "image": "", "imageID": "", "ready": true, "restartCount": 0, "state": { "terminated": { "exitCode": 0 } } },
                    { "name": "proxy", "image": "", "imageID": "", "ready": false, "restartCount": 0, "state": { "running": {} } },
                ],
                "containerStatuses": [
                    { "name": "app", "image": "", "imageID": "", "ready": false, "restartCount": 3,
                      "state": { "waiting": { "reason": "CrashLoopBackOff" } },
                      "lastState": { "terminated": { "exitCode": 137, "reason": "OOMKilled" } } },
                ],
            },
        }));

        assert_eq!(details.makers[0].name, "web-7d");
        let shown: Vec<_> = details
            .containers
            .iter()
            .map(|container| {
                (
                    container.name.as_str(),
                    container.role,
                    container.status().1,
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("migrate", ContainerRole::Init, "Finished".to_owned()),
                (
                    "proxy",
                    ContainerRole::Sidecar,
                    "Running, not ready".to_owned()
                ),
                (
                    "app",
                    ContainerRole::Main,
                    "Waiting before it starts again".to_owned()
                ),
            ]
        );
        let last = details.containers[2]
            .last_exit
            .as_ref()
            .expect("it crashed");
        assert_eq!(last.summary(), "Stopped: out of memory");
    }

    #[test]
    fn an_image_is_known_by_its_digest() {
        let digest = |id: &str| Some(ImageId::Digest(id.to_owned()));
        for text in [
            "docker.io/library/nginx@sha256:3f1",
            "docker-pullable://nginx@sha256:3f1",
        ] {
            assert_eq!(image_id(text), digest("sha256:3f1"));
        }
        let local = Some(ImageId::Local("sha256:9c2".to_owned()));
        assert_eq!(image_id("sha256:9c2"), local);
        assert_eq!(image_id("docker://sha256:9c2"), local);
        assert_eq!(image_id(""), None, "it was not downloaded yet");
    }

    #[test]
    fn conditions_follow_the_way_to_ready() {
        let details = details(json!({
            "metadata": { "name": "web" },
            "status": { "conditions": [
                { "type": "example.com/warm", "status": "False" },
                { "type": "Ready", "status": "False", "message": "containers with unready status: [app]" },
                { "type": "PodScheduled", "status": "True" },
            ] },
        }));
        let shown: Vec<_> = details
            .conditions
            .iter()
            .map(|condition| (condition.name.as_str(), condition.is_met))
            .collect();
        assert_eq!(
            shown,
            [
                ("Has a node to run on", true),
                ("Can receive traffic", false),
                ("example.com/warm", false),
            ]
        );
    }

    #[test]
    fn environment_variables_are_left_out() {
        let details = details(json!({
            "metadata": { "name": "web" },
            "spec": { "containers": [
                { "name": "app", "env": [{ "name": "PASSWORD", "value": "fake-secret" }] }
            ] },
        }));
        assert!(!format!("{details:?}").contains("fake-secret"));
    }
}
