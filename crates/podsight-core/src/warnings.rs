//! Why a change may not do what the user expects.

use k8s_openapi::serde_json::Value;

use crate::{Action, ResourceKind, ResourceRef};

/// Tools that hold on to what they installed, and the label or annotation that
/// they leave behind.
const TOOLS: [(&str, &str); 5] = [
    ("argocd.argoproj.io/tracking-id", "Argo CD"),
    ("argocd.argoproj.io/instance", "Argo CD"),
    ("kustomize.toolkit.fluxcd.io/name", "Flux"),
    ("helm.toolkit.fluxcd.io/name", "Flux"),
    ("app.kubernetes.io/managed-by", "Helm"),
];

/// `autoscalers` is the answer to a list of them, if there is one.
pub(crate) fn warnings(
    about: &ResourceRef,
    object: &Value,
    action: Action,
    owner: Option<&str>,
    autoscalers: Option<&Value>,
) -> Vec<String> {
    let mut warnings = Vec::new();
    // What deleting does with an owner is more than a warning, so the dialog
    // explains it.
    if let Some(owner) = owner.filter(|_| action != Action::Delete) {
        warnings.push(format!(
            "{owner} made this and may undo the change. If it does, change {owner} instead."
        ));
    }
    if action == Action::Scale {
        warnings.extend(autoscalers.and_then(|list| autoscaler(about, list)));
    }
    if action == Action::Restart {
        warnings.extend(stuck_restart(object));
    }
    // A tool compares what it installed with what there is. A restart leaves
    // that alone.
    if action != Action::Restart {
        warnings.extend(tool(object).map(|tool| {
            match tool {
                "Helm" => {
                    "Helm installed this. The next upgrade with Helm may undo the change, so \
                       make it there too."
                        .to_owned()
                }
                tool => format!(
                    "{tool} manages this and may undo the change within minutes. Make it where \
                 {tool} gets it from instead, usually a Git repository."
                ),
            }
        }));
    }
    warnings
}

fn tool(object: &Value) -> Option<&'static str> {
    let metadata = object.get("metadata")?;
    let find = |name: &str| {
        let mut places = ["labels", "annotations"].iter();
        places.find_map(|place| metadata.get(place)?.get(name)?.as_str())
    };
    let mut tools = TOOLS.iter();
    // Other tools write their own name into the last one.
    let found = tools.find(|(mark, tool)| {
        find(mark).is_some_and(|value| *mark != "app.kubernetes.io/managed-by" || value == *tool)
    });
    found.map(|(_, tool)| *tool)
}

fn autoscaler(about: &ResourceRef, list: &Value) -> Option<String> {
    let group = |api_version: &str| {
        let group = api_version.split_once('/').map_or("", |(group, _)| group);
        group.to_owned()
    };
    let mut items = list.get("items")?.as_array()?.iter();
    let found = items.find(|item| {
        let target = |field: &str| {
            let value = item.pointer("/spec/scaleTargetRef")?.get(field)?;
            value.as_str()
        };
        target("kind") == Some(&about.kind.name)
            && target("name") == Some(&about.name)
            && target("apiVersion").is_none_or(|version| group(version) == about.kind.group)
    })?;
    let name = found.pointer("/metadata/name")?.as_str()?;
    let least = found.pointer("/spec/minReplicas").and_then(Value::as_u64);
    let most = found.pointer("/spec/maxReplicas")?.as_u64()?;
    Some(format!(
        "HorizontalPodAutoscaler {name} chooses this number by itself, between {} and {most}. \
         Yours won't last, unless it is 0. Change the autoscaler instead.",
        least.unwrap_or(1)
    ))
}

