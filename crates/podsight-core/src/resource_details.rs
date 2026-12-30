//! What the details show about a resource of any kind.

use std::{sync::Arc, time::SystemTime};

use k8s_openapi::serde_json::Value;

use crate::{
    Content, Explanation, PodFilter, PodRow, ResourceKind, ResourceRow, manifest::LAST_APPLIED,
    table::TableRow,
};

/// Longer values are for the YAML.
const LONGEST: usize = 300;

/// Leaves out everything that isn't shown, because an object can contain
/// passwords. The values of a Secret are here, but can't be printed by
/// accident.
#[derive(Clone, Debug, PartialEq)]
pub struct ResourceDetails {
    /// With all columns of a list, also those that a list leaves out.
    pub row: ResourceRow,
    /// Differs from that of an earlier resource with the same name.
    pub uid: String,
    /// What created it, such as `Deployment web`.
    pub owner: Option<String>,
    pub labels: Vec<(String, String)>,
    pub annotations: Vec<(String, String)>,
    pub conditions: Vec<Condition>,
    /// Only for kinds that PodSight knows more about.
    pub content: Option<Content>,
    /// Its pods, if it is about any.
    pub pods: Option<PodFilter>,
}

/// Something that is true or not about a resource. Whether that is good
/// depends on the condition: `Ready` is, and `DiskPressure` isn't.
#[derive(Clone, Debug, PartialEq)]
pub struct Condition {
    pub name: String,
    /// `None` if Kubernetes can't tell.
    pub is_true: Option<bool>,
    pub message: Option<String>,
}

impl ResourceDetails {
    pub(crate) fn new(row: &TableRow, kind: &ResourceKind) -> Self {
        let object = &row.object;
        let owners = object.pointer("/metadata/ownerReferences");
        let owners = owners.and_then(Value::as_array);
        let owner = owners.into_iter().flatten().find(|owner| {
            let is_controller = owner.get("controller").and_then(Value::as_bool);
            is_controller == Some(true)
        });
        Self {
            row: ResourceRow::new(row, kind),
            uid: row.metadata("uid").unwrap_or_default().to_owned(),
            owner: owner.and_then(|owner| {
                Some(format!("{} {}", text(owner, "kind")?, text(owner, "name")?))
            }),
            labels: texts(object.pointer("/metadata/labels")),
            annotations: texts(object.pointer("/metadata/annotations"))
                .into_iter()
                // Repeats the whole object.
                .filter(|(name, _)| name != LAST_APPLIED)
                .collect(),
            conditions: conditions(object),
            content: Content::of(kind, object),
            pods: PodFilter::of(kind, object),
        }
    }

    /// What is wrong, if anything is. `pods` are its own and `services` those
    /// in its namespace, once they are known.
    pub fn explanation(
        &self,
        pods: Option<&[Arc<PodRow>]>,
        services: Option<&[Arc<ResourceRow>]>,
        now: SystemTime,
    ) -> Option<Explanation> {
        if let Some(status) = &self.row.status {
            return status.explanation(now).cloned();
        }
        match self.content.as_ref()? {
            Content::Service(service) => service.explain(self.row.created, pods, now),
            Content::Ingress(ingress) => ingress.explain(services?),
            Content::Entries(_) => None,
        }
    }
}

fn text<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    let text = value.get(field)?.as_str()?;
    (!text.is_empty()).then_some(text)
}

fn texts(fields: Option<&Value>) -> Vec<(String, String)> {
    let fields = fields.and_then(Value::as_object).into_iter().flatten();
    let mut texts: Vec<_> = fields
        .map(|(name, value)| {
            let value = value.as_str().unwrap_or_default();
            (name.clone(), shorten(value))
        })
        .collect();
    texts.sort();
    texts
}

fn shorten(text: &str) -> String {
    match text.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// Most kinds use the same form for these, custom ones too.
fn conditions(object: &Value) -> Vec<Condition> {
    let conditions = object.pointer("/status/conditions");
    let conditions = conditions.and_then(Value::as_array).into_iter().flatten();
    conditions
        .filter_map(|condition| {
            let message = text(condition, "message").or_else(|| text(condition, "reason"));
            Some(Condition {
                name: text(condition, "type")?.to_owned(),
                is_true: match text(condition, "status") {
                    Some("True") => Some(true),
                    Some("False") => Some(false),
                    _ => None,
                },
                message: message.map(shorten),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use k8s_openapi::serde_json::json;

    use super::*;
    use crate::table;

    fn kind() -> ResourceKind {
        ResourceKind::new("example.com", "v1", "gears", "Gear", true)
    }

    #[test]
    fn an_unknown_kind_has_details() {
        let object = json!({
            "metadata": {
                "name": "gear",
                "uid": "1",
                "labels": { "b": "2", "a": "1" },
                "annotations": { LAST_APPLIED: "{}", "note": "x".repeat(1000) },
                "ownerReferences": [
                    { "kind": "Other", "name": "x" },
                    { "kind": "Machine", "name": "big", "controller": true },
                ],
            },
            "status": { "conditions": [
                { "type": "Ready", "status": "False", "reason": "Broken", "message": "" },
                { "type": "Oiled", "status": "Unknown" },
            ] },
        });
        let details = ResourceDetails::new(&table::row(&[("Size", 3.into())], object), &kind());
        assert_eq!(details.owner.as_deref(), Some("Machine big"));
        let label = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        assert_eq!(details.labels, [label("a", "1"), label("b", "2")]);
        assert_eq!(details.annotations.len(), 1);
        assert_eq!(details.annotations[0].1.chars().count(), LONGEST + 1);
        let condition = |name: &str, is_true, message: Option<&str>| Condition {
            name: name.to_owned(),
            is_true,
            message: message.map(str::to_owned),
        };
        assert_eq!(
            details.conditions,
            [
                condition("Ready", Some(false), Some("Broken")),
                condition("Oiled", None, None),
            ]
        );
    }

    #[test]
    fn values_of_a_secret_are_not_printed() {
        let object = json!({
            "metadata": { "name": "login" },
            "data": { "password": "aHVudGVyMg==" },
        });
        let kind = ResourceKind::new("", "v1", "secrets", "Secret", true);
        let details = ResourceDetails::new(&table::row(&[("Data", 1.into())], object), &kind);
        assert!(details.content.is_some());
        let printed = format!("{details:?}");
        assert!(!printed.contains("aHVudGVyMg") && !printed.contains("hunter2"));
    }
}
