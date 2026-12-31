//! Which kinds of resources a cluster has, also those that this version of
//! PodSight has never heard of.

use kube::{
    Client,
    core::ApiResource,
    discovery::{self, ApiCapabilities, ApiGroup, Discovery, Scope, verbs},
};

use crate::{Action, Result, change, status::WITH_HEALTH};

/// The groups that are part of Kubernetes. Everything else was added to the
/// cluster by someone.
const BUILT_IN: [&str; 25] = [
    "",
    "admissionregistration.k8s.io",
    "apiextensions.k8s.io",
    "apiregistration.k8s.io",
    "apps",
    "authentication.k8s.io",
    "authorization.k8s.io",
    "autoscaling",
    "batch",
    "certificates.k8s.io",
    "coordination.k8s.io",
    "discovery.k8s.io",
    "events.k8s.io",
    "extensions",
    "flowcontrol.apiserver.k8s.io",
    "internal.apiserver.k8s.io",
    "metrics.k8s.io",
    "networking.k8s.io",
    "node.k8s.io",
    "policy",
    "rbac.authorization.k8s.io",
    "resource.k8s.io",
    "scheduling.k8s.io",
    "storage.k8s.io",
    "storagemigration.k8s.io",
];

/// A kind of resource, such as Deployment.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ResourceKind {
    /// Empty for the oldest kinds, such as Pod and Service.
    pub group: String,
    pub version: String,
    /// As in the address of the API: `deployments`.
    pub plural: String,
    /// As in YAML: `Deployment`.
    pub name: String,
    /// Whether it lives in a namespace. A Node, for example, does not.
    pub is_namespaced: bool,
}

impl ResourceKind {
    pub fn new(group: &str, version: &str, plural: &str, name: &str, is_namespaced: bool) -> Self {
        Self {
            group: group.to_owned(),
            version: version.to_owned(),
            plural: plural.to_owned(),
            name: name.to_owned(),
            is_namespaced,
        }
    }

    pub fn pod() -> Self {
        Self::new("", "v1", "pods", "Pod", true)
    }

    /// Unique in a cluster, and the same after an upgrade to a new version:
    /// `deployments.apps`, or only `pods`.
    pub fn key(&self) -> String {
        if self.group.is_empty() {
            self.plural.clone()
        } else {
            format!("{}.{}", self.plural, self.group)
        }
    }

    /// Whether it makes pods that belong together and do the same work.
    pub fn is_workload(&self) -> bool {
        matches!(
            &*self.key(),
            "deployments.apps"
                | "statefulsets.apps"
                | "daemonsets.apps"
                | "replicasets.apps"
                | "jobs.batch"
        )
    }

    /// For titles: `Deployments`, `Ingresses` or `NetworkPolicies`.
    pub fn title(&self) -> String {
        let name = self.name.to_lowercase();
        if let Some(ending) = self.plural.strip_prefix(&name) {
            format!("{}{ending}", self.name)
        } else if let (Some(stem), true) =
            (self.name.strip_suffix('y'), self.plural.ends_with("ies"))
        {
            format!("{stem}ies")
        } else {
            self.name.clone()
        }
    }

    /// Several of them in a sentence. Names of several words stay as they are
    /// in the documentation: `services`, but `ConfigMaps`.
    pub fn noun(&self) -> String {
        self.in_sentence(self.title())
    }

    /// One of them in a sentence.
    pub fn singular(&self) -> String {
        self.in_sentence(self.name.clone())
    }

    fn in_sentence(&self, name: String) -> String {
        let is_word = !self.name.chars().skip(1).any(char::is_uppercase);
        if is_word && !self.is_custom() {
            name.to_lowercase()
        } else {
            name
        }
    }

    /// Whether someone added it to the cluster.
    pub fn is_custom(&self) -> bool {
        *self != Self::release() && !BUILT_IN.contains(&self.group.as_str())
    }

    pub fn namespace() -> Self {
        Self::new("", "v1", "namespaces", "Namespace", false)
    }

    /// What Helm installed. Kubernetes doesn't have such a kind, but it is
    /// something with a name in a namespace as well, so PodSight treats it as
    /// one.
    pub fn release() -> Self {
        Self::new("helm.sh", "v1", "releases", "Release", true)
    }

    pub fn job() -> Self {
        Self::new("batch", "v1", "jobs", "Job", true)
    }

    pub fn service() -> Self {
        Self::new("", "v1", "services", "Service", true)
    }

    /// Whether its resources can need attention, as far as PodSight knows.
    pub fn has_health(&self) -> bool {
        *self == Self::pod() || WITH_HEALTH.contains(&&*self.key())
    }

    pub(crate) fn api(&self) -> ApiResource {
        let api_version = if self.group.is_empty() {
            self.version.clone()
        } else {
            format!("{}/{}", self.group, self.version)
        };
        ApiResource {
            group: self.group.clone(),
            version: self.version.clone(),
            api_version,
            kind: self.name.clone(),
            plural: self.plural.clone(),
        }
    }
}

/// One resource in a cluster.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ResourceRef {
    pub kind: ResourceKind,
    /// Empty if the kind is not namespaced.
    pub namespace: String,
    pub name: String,
}

impl ResourceRef {
    pub fn new(kind: ResourceKind, namespace: &str, name: &str) -> Self {
        Self {
            kind,
            namespace: namespace.to_owned(),
            name: name.to_owned(),
        }
    }

