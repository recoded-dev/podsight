//! How a container is set up: what it runs, and what it gets from elsewhere.

use k8s_openapi::{
    api::core::v1::{self as api, EnvVar, Pod, Probe, Volume},
    apimachinery::pkg::util::intstr::IntOrString,
};

use crate::{Limits, Link, usage::quantity};

/// What the author of a pod wrote about one container.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Setup {
    /// What is kept free for it on the node.
    pub requests: Limits,
    pub ports: Vec<ContainerPort>,
    /// Missing if the image decides.
    pub command: Option<String>,
    pub arguments: Option<String>,
    pub checks: Vec<Check>,
    pub variables: Vec<Variable>,
    pub mounts: Vec<Mount>,
}

/// A port that a container says it listens on. Others can work too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerPort {
    pub number: u16,
    pub is_tcp: bool,
    /// Such as `8080/TCP (http)`.
    pub text: String,
}

/// Something that Kubernetes asks a container again and again.
#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub about: CheckAbout,
    /// Such as `GET /healthz on port 8080, every 10s`.
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckAbout {
    /// The others wait for this one.
    Started,
    /// Without it, the container gets no traffic.
    Ready,
    /// Without it, the container is restarted.
    Alive,
}

/// An environment variable. Its value is not here, because it is often a
/// password.
#[derive(Clone, Debug, PartialEq)]
pub enum Variable {
    /// The value is in the pod itself.
    Written { name: String },
    /// A fact about the pod, such as `status.podIP`.
    Field { name: String, field: String },
    /// One value of a ConfigMap or a Secret.
    Key {
        name: String,
        key: String,
        from: Link,
    },
    /// Every value of a ConfigMap or a Secret.
    All { prefix: String, from: Link },
}

