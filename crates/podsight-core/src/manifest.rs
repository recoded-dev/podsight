//! A resource the way Kubernetes stores it, as YAML.
//!
//! It can hold passwords, so nothing here may write it to disk or to `tracing`.

use std::fmt;

use k8s_openapi::serde_json::{self, Value};
use kube::core::{ApiResource, DynamicObject};
use serde_saphyr::SerializerOptions;

/// What `kubectl apply` was given, as JSON.
pub(crate) const LAST_APPLIED: &str = "kubectl.kubernetes.io/last-applied-configuration";
const HIDDEN: &str = "••••••••";

#[derive(PartialEq, Eq)]
pub struct Manifest {
    full: String,
    /// Without the values of environment variables and Secrets, if there are any.
    masked: Option<String>,
}

/// Leaves out the text, which can hold passwords.
impl fmt::Debug for Manifest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Manifest").finish_non_exhaustive()
    }
}

impl Manifest {
    pub(crate) fn new(object: &DynamicObject, kind: &ApiResource) -> Self {
        let is_secret = kind.group.is_empty() && kind.kind == "Secret";
        let hide = if is_secret { hide_secret } else { hide };
        let mut value = serde_json::to_value(object).unwrap_or_default();
        if let Some(fields) = value.as_object_mut() {
            // Kubernetes leaves these out of the items in a list.
            let mut add = |name: &str, text: &str| {
                fields.entry(name).or_insert_with(|| text.into());
            };
            add("apiVersion", &kind.api_version);
            add("kind", &kind.kind);
        }
        // Who changed which field. Long, and `kubectl` leaves it out as well.
        if let Some(metadata) = value.get_mut("metadata").and_then(Value::as_object_mut) {
            metadata.remove("managedFields");
        }
        // The order otherwise depends on a feature of serde_json, which another
        // crate can turn on for the whole app.
        value.sort_all_objects();
        let full = write(&value);
        let has_hidden = hide(&mut value);
        let masked = has_hidden.then(|| write(&value));
        Self { full, masked }
    }

    pub fn has_hidden_values(&self) -> bool {
        self.masked.is_some()
    }

    /// Only ask for the values when the user wants to see them.
    pub fn yaml(&self, with_values: bool) -> &str {
        match &self.masked {
            Some(masked) if !with_values => masked,
            _ => &self.full,
        }
    }
}

fn write(value: &Value) -> String {
    let mut options = SerializerOptions::default();
    // Breaking up long lines is allowed in YAML, but hard to read and copy.
    options.folded_wrap_chars = usize::MAX;
    serde_saphyr::to_string_with_options(value, options)
        .unwrap_or_else(|_| "# PodSight could not write this as YAML.\n".to_owned())
}

/// Hides everything in a Secret but the names of its values.
fn hide_secret(value: &mut Value) -> bool {
    let mut has_hidden = hide_annotation(value, hide_secret);
    for field in ["data", "stringData"] {
        let fields = value.get_mut(field).and_then(Value::as_object_mut);
        for (_, value) in fields.into_iter().flatten() {
            *value = HIDDEN.into();
            has_hidden = true;
        }
    }
    has_hidden
}

/// The annotation holds the object once more, as text.
fn hide_annotation(value: &mut Value, hide: fn(&mut Value) -> bool) -> bool {
    let annotations = value.pointer_mut("/metadata/annotations");
    match annotations.and_then(|annotations| annotations.get_mut(LAST_APPLIED)) {
        Some(Value::String(text)) => hide_json(text, hide),
        _ => false,
    }
}

/// Hides the values of environment variables, wherever they are. Returns
/// whether there were any.
fn hide(value: &mut Value) -> bool {
    let mut has_hidden = false;
    match value {
        Value::Object(fields) => {
            for (name, value) in fields {
                has_hidden |= match (name.as_str(), value) {
                    ("env", Value::Array(variables)) => variables
                        .iter_mut()
                        .filter_map(|variable| variable.get_mut("value"))
                        .filter(|value| value.as_str() != Some(""))
                        .map(|value| *value = HIDDEN.into())
                        .count()
                        .gt(&0),
                    (LAST_APPLIED, Value::String(text)) => hide_json(text, hide),
                    (_, value) => hide(value),
                };
            }
        }
        Value::Array(items) => {
            for item in items {
                has_hidden |= hide(item);
            }
        }
        _ => {}
    }
    has_hidden
}

