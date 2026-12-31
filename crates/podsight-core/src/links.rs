//! How resources point at each other.

use std::collections::BTreeSet;

use k8s_openapi::{
    api::core::v1::{Container, Pod, Volume},
    serde_json::Value,
};

use crate::{ResourceKind, ResourceRef};

/// Another resource, the way Kubernetes writes it down: with the name of its
/// kind. To open it, the cluster has to say which kind that is.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Link {
    pub kind: String,
    pub name: String,
    group: String,
    namespace: String,
}

impl Link {
    pub(crate) fn new(api_version: &str, kind: &str, namespace: &str, name: &str) -> Self {
        // Without a group, there is only a version.
        let group = api_version.split_once('/').map_or("", |(group, _)| group);
        Self {
            kind: kind.to_owned(),
            name: name.to_owned(),
            group: group.to_owned(),
            namespace: namespace.to_owned(),
        }
    }

    pub fn node(name: &str) -> Self {
        Self::new("v1", "Node", "", name)
    }

    pub fn namespace(name: &str) -> Self {
        Self::new("v1", "Namespace", "", name)
    }

    /// `kinds` are all that the cluster has.
    pub fn find(&self, kinds: &[ResourceKind]) -> Option<ResourceRef> {
        let mut kinds = kinds.iter();
        let kind = kinds.find(|kind| kind.group == self.group && kind.name == self.kind)?;
        let namespace = if kind.is_namespaced {
            &self.namespace
        } else {
            ""
        };
        Some(ResourceRef::new(kind.clone(), namespace, &self.name))
    }

    fn read(value: &Value, namespace: &str) -> Option<Self> {
        let text = |field: &str| value.get(field)?.as_str();
        // Older events leave out the version of what they are about.
        let api_version = text("apiVersion").unwrap_or("v1");
        let namespace = text("namespace").unwrap_or(namespace);
        Some(Self::new(
            api_version,
            text("kind")?,
            namespace,
            text("name")?,
        ))
    }
}

/// What created something, starting with what someone made by hand if that is
/// known.
pub(crate) fn makers(object: &Value) -> Vec<Link> {
    let text = |path: &str| object.pointer(path).and_then(Value::as_str);
    let namespace = text("/metadata/namespace").unwrap_or_default();
    let owner = controller(object).and_then(|owner| Link::read(owner, namespace));
    owner.or_else(|| release(object)).into_iter().collect()
}

/// The one that decides over it. There is at most one.
pub(crate) fn controller(object: &Value) -> Option<&Value> {
    let owners = object.pointer("/metadata/ownerReferences")?.as_array()?;
    let is_controller = |owner: &&Value| owner.get("controller") == Some(&Value::Bool(true));
    owners.iter().find(is_controller)
}

/// The release of Helm that a resource is part of.
///
/// A Deployment copies its annotations to its ReplicaSets, also those of Helm.
/// But Helm knows nothing about those, so an owner counts for more.
pub(crate) fn release(object: &Value) -> Option<Link> {
    if controller(object).is_some() {
        return None;
    }
    let annotations = object.pointer("/metadata/annotations")?;
    release_in(|name| annotations.get(name)?.as_str())
}

pub(crate) fn release_of_pod(pod: &Pod) -> Option<Link> {
    let mut owners = pod.metadata.owner_references.iter().flatten();
    if owners.any(|owner| owner.controller == Some(true)) {
        return None;
    }
    let annotations = pod.metadata.annotations.as_ref()?;
    release_in(|name| annotations.get(name).map(String::as_str))
}

/// Helm notes this on everything it makes. The label that says "managed by
/// Helm" is only a habit of charts, and also there without Helm.
fn release_in<'a>(text: impl Fn(&str) -> Option<&'a str>) -> Option<Link> {
    let ResourceKind { group, name, .. } = ResourceKind::release();
    Some(Link::new(
        &format!("{group}/v1"),
        &name,
        text("meta.helm.sh/release-namespace")?,
        text("meta.helm.sh/release-name")?,
    ))
}

/// The same for a pod. A Deployment makes a ReplicaSet for each version, and
/// that makes the pods. It says so in the names, so there is no need to ask.
pub(crate) fn makers_of_pod(pod: &Pod) -> Vec<Link> {
    let namespace = pod.metadata.namespace.as_deref().unwrap_or_default();
    let mut owners = pod.metadata.owner_references.iter().flatten();
    let Some(owner) = owners.find(|owner| owner.controller == Some(true)) else {
        return release_of_pod(pod).into_iter().collect();
    };
    let owner = Link::new(&owner.api_version, &owner.kind, namespace, &owner.name);
    let labels = pod.metadata.labels.as_ref();
    let version = labels.and_then(|labels| labels.get("pod-template-hash"));
    let name = version.and_then(|version| {
        let name = owner.name.strip_suffix(&**version)?;
        name.strip_suffix('-')
    });
    let is_replica_set = owner.group == "apps" && owner.kind == "ReplicaSet";
    let deployment = name.filter(|_| is_replica_set);
    let deployment = deployment.map(|name| Link::new("apps/v1", "Deployment", namespace, name));
    deployment.into_iter().chain([owner]).collect()
}