/// Files from somewhere else.
#[derive(Clone, Debug, PartialEq)]
pub struct Mount {
    pub path: String,
    pub is_read_only: bool,
    pub from: MountSource,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MountSource {
    Resource(Link),
    /// Starts empty, and goes away with the pod.
    Empty,
    /// A path on the node.
    Node(String),
    /// The name of a volume of another kind.
    Other(String),
}

impl Setup {
    pub(crate) fn new(pod: &Pod, container: &api::Container) -> Self {
        let namespace = pod.metadata.namespace.as_deref().unwrap_or_default();
        let resources = container.resources.as_ref();
        let requests = resources.and_then(|it| it.requests.as_ref());
        let request = |of: &str| quantity(&requests?.get(of)?.0);
        let checks = [
            (CheckAbout::Started, &container.startup_probe),
            (CheckAbout::Ready, &container.readiness_probe),
            (CheckAbout::Alive, &container.liveness_probe),
        ];
        let checks = checks.into_iter().filter_map(|(about, probe)| {
            let text = check_text(probe.as_ref()?)?;
            Some(Check { about, text })
        });
        let volumes = pod.spec.iter().flat_map(|spec| &spec.volumes).flatten();
        let volumes: Vec<_> = volumes.collect();
        let mounts = container.volume_mounts.iter().flatten();
        // Every pod gets this one by itself.
        let mounts = mounts.filter(|mount| !mount.name.starts_with("kube-api-access-"));
        let mounts = mounts.map(|mount| {
            let volume = volumes.iter().find(|volume| volume.name == mount.name);
            Mount {
                path: mount.mount_path.clone(),
                is_read_only: mount.read_only.unwrap_or_default(),
                from: volume.map_or_else(
                    || MountSource::Other(mount.name.clone()),
                    |volume| mount_source(volume, namespace),
                ),
            }
        });
        Self {
            requests: Limits {
                cpu: request("cpu"),
                memory: request("memory"),
            },
            ports: container
                .ports
                .iter()
                .flatten()
                .filter_map(ContainerPort::new)
                .collect(),
            command: container.command.as_deref().and_then(command_line),
            arguments: container.args.as_deref().and_then(command_line),
            checks: checks.collect(),
            variables: variables(container, namespace),
            mounts: mounts.collect(),
        }
    }
}

impl ContainerPort {
    fn new(port: &api::ContainerPort) -> Option<Self> {
        let number = u16::try_from(port.container_port).ok()?;
        let protocol = port.protocol.as_deref().unwrap_or("TCP");
        let text = format!("{number}/{protocol}");
        Some(Self {
            number,
            is_tcp: protocol == "TCP",
            text: match &port.name {
                Some(name) => format!("{text} ({name})"),
                None => text,
            },
        })
    }
}

/// The way someone would type it.
fn command_line(words: &[String]) -> Option<String> {
    let is_plain = |letter: char| letter.is_alphanumeric() || "-_./:=,@%+".contains(letter);
    let words = words.iter().map(|word| {
        if !word.is_empty() && word.chars().all(is_plain) {
            word.clone()
        } else {
            format!("'{}'", word.replace('\'', r"'\''"))
        }
    });
    let words: Vec<_> = words.collect();
    (!words.is_empty()).then(|| words.join(" "))
}

fn check_text(probe: &Probe) -> Option<String> {
    let number = |port: &IntOrString| match port {
        IntOrString::Int(number) => number.to_string(),
        IntOrString::String(name) => name.clone(),
    };
    let text = if let Some(get) = &probe.http_get {
        let path = get.path.as_deref().unwrap_or("/");
        format!("GET {path} on port {}", number(&get.port))
    } else if let Some(socket) = &probe.tcp_socket {
        format!("Connects to port {}", number(&socket.port))
    } else if let Some(grpc) = &probe.grpc {
        format!("gRPC on port {}", grpc.port)
    } else {
        let exec = probe.exec.as_ref()?;
        format!("Runs {}", command_line(exec.command.as_deref()?)?)
    };
    // What Kubernetes does if nobody says anything.
    let seconds = probe.period_seconds.filter(|it| *it > 0).unwrap_or(10);
    Some(format!("{text}, every {seconds}s"))
}

fn variables(container: &api::Container, namespace: &str) -> Vec<Variable> {
    let link = |kind: &'static str, name: &str| Link::new("v1", kind, namespace, name);
    let all = container.env_from.iter().flatten().filter_map(|source| {
        let config = source.config_map_ref.as_ref();
        let secret = source.secret_ref.as_ref();
        let config = config.map(|it| link("ConfigMap", &it.name));
        Some(Variable::All {
            prefix: source.prefix.clone().unwrap_or_default(),
            from: config.or_else(|| secret.map(|it| link("Secret", &it.name)))?,
        })
    });
    let one = |variable: &EnvVar| {
        let name = variable.name.clone();
        let Some(source) = &variable.value_from else {
            return Variable::Written { name };
        };
        if let Some(config) = &source.config_map_key_ref {
            let (key, from) = (config.key.clone(), link("ConfigMap", &config.name));
            Variable::Key { name, key, from }
        } else if let Some(secret) = &source.secret_key_ref {
            let (key, from) = (secret.key.clone(), link("Secret", &secret.name));
            Variable::Key { name, key, from }
        } else if let Some(field) = &source.field_ref {
            let field = field.field_path.clone();
            Variable::Field { name, field }
        } else if let Some(resource) = &source.resource_field_ref {
            let field = resource.resource.clone();
            Variable::Field { name, field }
        } else {
            Variable::Written { name }
        }
    };
    all.chain(container.env.iter().flatten().map(one)).collect()
}

fn mount_source(volume: &Volume, namespace: &str) -> MountSource {
    let link = |kind: &'static str, name: &str| {
        MountSource::Resource(Link::new("v1", kind, namespace, name))
    };
    let secret = volume.secret.as_ref();
    if let Some(config) = &volume.config_map {
        link("ConfigMap", &config.name)
    } else if let Some(name) = secret.and_then(|it| it.secret_name.as_ref()) {
        link("Secret", name)
    } else if let Some(claim) = &volume.persistent_volume_claim {
        link("PersistentVolumeClaim", &claim.claim_name)
    } else if let Some(node) = &volume.host_path {
        MountSource::Node(node.path.clone())
    } else if volume.empty_dir.is_some() {
        MountSource::Empty
    } else {
        MountSource::Other(volume.name.clone())
    }
}

#[cfg(test)]
mod tests {
    use k8s_openapi::serde_json::{self, json};

    use super::*;