fn hide_json(text: &mut String, hide: fn(&mut Value) -> bool) -> bool {
    let Ok(mut value) = serde_json::from_str(text) else {
        HIDDEN.clone_into(text);
        return true;
    };
    let has_hidden = hide(&mut value);
    if has_hidden {
        *text = value.to_string();
    }
    has_hidden
}

#[cfg(test)]
mod tests {
    use k8s_openapi::{
        api::core::v1::{Pod, Secret},
        serde_json::json,
    };

    use super::*;

    fn manifest(object: Value) -> Manifest {
        let object = serde_json::from_value(object).expect("an object");
        Manifest::new(&object, &ApiResource::erase::<Pod>(&()))
    }

    #[test]
    fn looks_like_what_kubectl_shows() {
        let manifest = manifest(json!({
            "metadata": {
                "name": "web",
                "labels": { "version": "1.10", "on": "yes" },
                "managedFields": [{ "manager": "kubectl" }],
            },
            "spec": {
                "containers": [{ "name": "app", "args": ["one\ntwo", "a ".repeat(60)] }],
                "aFieldFromTheFuture": 1,
            },
        }));
        let long = "a ".repeat(60);
        assert_eq!(
            manifest.yaml(false),
            format!(
                r#"apiVersion: v1
kind: Pod
metadata:
  labels:
    "on": "yes"
    version: "1.10"
  name: web
spec:
  aFieldFromTheFuture: 1
  containers:
  - args:
    - |-
      one
      two
    - "{long}"
    name: app
"#
            )
        );
        assert!(!manifest.has_hidden_values());
    }

    #[test]
    fn values_of_variables_are_hidden() {
        let env = json!([
            { "name": "PASSWORD", "value": "hunter2" },
            { "name": "EMPTY", "value": "" },
            { "name": "TOKEN", "valueFrom": { "secretKeyRef": { "name": "api", "key": "token" } } },
        ]);
        let spec = json!({
            "containers": [{ "name": "app", "env": env }],
            "initContainers": [{ "name": "setup", "env": [{ "name": "OLD", "value": "swordfish" }] }],
        });
        let manifest = manifest(json!({
            "metadata": {
                "name": "web",
                "annotations": { LAST_APPLIED: json!({ "spec": spec }).to_string() },
            },
            "spec": spec,
        }));
        assert!(manifest.has_hidden_values());
        let masked = manifest.yaml(false);
        assert!(!masked.contains("hunter2"), "{masked}");
        assert!(!masked.contains("swordfish"), "{masked}");
        for kept in ["PASSWORD", "secretKeyRef", "value: \"\"", LAST_APPLIED] {
            assert!(masked.contains(kept), "{kept} is missing in {masked}");
        }
        let full = manifest.yaml(true);
        assert_eq!(full.matches("hunter2").count(), 2);
        assert_eq!(full.matches("swordfish").count(), 2);
        assert!(!format!("{manifest:?}").contains("hunter2"));
    }

    #[test]
    fn values_of_a_secret_are_hidden() {
        let secret = json!({
            "metadata": { "name": "login", "annotations": { "note": "kept" } },
            "type": "Opaque",
            "data": { "password": "aHVudGVyMg==", "empty": "" },
        });
        let mut applied = secret.clone();
        applied["stringData"] = json!({ "password": "hunter2" });
        let mut secret = secret;
        secret["metadata"]["annotations"][LAST_APPLIED] = applied.to_string().into();
        let object = serde_json::from_value(secret).expect("an object");
        let manifest = Manifest::new(&object, &ApiResource::erase::<Secret>(&()));
        let masked = manifest.yaml(false);
        for hidden in ["hunter2", "aHVudGVyMg"] {
            assert!(!masked.contains(hidden), "{masked}");
            assert!(manifest.yaml(true).contains(hidden));
        }
        for kept in ["password", "empty", "note: kept", "type: Opaque"] {
            assert!(masked.contains(kept), "{kept} is missing in {masked}");
        }
    }

    #[test]
    fn an_annotation_that_is_not_json_is_hidden() {
        let manifest = manifest(json!({
            "metadata": { "annotations": { LAST_APPLIED: "password=hunter2" } },
        }));
        assert!(!manifest.yaml(false).contains("hunter2"));
    }
}