/// The config and storage that a pod needs, by kind and name.
pub(crate) fn needs_of_pod(pod: &Pod) -> Vec<Link> {
    let namespace = pod.metadata.namespace.as_deref().unwrap_or_default();
    let Some(spec) = &pod.spec else {
        return Vec::new();
    };
    let mut names = BTreeSet::new();
    let pull_secrets = spec.image_pull_secrets.iter().flatten();
    names.extend(pull_secrets.map(|secret| ("Secret", &*secret.name)));
    for volume in spec.volumes.iter().flatten() {
        names.extend(needs_of_volume(volume));
    }
    let init = spec.init_containers.iter().flatten();
    for container in init.chain(&spec.containers) {
        names.extend(needs_of_container(container));
    }
    let names = names.into_iter().filter(|(_, name)| !name.is_empty());
    names
        .map(|(kind, name)| Link::new("v1", kind, namespace, name))
        .collect()
}

fn needs_of_volume(volume: &Volume) -> Vec<(&'static str, &str)> {
    let mut names = Vec::new();
    if let Some(config) = &volume.config_map {
        names.push(("ConfigMap", &*config.name));
    }
    if let Some(name) = volume
        .secret
        .as_ref()
        .and_then(|it| it.secret_name.as_ref())
    {
        names.push(("Secret", name));
    }
    if let Some(claim) = &volume.persistent_volume_claim {
        names.push(("PersistentVolumeClaim", &claim.claim_name));
    }
    let projected = volume.projected.iter().flat_map(|it| &it.sources);
    for source in projected.flatten() {
        if let Some(config) = &source.config_map {
            names.push(("ConfigMap", &config.name));
        }
        if let Some(secret) = &source.secret {
            names.push(("Secret", &secret.name));
        }
    }
    // Every pod gets this one by itself.
    names.retain(|(_, name)| *name != "kube-root-ca.crt");
    names
}

fn needs_of_container(container: &Container) -> Vec<(&'static str, &str)> {
    let mut names = Vec::new();
    for source in container.env_from.iter().flatten() {
        if let Some(config) = &source.config_map_ref {
            names.push(("ConfigMap", &*config.name));
        }
        if let Some(secret) = &source.secret_ref {
            names.push(("Secret", &*secret.name));
        }
    }
    let variables = container.env.iter().flatten();
    for source in variables.filter_map(|variable| variable.value_from.as_ref()) {
        if let Some(config) = &source.config_map_key_ref {
            names.push(("ConfigMap", &*config.name));
        }
        if let Some(secret) = &source.secret_key_ref {
            names.push(("Secret", &*secret.name));
        }
    }
    names
}

/// What else a resource is about, with what to call that.
pub(crate) fn mentions(kind: &ResourceKind, object: &Value) -> Vec<(&'static str, Link)> {
    let text = |path: &str| object.pointer(path).and_then(Value::as_str);
    let namespace = text("/metadata/namespace").unwrap_or_default();
    let read = |path: &str| Link::read(object.pointer(path)?, namespace);
    let mention = match &*kind.key() {
        "events" => ("About", read("/involvedObject")),
        "horizontalpodautoscalers.autoscaling" => ("Scales", read("/spec/scaleTargetRef")),
        "persistentvolumeclaims" => {
            let name = text("/spec/volumeName").filter(|name| !name.is_empty());
            let volume = name.map(|name| Link::new("v1", "PersistentVolume", "", name));
            ("Uses", volume)
        }
        "persistentvolumes" => ("Used by", read("/spec/claimRef")),
        _ => return Vec::new(),
    };
    let (title, link) = mention;
    link.map(|link| (title, link)).into_iter().collect()
}

#[cfg(test)]
mod tests {
    use k8s_openapi::serde_json::{self, json};

    use super::*;

    fn shown(links: &[Link]) -> Vec<String> {
        let links = links.iter();
        links
            .map(|link| format!("{} {}", link.kind, link.name))
            .collect()
    }