/// Some don't replace their pods until someone does something else.
fn stuck_restart(object: &Value) -> Option<String> {
    if object.pointer("/spec/paused") == Some(&true.into()) {
        return Some(
            "Its updates are paused. The restart waits until they are resumed.".to_owned(),
        );
    }
    let strategy = object.pointer("/spec/updateStrategy/type");
    (strategy.and_then(Value::as_str) == Some("OnDelete")).then(|| {
        "It only replaces a pod when someone deletes it. The restart waits for that.".to_owned()
    })
}

/// Where the autoscalers are that can be about it. Kubernetes has had this
/// version of them all along.
pub(crate) fn autoscalers(about: &ResourceRef) -> Option<ResourceRef> {
    let kind = ResourceKind::new(
        "autoscaling",
        "v1",
        "horizontalpodautoscalers",
        "HorizontalPodAutoscaler",
        true,
    );
    about
        .namespace()
        .map(|namespace| ResourceRef::new(kind, namespace, ""))
}

#[cfg(test)]
mod tests {
    use k8s_openapi::serde_json::json;

    use super::*;

    fn web() -> ResourceRef {
        let kind = ResourceKind::new("apps", "v1", "deployments", "Deployment", true);
        ResourceRef::new(kind, "shop", "web")
    }

    fn warn(object: &Value, action: Action) -> String {
        warnings(&web(), object, action, None, None).join(" ")
    }

    #[test]
    fn knows_the_tools_that_undo_changes() {
        let helm = json!({ "metadata": { "labels": { "app.kubernetes.io/managed-by": "Helm" } } });
        assert!(warn(&helm, Action::Scale).starts_with("Helm installed this."));
        assert!(warn(&helm, Action::Delete).starts_with("Helm installed this."));
        assert_eq!(warn(&helm, Action::Restart), "");

        // Argo CD can install things from a Helm chart. Then it decides.
        let mut argo = helm;
        argo["metadata"]["annotations"] = json!({ "argocd.argoproj.io/tracking-id": "shop:web" });
        assert!(warn(&argo, Action::Scale).starts_with("Argo CD manages this"));

        let other = json!({ "metadata": { "labels": { "app.kubernetes.io/managed-by": "me" } } });
        assert_eq!(warn(&other, Action::Scale), "");
    }

    #[test]
    fn finds_the_autoscaler_of_a_workload() {
        let autoscaler = |name: &str, api_version: &str, target: &str| {
            json!({
                "metadata": { "name": name },
                "spec": {
                    "scaleTargetRef": {
                        "apiVersion": api_version, "kind": "Deployment", "name": target,
                    },
                    "maxReplicas": 5,
                },
            })
        };
        let list = json!({ "items": [
            autoscaler("a", "apps/v1", "api"),
            autoscaler("b", "example.com/v1", "web"),
            autoscaler("c", "apps/v1", "web"),
        ]});
        let warn = |action| warnings(&web(), &json!({}), action, None, Some(&list)).join(" ");
        assert_eq!(
            warn(Action::Scale),
            "HorizontalPodAutoscaler c chooses this number by itself, between 1 and 5. \
             Yours won't last, unless it is 0. Change the autoscaler instead."
        );
        assert_eq!(warn(Action::Restart), "");
    }

    #[test]
    fn a_restart_can_wait_for_something() {
        let paused = json!({ "spec": { "paused": true } });
        assert!(warn(&paused, Action::Restart).contains("paused"));
        let on_delete = json!({ "spec": { "updateStrategy": { "type": "OnDelete" } } });
        assert!(warn(&on_delete, Action::Restart).contains("when someone deletes it"));
        assert_eq!(warn(&on_delete, Action::Scale), "");
        assert_eq!(warn(&json!({}), Action::Restart), "");
    }

    #[test]
    fn an_owner_may_undo_a_change() {
        let warn = |action| warnings(&web(), &json!({}), action, Some("Shop shop"), None);
        assert!(warn(Action::Scale)[0].starts_with("Shop shop made this and may undo"));
        assert!(warn(Action::Delete).is_empty(), "the dialog explains it");
    }
}
