//! A resource the way Kubernetes stores it, as YAML.
//!
//! It can hold passwords, so nothing here may write it to disk or to `tracing`.

use std::fmt;

use k8s_openapi::serde_json::{self, Value};
use kube::core::{ApiResource, DynamicObject};
use serde_saphyr::SerializerOptions;

/// What `kubectl apply` was given, as JSON.
pub(crate) const LAST_APPLIED: &str = "kubectl.kubernetes.io/last-applied-configuration";
pub(crate) const HIDDEN: &str = "••••••••";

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
        let mut value = serde_json::to_value(object).unwrap_or_default();
        if let Some(fields) = value.as_object_mut() {
            // Kubernetes leaves these out of the items in a list.
            let mut add = |name: &str, text: &str| {
                fields.entry(name).or_insert_with(|| text.into());
            };
            add("apiVersion", &kind.api_version);
            add("kind", &kind.kind);
        }
        Self::of(value, kind.group.is_empty() && kind.kind == "Secret")
    }

    pub(crate) fn of(mut value: Value, is_secret: bool) -> Self {
        leave_out_managers(&mut value);
        // The order otherwise depends on a feature of serde_json, which another
        // crate can turn on for the whole app.
        value.sort_all_objects();
        let full = write(&value);
        let masked = mask(&mut value, is_secret).then(|| write(&value));
        Self { full, masked }
    }

    /// Of several resources, one after the other.
    pub(crate) fn of_all(objects: Vec<Value>) -> Self {
        let parts: Vec<_> = objects
            .into_iter()
            .map(|object| {
                let is = |field: &str, text: &str| {
                    object.get(field).and_then(Value::as_str) == Some(text)
                };
                let is_secret = is("kind", "Secret") && is("apiVersion", "v1");
                Self::of(object, is_secret)
            })
            .collect();
        let join = |with_values| {
            let parts: Vec<_> = parts.iter().map(|part| part.yaml(with_values)).collect();
            parts.join("---\n")
        };
        let has_hidden = parts.iter().any(Self::has_hidden_values);
        Self {
            full: join(true),
            masked: has_hidden.then(|| join(false)),
        }
    }

    /// Of something that can have a password anywhere.
    pub(crate) fn of_values(mut values: Value) -> Self {
        values.sort_all_objects();
        let full = write(&values);
        hide_all(&mut values);
        Self {
            full,
            masked: Some(write(&values)),
        }
    }

    /// A comment in place of something that isn't there.
    pub(crate) fn note(text: &str) -> Self {
        Self {
            full: format!("# {text}\n"),
            masked: None,
        }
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

fn hide_all(value: &mut Value) {
    match value {
        Value::Object(fields) => fields.values_mut().for_each(hide_all),
        Value::Array(items) => items.iter_mut().for_each(hide_all),
        value => *value = HIDDEN.into(),
    }
}

/// Who changed which field. Long, and `kubectl` leaves it out as well.
pub(crate) fn leave_out_managers(object: &mut Value) {
    if let Some(metadata) = object.get_mut("metadata").and_then(Value::as_object_mut) {
        metadata.remove("managedFields");
    }
}

pub(crate) fn write(value: &Value) -> String {
    let mut options = SerializerOptions::default();
    // Breaking up long lines is allowed in YAML, but hard to read and copy.
    options.folded_wrap_chars = usize::MAX;
    serde_saphyr::to_string_with_options(value, options)
        .unwrap_or_else(|_| "# PodSight could not write this as YAML.\n".to_owned())
}

/// Hides everything that can be a password. Returns whether there was any.
pub(crate) fn mask(object: &mut Value, is_secret: bool) -> bool {
    let mut has_hidden = false;
    visit_hidden(object, is_secret, &mut |_, value| {
        *value = HIDDEN.into();
        has_hidden = true;
    });
    has_hidden
}

type Found<'a> = dyn FnMut(&str, &mut Value) + 'a;

/// Finds everything that can be a password: the values in a Secret, and those of
/// environment variables, wherever they are. `found` also gets where it is. That
/// doesn't change when a list with names gets another order.
pub(crate) fn visit_hidden(object: &mut Value, is_secret: bool, found: &mut Found<'_>) {
    let visit = if is_secret {
        visit_secret
    } else {
        visit_variables
    };
    visit(object, "", found);
}

fn visit_secret(value: &mut Value, path: &str, found: &mut Found<'_>) {
    let annotations = value.pointer_mut("/metadata/annotations");
    if let Some(Value::String(text)) = annotations.and_then(|it| it.get_mut(LAST_APPLIED)) {
        visit_json(text, LAST_APPLIED, visit_secret, found);
    }
    for field in ["data", "stringData"] {
        let fields = value.get_mut(field).and_then(Value::as_object_mut);
        for (name, value) in fields.into_iter().flatten() {
            found(&format!("{path}/{field}/{name}"), value);
        }
    }
}

fn visit_variables(value: &mut Value, path: &str, found: &mut Found<'_>) {
    match value {
        Value::Object(fields) => {
            for (name, value) in fields {
                let path = format!("{path}/{name}");
                match (name.as_str(), value) {
                    ("env", Value::Array(variables)) => {
                        for (place, variable) in variables.iter_mut().enumerate() {
                            let path = format!("{path}/{}", name_of(variable, place));
                            let value = variable.get_mut("value");
                            if let Some(value) = value.filter(|value| value.as_str() != Some("")) {
                                found(&path, value);
                            }
                        }
                    }
                    (LAST_APPLIED, Value::String(text)) => {
                        visit_json(text, &path, visit_variables, found);
                    }
                    (_, value) => visit_variables(value, &path, found),
                }
            }
        }
        Value::Array(items) => {
            for (place, item) in items.iter_mut().enumerate() {
                let path = format!("{path}/{}", name_of(item, place));
                visit_variables(item, &path, found);
            }
        }
        _ => {}
    }
}

fn name_of(item: &Value, place: usize) -> String {
    let name = item.get("name").and_then(Value::as_str);
    name.map_or_else(|| place.to_string(), str::to_owned)
}

/// The annotation holds the object once more, as text.
fn visit_json(
    text: &mut String,
    path: &str,
    visit: fn(&mut Value, &str, &mut Found<'_>),
    found: &mut Found<'_>,
) {
    let mut has_hidden = false;
    let parsed = serde_json::from_str(text);
    let is_json = parsed.is_ok();
    let mut value = parsed.unwrap_or_else(|_| Value::String(text.clone()));
    let mut found = |path: &str, value: &mut Value| {
        has_hidden = true;
        found(path, value);
    };
    if is_json {
        visit(&mut value, path, &mut found);
    } else {
        found(path, &mut value);
    }
    if has_hidden {
        *text = match value {
            Value::String(text) if !is_json => text,
            value => value.to_string(),
        };
    }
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