    #[test]
    fn a_pod_knows_its_deployment() {
        let makers = |hash: &str, api_version: &str, kind: &str| {
            let pod = json!({ "metadata": {
                "namespace": "shop",
                "labels": { "pod-template-hash": hash },
                "ownerReferences": [
                    { "apiVersion": "v1", "kind": "Other", "name": "x", "uid": "1" },
                    { "apiVersion": api_version, "kind": kind, "name": "web-7d", "uid": "1", "controller": true },
                ],
            } });
            shown(&makers_of_pod(&serde_json::from_value(pod).expect("a pod")))
        };
        assert_eq!(
            makers("7d", "apps/v1", "ReplicaSet"),
            ["Deployment web", "ReplicaSet web-7d"]
        );
        assert_eq!(makers("8e", "apps/v1", "ReplicaSet"), ["ReplicaSet web-7d"]);
        // Someone else's kind can work in another way.
        assert_eq!(
            makers("7d", "example.com/v1", "ReplicaSet"),
            ["ReplicaSet web-7d"]
        );
    }

    #[test]
    fn only_what_helm_made_itself_is_part_of_a_release() {
        let object = |more: Value| {
            let mut object = json!({ "metadata": {
                "namespace": "shop",
                "annotations": {
                    "meta.helm.sh/release-name": "web",
                    "meta.helm.sh/release-namespace": "tools",
                },
            } });
            let fields = more.as_object().expect("fields").clone();
            let metadata = object["metadata"].as_object_mut();
            metadata.expect("metadata").extend(fields);
            object
        };
        let check = |object: &Value, expected: &[&str]| {
            let found: Vec<_> = release(object).into_iter().collect();
            assert_eq!(shown(&found), expected);
            let pod = serde_json::from_value(object.clone()).expect("a pod");
            let found: Vec<_> = release_of_pod(&pod).into_iter().collect();
            assert_eq!(shown(&found), expected);
        };
        let made = object(json!({}));
        check(&made, &["Release web"]);
        assert_eq!(shown(&makers(&made)), ["Release web"]);
        assert_eq!(release(&made).expect("a release").namespace, "tools");
        // A ReplicaSet has the annotations of its Deployment.
        let owner = json!({
            "apiVersion": "apps/v1", "kind": "Deployment", "name": "web", "uid": "1", "controller": true,
        });
        let copied = object(json!({ "ownerReferences": [owner] }));
        check(&copied, &[]);
        assert_eq!(shown(&makers(&copied)), ["Deployment web"]);
        // `helm template` and other tools leave only this.
        let labels = json!({ "app.kubernetes.io/managed-by": "Helm" });
        check(&json!({ "metadata": { "labels": labels } }), &[]);
    }

    #[test]
    fn a_pod_lists_what_it_needs_once() {
        let pod = json!({ "spec": {
            "imagePullSecrets": [{ "name": "registry" }],
            "volumes": [
                { "name": "a", "configMap": { "name": "settings" } },
                { "name": "b", "persistentVolumeClaim": { "claimName": "data" } },
                { "name": "c", "projected": { "sources": [
                    { "configMap": { "name": "kube-root-ca.crt" } }, { "secret": { "name": "cert" } },
                ] } },
            ],
            "containers": [{ "name": "app",
                "envFrom": [{ "configMapRef": { "name": "settings" } }],
                "env": [{ "name": "PASSWORD", "valueFrom": { "secretKeyRef": { "name": "login", "key": "p" } } }],
            }],
        } });
        let needs = needs_of_pod(&serde_json::from_value(pod).expect("a pod"));
        assert_eq!(
            shown(&needs),
            [
                "ConfigMap settings",
                "PersistentVolumeClaim data",
                "Secret cert",
                "Secret login",
                "Secret registry",
            ]
        );
    }

    #[test]
    fn a_link_leads_to_a_kind_that_the_cluster_has() {
        let kinds = [
            ResourceKind::new("", "v1", "nodes", "Node", false),
            ResourceKind::new("apps", "v1", "deployments", "Deployment", true),
        ];
        let find = |api_version: &str, kind: &str| {
            Link::new(api_version, kind, "shop", "web").find(&kinds)
        };
        // Another version of the same kind is the same resource.
        let deployment = find("apps/v1beta1", "Deployment").expect("a deployment");
        assert_eq!(deployment.kind, kinds[1]);
        assert_eq!(deployment.namespace, "shop");
        assert_eq!(find("v1", "Node").expect("a node").namespace, "");
        assert_eq!(find("example.com/v1", "Deployment"), None);
    }

    #[test]
    fn an_event_leads_to_what_it_is_about() {
        let events = ResourceKind::new("", "v1", "events", "Event", true);
        let event = json!({
            "metadata": { "namespace": "default" },
            "involvedObject": { "kind": "Pod", "apiVersion": "v1", "namespace": "shop", "name": "web" },
        });
        let mentions = mentions(&events, &event);
        assert_eq!(mentions[0].0, "About");
        let pod = mentions[0].1.find(&[ResourceKind::pod()]).expect("a pod");
        assert_eq!(pod.namespace, "shop");
    }
}