    /// `None` for something that is in no namespace.
    pub fn namespace(&self) -> Option<&str> {
        self.kind.is_namespaced.then_some(&self.namespace)
    }

    /// Limits a list to this one.
    pub(crate) fn selector(&self) -> String {
        format!("metadata.name={}", self.name)
    }

    /// What needs permission, for messages.
    pub(crate) fn action(&self) -> String {
        self.with_verb("see")
    }

    pub(crate) fn to_do(&self, action: Action) -> String {
        self.with_verb(action.verb())
    }

    fn with_verb(&self, verb: &str) -> String {
        let noun = self.kind.noun();
        match self.namespace() {
            Some(namespace) => format!("{verb} the {noun} in namespace {namespace}"),
            None => format!("{verb} the {noun}"),
        }
    }
}

/// A kind that a cluster has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundKind {
    pub kind: ResourceKind,
    /// What the cluster can do with it. The user may not be allowed to.
    pub actions: Vec<Action>,
}

/// Finds all kinds that can be listed and followed, sorted by name.
pub(crate) async fn discover(client: Client) -> Result<Vec<FoundKind>> {
    let mut kinds: Vec<_> = match Discovery::new(client.clone()).run_aggregated().await {
        Ok(found) if found.groups().next().is_some() => found.groups().flat_map(kinds_in).collect(),
        // Before Kubernetes 1.26, the answer has another form, which kube-rs
        // reads as an empty one. Then each group has to be asked for. Skip those
        // that don't answer: an add-on that is down should not hide the rest.
        _ => {
            let mut kinds = kinds_in(&discovery::group(&client, ApiGroup::CORE_GROUP).await?);
            for group in client.list_api_groups().await?.groups {
                match discovery::group(&client, &group.name).await {
                    Ok(group) => kinds.extend(kinds_in(&group)),
                    Err(error) => tracing::warn!(%error, group.name, "a group did not answer"),
                }
            }
            kinds
        }
    };
    // Events are in two groups. They are the same ones.
    kinds.retain(|it| it.kind.group != "events.k8s.io");
    if kinds.iter().any(|it| it.kind.key() == "secrets") {
        kinds.push(FoundKind {
            kind: ResourceKind::release(),
            // Those are for Helm itself.
            actions: Vec::new(),
        });
    }
    kinds.sort_by(|a, b| (&a.kind.name, &a.kind.group).cmp(&(&b.kind.name, &b.kind.group)));
    Ok(kinds)
}

fn kinds_in(group: &ApiGroup) -> Vec<FoundKind> {
    let resources = group.resources_by_stability().into_iter();
    resources
        .filter(|(_, can)| {
            can.supports_operation(verbs::LIST) && can.supports_operation(verbs::WATCH)
        })
        .map(|(kind, can)| {
            let kind = ResourceKind {
                group: kind.group,
                version: kind.version,
                plural: kind.plural,
                name: kind.kind,
                is_namespaced: can.scope == Scope::Namespaced,
            };
            FoundKind {
                actions: actions(&kind, &can),
                kind,
            }
        })
        .collect()
}

fn actions(kind: &ResourceKind, can: &ApiCapabilities) -> Vec<Action> {
    let can_scale = |(part, can): &(ApiResource, ApiCapabilities)| {
        part.plural == "scale" && can.supports_operation(verbs::PATCH)
    };
    let mut actions = Vec::new();
    if change::can_restart(kind) && can.supports_operation(verbs::PATCH) {
        actions.push(Action::Restart);
    }
    if can.subresources.iter().any(can_scale) {
        actions.push(Action::Scale);
    }
    if can.supports_operation(verbs::GET) && can.supports_operation(verbs::UPDATE) {
        actions.push(Action::Edit);
    }
    if can.supports_operation(verbs::DELETE) {
        actions.push(Action::Delete);
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_plural() {
        for (name, plural, title) in [
            ("Deployment", "deployments", "Deployments"),
            ("Ingress", "ingresses", "Ingresses"),
            ("NetworkPolicy", "networkpolicies", "NetworkPolicies"),
            ("Endpoints", "endpoints", "Endpoints"),
            ("Mouse", "mice", "Mouse"),
        ] {
            let kind = ResourceKind::new("", "v1", plural, name, true);
            assert_eq!(kind.title(), title);
        }
    }

    #[test]
    fn names_fit_in_a_sentence() {
        assert_eq!(ResourceKind::pod().noun(), "pods");
        assert_eq!(ResourceKind::pod().singular(), "pod");
        let kind = ResourceKind::new("", "v1", "configmaps", "ConfigMap", true);
        assert_eq!(kind.noun(), "ConfigMaps");
        let kind = ResourceKind::new("example.com", "v1", "widgets", "Widget", true);
        assert_eq!(kind.noun(), "Widgets");
    }

    #[test]
    fn a_kind_is_custom_when_kubernetes_does_not_have_it() {
        let is_custom = |group| ResourceKind::new(group, "v1", "a", "A", true).is_custom();
        assert!(!is_custom(""));
        assert!(!is_custom("networking.k8s.io"));
        assert!(is_custom("cert-manager.io"));
        // Made by the Kubernetes project, but not part of it.
        assert!(is_custom("gateway.networking.k8s.io"));
    }
}