    #[test]
    fn a_setup_is_put_in_words() {
        let pod = json!({ "metadata": { "name": "web", "namespace": "shop" }, "spec": {
            "volumes": [
                { "name": "settings", "configMap": { "name": "web" } },
                { "name": "data", "persistentVolumeClaim": { "claimName": "data-0" } },
                { "name": "tmp", "emptyDir": {} },
                { "name": "logs", "hostPath": { "path": "/var/log" } },
                { "name": "odd", "nfs": { "path": "/", "server": "files" } },
                { "name": "kube-api-access-x1", "projected": { "sources": [] } },
            ],
            "containers": [{
                "name": "app", "image": "web:2",
                "command": ["sh", "-c"], "args": ["echo 'hi' && serve", ""],
                "ports": [{ "containerPort": 8080, "name": "http" }, { "containerPort": 53, "protocol": "UDP" }],
                "resources": { "requests": { "cpu": "100m", "memory": "64Mi" } },
                "readinessProbe": { "httpGet": { "path": "/ready", "port": "http" }, "periodSeconds": 5 },
                "livenessProbe": { "tcpSocket": { "port": 8080 } },
                "startupProbe": { "exec": { "command": ["cat", "/tmp/up"] } },
                "envFrom": [{ "prefix": "WEB_", "configMapRef": { "name": "web" } }],
                "env": [
                    { "name": "TOKEN", "value": "hunter2" },
                    { "name": "PASSWORD", "valueFrom": { "secretKeyRef": { "name": "login", "key": "password" } } },
                    { "name": "IP", "valueFrom": { "fieldRef": { "fieldPath": "status.podIP" } } },
                ],
                "volumeMounts": [
                    { "name": "settings", "mountPath": "/etc/web", "readOnly": true },
                    { "name": "data", "mountPath": "/data" },
                    { "name": "tmp", "mountPath": "/tmp" },
                    { "name": "logs", "mountPath": "/logs" },
                    { "name": "odd", "mountPath": "/odd" },
                    { "name": "kube-api-access-x1", "mountPath": "/var/run/secrets" },
                ],
            }],
        } });
        let pod: Pod = serde_json::from_value(pod).expect("a pod");
        let spec = pod.spec.as_ref().expect("a spec");
        let setup = Setup::new(&pod, &spec.containers[0]);
        assert_eq!(setup.requests.cpu, Some(0.1));
        assert_eq!(setup.requests.memory, Some(64. * 1024. * 1024.));
        let ports = setup.ports.iter();
        let ports: Vec<_> = ports.map(|port| (&*port.text, port.is_tcp)).collect();
        assert_eq!(ports, [("8080/TCP (http)", true), ("53/UDP", false)]);
        assert_eq!(setup.command.as_deref(), Some("sh -c"));
        assert_eq!(
            setup.arguments.as_deref(),
            Some(r"'echo '\''hi'\'' && serve' ''")
        );
        let checks: Vec<_> = setup
            .checks
            .iter()
            .map(|it| (it.about, &*it.text))
            .collect();
        assert_eq!(
            checks,
            [
                (CheckAbout::Started, "Runs cat /tmp/up, every 10s"),
                (CheckAbout::Ready, "GET /ready on port http, every 5s"),
                (CheckAbout::Alive, "Connects to port 8080, every 10s"),
            ]
        );
        let link = |kind, name| Link::new("v1", kind, "shop", name);
        assert_eq!(
            setup.variables,
            [
                Variable::All {
                    prefix: "WEB_".to_owned(),
                    from: link("ConfigMap", "web"),
                },
                Variable::Written {
                    name: "TOKEN".to_owned()
                },
                Variable::Key {
                    name: "PASSWORD".to_owned(),
                    key: "password".to_owned(),
                    from: link("Secret", "login"),
                },
                Variable::Field {
                    name: "IP".to_owned(),
                    field: "status.podIP".to_owned(),
                },
            ]
        );
        assert!(!format!("{setup:?}").contains("hunter2"));
        let mounts = setup.mounts.iter();
        let mounts: Vec<_> = mounts
            .map(|it| (&*it.path, it.is_read_only, it.from.clone()))
            .collect();
        assert_eq!(
            mounts,
            [
                (
                    "/etc/web",
                    true,
                    MountSource::Resource(link("ConfigMap", "web"))
                ),
                (
                    "/data",
                    false,
                    MountSource::Resource(link("PersistentVolumeClaim", "data-0"))
                ),
                ("/tmp", false, MountSource::Empty),
                ("/logs", false, MountSource::Node("/var/log".to_owned())),
                ("/odd", false, MountSource::Other("odd".to_owned())),
            ]
        );
    }
}
