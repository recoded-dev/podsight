//! Sorts the kinds of resources for the sidebar, so that someone who doesn't
//! know Kubernetes well sees the ones that matter first.

use podsight_core::ResourceKind;

/// By [`ResourceKind::key`], in the order of the sidebar.
const GROUPS: [(&str, &[&str]); 5] = [
    (
        "Workloads",
        &[
            "pods",
            "deployments.apps",
            "statefulsets.apps",
            "daemonsets.apps",
            "jobs.batch",
            "cronjobs.batch",
            "replicasets.apps",
            "horizontalpodautoscalers.autoscaling",
        ],
    ),
    (
        "Network",
        &[
            "services",
            "ingresses.networking.k8s.io",
            "networkpolicies.networking.k8s.io",
            "endpointslices.discovery.k8s.io",
        ],
    ),
    (
        "Config",
        &[
            "configmaps",
            "secrets",
            "persistentvolumeclaims",
            "serviceaccounts",
        ],
    ),
    ("Helm", &["releases.helm.sh"]),
    (
        "Cluster",
        &[
            "nodes",
            "namespaces",
            "events",
            "persistentvolumes",
            "storageclasses.storage.k8s.io",
        ],
    ),
];

#[derive(Debug, PartialEq)]
pub struct KindGroup {
    pub title: String,
    pub kinds: Vec<ResourceKind>,
    /// Groups inside this one.
    pub groups: Vec<KindGroup>,
}

/// Kinds that the cluster doesn't have are left out, and so are groups that
/// would be empty. `kinds` has to be sorted by name.
pub fn group_kinds(kinds: &[ResourceKind]) -> Vec<KindGroup> {
    let group = |title: &str, kinds: Vec<ResourceKind>| KindGroup {
        title: title.to_owned(),
        kinds,
        groups: Vec::new(),
    };
    let mut groups: Vec<_> = GROUPS
        .iter()
        .map(|(title, keys)| {
            let found = keys
                .iter()
                .filter_map(|key| kinds.iter().find(|kind| kind.key() == *key));
            group(title, found.cloned().collect())
        })
        .collect();

    let is_known = |kind: &ResourceKind| {
        let mut keys = GROUPS.iter().flat_map(|(_, keys)| *keys);
        keys.any(|key| *key == kind.key())
    };
    let (custom, built_in): (Vec<_>, Vec<_>) =
        kinds.iter().cloned().partition(|kind| kind.is_custom());
    let rest: Vec<_> = built_in
        .into_iter()
        .filter(|kind| !is_known(kind))
        .collect();
    if let Some(cluster) = groups.last_mut().filter(|_| !rest.is_empty()) {
        cluster.groups.push(group("More", rest));
    }

    let mut names: Vec<_> = custom.iter().map(|kind| kind.group.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    let custom_groups = names.into_iter().map(|name| {
        let kinds = custom.iter().filter(|kind| kind.group == name);
        group(name, kinds.cloned().collect())
    });
    groups.push(KindGroup {
        groups: custom_groups.collect(),
        ..group("Custom resources", Vec::new())
    });
    groups.retain(|group| !group.kinds.is_empty() || !group.groups.is_empty());
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn important_kinds_come_first_and_the_rest_is_grouped() {
        let kind = |group, plural, name| ResourceKind::new(group, "v1", plural, name, true);
        let kinds = [
            kind("cert-manager.io", "certificates", "Certificate"),
            kind("apps", "controllerrevisions", "ControllerRevision"),
            kind("apps", "deployments", "Deployment"),
            kind("", "nodes", "Node"),
            ResourceKind::pod(),
            kind("example.com", "widgets", "Widget"),
        ];
        let lines: Vec<_> = group_kinds(&kinds)
            .iter()
            .map(|group| {
                let titles = |group: &KindGroup| {
                    let titles = group.kinds.iter().map(ResourceKind::title);
                    format!("{}: {}", group.title, titles.collect::<Vec<_>>().join(" "))
                };
                let inner = group.groups.iter().map(titles).collect::<Vec<_>>();
                format!("{} [{}]", titles(group), inner.join(", "))
            })
            .collect();
        assert_eq!(
            lines,
            [
                "Workloads: Pods Deployments []",
                "Cluster: Nodes [More: ControllerRevisions]",
                "Custom resources:  [cert-manager.io: Certificates, example.com: Widgets]",
            ]
        );
    }
}
