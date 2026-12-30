//! Changing a resource as YAML.
//!
//! It can hold passwords, so nothing here may write it to disk or to `tracing`.

use std::{collections::HashSet, fmt, sync::Arc};

use k8s_openapi::serde_json::{self, Map, Value};
use kube::api::PostParams;
use similar::TextDiff;

use crate::{
    Action, Change, Error, Manifest, Result, Subject,
    change::{MANAGER, can_restart, get, resources},
    manifest::{HIDDEN, LAST_APPLIED, leave_out_managers, mask, visit_hidden, write},
};

/// What stands in for a hidden value that is not the one from before.
const NEW_VALUE: &str = "•••••••• (new value)";
/// How often to start over when something else changes the resource in between.
const TRIES: usize = 5;

/// A resource before the user changed anything.
#[derive(Clone)]
pub(crate) struct Original {
    object: Arc<Value>,
    is_secret: bool,
}

/// Leaves out the object, which can hold passwords.
impl fmt::Debug for Original {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Original").finish_non_exhaustive()
    }
}

impl Original {
    pub fn new(mut object: Value, is_secret: bool) -> Self {
        leave_out_managers(&mut object);
        Self {
            object: Arc::new(object),
            is_secret,
        }
    }

    pub fn manifest(&self) -> Manifest {
        Manifest::of(Value::clone(&self.object), self.is_secret)
    }

    /// Fills in the hidden values that can be found back, and names the others.
    fn restore(&self, edited: &mut Value) -> Vec<String> {
        let mut masked = Value::clone(&self.object);
        mask(&mut masked, self.is_secret);
        let mut lost = Vec::new();
        restore(edited, &masked, &self.object, "", &mut lost);
        lost
    }

    /// The same text, with the hidden values in it.
    pub fn reveal(&self, text: &str) -> Result<String> {
        let mut edited = read(text)?;
        self.restore(&mut edited);
        edited.sort_all_objects();
        Ok(write(&edited))
    }

    /// What the user wants to have.
    fn read(&self, text: &str) -> Result<Value> {
        let mut edited = read(text)?;
        for (field, name) in [
            ("/apiVersion", "apiVersion"),
            ("/kind", "kind"),
            ("/metadata/name", "name"),
            ("/metadata/namespace", "namespace"),
        ] {
            if edited.pointer(field) != self.object.pointer(field) {
                return Err(Error::Fixed(name));
            }
        }
        match self.restore(&mut edited).into_iter().next() {
            Some(name) => Err(Error::HiddenValue(name)),
            None => Ok(edited),
        }
    }
}

fn read(text: &str) -> Result<Value> {
    let value: Value = serde_saphyr::from_str(text).map_err(|error| Error::InvalidYaml {
        line: error.location().map(|location| location.line()),
    })?;
    value
        .is_object()
        .then_some(value)
        .ok_or(Error::InvalidYaml { line: None })
}

/// Puts hidden values back where they were. Guessing could put a password in the
/// wrong place, so what moved is only found by its name.
fn restore(edited: &mut Value, masked: &Value, full: &Value, name: &str, lost: &mut Vec<String>) {
    if edited == masked {
        *edited = full.clone();
        return;
    }
    match (&mut *edited, masked, full) {
        (Value::Object(edited), Value::Object(masked), Value::Object(full)) => {
            let owner = edited.get("name").and_then(Value::as_str);
            let owner = owner.unwrap_or(name).to_owned();
            for (field, edited) in edited {
                // The value of a variable is better known by the variable's name.
                let name = if field == "value" { &owner } else { field };
                match (masked.get(field), full.get(field)) {
                    (Some(masked), Some(full)) => restore(edited, masked, full, name, lost),
                    _ => find_hidden(edited, name, lost),
                }
            }
        }
        (Value::Array(edited), Value::Array(masked), Value::Array(full)) => {
            for edited in edited {
                match place_of(edited, masked) {
                    Some(place) => restore(edited, &masked[place], &full[place], name, lost),
                    None => find_hidden(edited, name, lost),
                }
            }
        }
        _ => find_hidden(edited, name, lost),
    }
}

/// Which item it was, if that is certain.
fn place_of(item: &Value, before: &[Value]) -> Option<usize> {
    let name = item.get("name").filter(|name| name.is_string());
    let is_same = |other: &Value| match name {
        Some(name) => other.get("name") == Some(name),
        None => other == item,
    };
    let mut places = (0..before.len()).filter(|place| is_same(&before[*place]));
    places.next().filter(|_| places.next().is_none())
}

fn find_hidden(value: &Value, name: &str, lost: &mut Vec<String>) {
    match value {
        Value::String(text) if text.contains(HIDDEN) => lost.push(name.to_owned()),
        Value::Object(fields) => {
            let owner = value.get("name").and_then(Value::as_str).unwrap_or(name);
            for (field, value) in fields {
                let name = if field == "value" { owner } else { field };
                find_hidden(value, name, lost);
            }
        }
        Value::Array(items) => {
            for item in items {
                find_hidden(item, name, lost);
            }
        }
        _ => {}
    }
}

/// Makes the user's changes in what the cluster has by now. What they didn't
/// touch stays the way it is there.
fn merge(before: Option<&Value>, edited: Option<&Value>, now: Option<&Value>) -> Option<Value> {
    if before == edited {
        return now.cloned();
    }
    let (Some(Value::Object(before)), Some(Value::Object(edited)), Some(Value::Object(now))) =
        (before, edited, now)
    else {
        return edited.cloned();
    };
    let fields: HashSet<_> = edited.keys().chain(now.keys()).collect();
    let merged = fields.into_iter().filter_map(|field| {
        let value = merge(before.get(field), edited.get(field), now.get(field))?;
        Some((field.clone(), value))
    });
    Some(Value::Object(merged.collect::<Map<_, _>>()))
}

/// Leaves out what changes all the time without anyone doing it, and what
/// Kubernetes counts by itself.
fn tidy(object: &Value) -> Value {
    let mut object = object.clone();
    leave_out_managers(&mut object);
    if let Some(fields) = object.as_object_mut() {
        fields.remove("status");
    }
    if let Some(metadata) = object.get_mut("metadata").and_then(Value::as_object_mut) {
        metadata.remove("resourceVersion");
        metadata.remove("generation");
    }
    object
}

/// Something that the user wants to change in a resource, without knowing yet
/// what the cluster makes of it.
#[derive(Clone)]
pub struct Edit {
    subject: Subject,
    edited: Arc<Value>,
}

impl Edit {
    pub(crate) fn new(subject: &Subject, text: &str) -> Result<Self> {
        Ok(Self {
            edited: Arc::new(subject.original().read(text)?),
            subject: subject.clone(),
        })
    }

    pub fn subject(&self) -> &Subject {
        &self.subject
    }

    /// Asks the cluster what would come of it. That stores nothing.
    pub(crate) async fn try_out(self) -> Result<Review> {
        if self.subject.cluster().is_read_only() {
            return Err(Error::ReadOnly);
        }
        let mut conflict = String::new();
        for _ in 0..TRIES {
            let now = self.now().await?;
            match self.put(&now, true).await {
                Ok(result) => {
                    let result = serde_json::from_str(&result);
                    return Ok(Review {
                        result: result.map_err(|_| Error::UnknownAnswer)?,
                        now,
                        edit: self,
                    });
                }
                Err(Failure::Conflict(message)) => conflict = message,
                // Nothing can have changed.
                Err(Failure::Other(Error::MaybeChanged)) => return Err(Error::Unreachable),
                Err(Failure::Other(error)) => return Err(error),
            }
        }
        Err(Error::Refused(conflict))
    }

    /// Makes the change, if the resource is still the way it was in the review.
    pub(crate) async fn apply(&self, reviewed: &Value) -> Result<()> {
        let mut conflict = String::new();
        for _ in 0..TRIES {
            let now = self.now().await?;
            if tidy(&now) != tidy(reviewed) {
                return Err(Error::ChangedMeanwhile);
            }
            match self.put(&now, false).await {
                Ok(_) => return Ok(()),
                // Kubernetes says for certain that it did nothing, so this is
                // not a second time.
                Err(Failure::Conflict(message)) => conflict = message,
                Err(Failure::Other(error)) => return Err(error),
            }
        }
        Err(Error::Refused(conflict))
    }

    async fn now(&self) -> Result<Value> {
        let about = self.subject.about();
        let now = get(self.subject.cluster(), about, None).await?;
        let uid = now.pointer("/metadata/uid").and_then(Value::as_str);
        if uid != Some(self.subject.uid()) {
            return Err(Error::Replaced);
        }
        Ok(now)
    }

    async fn put(&self, now: &Value, is_trial: bool) -> Result<String, Failure> {
        let (subject, about) = (&self.subject, self.subject.about());
        let before = &subject.original().object;
        let mut wanted = merge(Some(before), Some(&self.edited), Some(now)).unwrap_or_default();
        // Kubernetes refuses it if there is a newer version than this one.
        for field in ["uid", "resourceVersion"] {
            wanted["metadata"][field] = now["metadata"][field].clone();
        }
        let params = PostParams {
            dry_run: is_trial,
            field_manager: Some(MANAGER.to_owned()),
        };
        let body = serde_json::to_vec(&wanted).map_err(|_| Error::UnknownAnswer)?;
        let mut request = resources(about)
            .replace(&about.name, &params, body)
            .map_err(|error| Error::from(kube::Error::BuildRequest(error)))?;
        // Otherwise Kubernetes ignores fields that it doesn't know, such as
        // `replica`. kube-rs has no setting for it.
        let address = format!("{}&fieldValidation=Strict", request.uri());
        *request.uri_mut() = address.parse().map_err(|_| Error::UnknownAnswer)?;
        let answer = subject.cluster().client().request_text(request).await;
        answer.map_err(|error| {
            let is_conflict = matches!(&error, kube::Error::Api(status) if status.code == 409);
            match Error::of_change(error, || about.to_do(Action::Edit)) {
                Error::Refused(message) => {
                    let message = self.without_hidden(&message, now);
                    if is_conflict {
                        Failure::Conflict(message)
                    } else {
                        Failure::Other(Error::Refused(message))
                    }
                }
                error => Failure::Other(error),
            }
        })
    }

    /// Kubernetes likes to quote what is wrong.
    fn without_hidden(&self, message: &str, now: &Value) -> String {
        // After the first line, it can print the whole resource, twice.
        let mut message = message.lines().next().unwrap_or_default().to_owned();
        let original = self.subject.original();
        let mut values = Vec::new();
        for object in [&*original.object, &*self.edited, now] {
            visit_hidden(&mut object.clone(), original.is_secret, &mut |_, value| {
                values.extend(value.as_str().map(str::to_owned));
            });
        }
        // A short one can be a part of another.
        values.sort_by_key(|value| std::cmp::Reverse(value.len()));
        for value in values {
            let quoted = Value::String(value.clone()).to_string();
            message = message.replace(&quoted, &format!("\"{HIDDEN}\""));
            // Replacing every `1` would make it unreadable.
            if value.len() > 3 {
                message = message.replace(&value, HIDDEN);
            }
        }
        message
    }
}

enum Failure {
    /// Something else changed it at the same moment.
    Conflict(String),
    Other(Error),
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self::Other(error)
    }
}

/// What the cluster would make of an [`Edit`].
#[must_use = "nothing has changed yet"]
pub struct Review {
    edit: Edit,
    now: Value,
    result: Value,
}

impl Review {
    /// Whether anything would be different.
    pub fn changes_something(&self) -> bool {
        tidy(&self.now) != tidy(&self.result)
    }

    /// Whether someone else changed it after the user started.
    pub fn has_other_changes(&self) -> bool {
        tidy(&self.edit.subject.original().object) != tidy(&self.now)
    }

    /// Whether Kubernetes would make new pods because of this.
    pub fn replaces_pods(&self) -> bool {
        let template = |object: &Value| object.pointer("/spec/template").cloned();
        can_restart(&self.edit.subject.about().kind)
            && template(&self.now) != template(&self.result)
    }

    /// The lines that would change, the way `diff -u` writes them. Without
    /// values, it only says which hidden ones are new.
    pub fn patch(&self, with_values: bool) -> String {
        let is_secret = self.edit.subject.original().is_secret;
        let [mut before, mut after] = [&self.now, &self.result].map(tidy);
        let annotation = "/metadata/annotations";
        let applied = |object: &Value| object.pointer(annotation)?.get(LAST_APPLIED).cloned();
        // The whole object on one line, which nobody can read.
        if applied(&before) == applied(&after) {
            for object in [&mut before, &mut after] {
                let annotations = object.pointer_mut(annotation);
                if let Some(annotations) = annotations.and_then(Value::as_object_mut) {
                    annotations.remove(LAST_APPLIED);
                }
            }
        }
        if !with_values {
            let mut known = HashSet::new();
            visit_hidden(&mut before, is_secret, &mut |path, value| {
                known.insert((path.to_owned(), value.to_string()));
                *value = HIDDEN.into();
            });
            visit_hidden(&mut after, is_secret, &mut |path, value| {
                let is_known = known.contains(&(path.to_owned(), value.to_string()));
                *value = if is_known { HIDDEN } else { NEW_VALUE }.into();
            });
        }
        let [before, after] = [before, after].map(|mut object| {
            object.sort_all_objects();
            write(&object)
        });
        let name = format!("{}.yaml", self.edit.subject.about().name);
        TextDiff::from_lines(&before, &after)
            .unified_diff()
            .context_radius(3)
            .header(&name, &name)
            .to_string()
    }

    pub fn change(&self) -> Change {
        Change::edit(self.edit.clone(), self.now.clone())
    }
}

#[cfg(test)]
mod tests {
    use k8s_openapi::serde_json::json;

    use std::collections::BTreeMap;

    use super::*;

    fn container(name: &str, password: &str) -> Value {
        json!({
            "name": name,
            "env": [
                { "name": "PASSWORD", "value": password },
                { "name": "USER", "value": "shop" },
            ],
        })
    }

    fn pod() -> Value {
        json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": { "name": "web", "namespace": "shop", "managedFields": [{}] },
            "spec": { "containers": [container("app", "hunter2"), container("log", "swordfish")] },
        })
    }

    fn original() -> Original {
        Original::new(pod(), false)
    }

    /// Without the managers, which the user never sees.
    fn unchanged() -> Value {
        let mut pod = pod();
        leave_out_managers(&mut pod);
        pod
    }

    #[test]
    fn untouched_hidden_values_stay_what_they_were() {
        let original = original();
        let text = original.manifest().yaml(false).to_owned();
        assert!(!text.contains("hunter2"));
        assert_eq!(original.read(&text).expect("valid"), unchanged());
        let full = original.manifest().yaml(true).to_owned();
        assert_eq!(original.read(&full).expect("valid"), unchanged());
        assert_eq!(original.reveal(&text).expect("valid"), full);
        assert!(!format!("{original:?}").contains("hunter2"));
    }

    #[test]
    fn hidden_values_are_found_by_name() {
        let original = original();
        let mut edited = unchanged();
        mask(&mut edited, false);
        // Another order, a new one, and one that is filled in.
        let containers = edited["spec"]["containers"].as_array_mut().expect("a list");
        containers.reverse();
        containers[1]["env"][1]["value"] = "admin".into();
        containers.push(json!({ "name": "new", "env": [{ "name": "A", "value": "b" }] }));
        let edited = original.read(&write(&edited)).expect("valid");
        let values = |place: usize| {
            let env = edited["spec"]["containers"][place]["env"].as_array();
            let env = env.expect("a list").iter();
            env.map(|it| it["value"].as_str().unwrap_or_default().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(values(0), ["swordfish", "shop"]);
        assert_eq!(values(1), ["hunter2", "admin"]);
        assert_eq!(values(2), ["b"]);
    }

    #[test]
    fn a_hidden_value_is_never_guessed() {
        let original = original();
        let text = original.manifest().yaml(false).to_owned();
        for (from, to, lost) in [
            ("name: PASSWORD", "name: PASS", "PASS"),
            ("name: app", "name: other", "PASSWORD"),
            (HIDDEN, &format!("{HIDDEN}3"), "PASSWORD"),
        ] {
            let error = original.read(&text.replacen(from, to, 1));
            let error = error.expect_err("it is lost");
            assert!(
                matches!(&error, Error::HiddenValue(name) if name == lost),
                "{error}"
            );
        }
        // Two items without a name could be each other.
        let item = |value: &str| json!({ "env": [{ "name": "A", "value": value }] });
        let mut object = pod();
        object["spec"] = json!({ "jobs": [item("one"), item("two")] });
        let original = Original::new(object, false);
        let text = original.manifest().yaml(false).to_owned();
        let bigger = text.replace("spec:", "spec:\n  size: 1");
        assert_eq!(
            original.read(&bigger).expect("valid")["spec"]["jobs"],
            original.object["spec"]["jobs"]
        );
        let more = format!("{text}  - env: []\n");
        assert!(matches!(original.read(&more), Err(Error::HiddenValue(_))));
    }

    #[test]
    fn a_secret_keeps_its_values() {
        let secret = json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": {
                "name": "login",
                "annotations": { LAST_APPLIED: r#"{"data":{"a":"MQ=="}}"# },
            },
            "data": { "a": "MQ==", "b": "Mg==" },
        });
        let original = Original::new(secret.clone(), true);
        let text = original.manifest().yaml(false).to_owned();
        assert_eq!(original.read(&text).expect("valid"), secret);
        let renamed = text.replace("  b: ", "  c: ");
        let error = original.read(&renamed).expect_err("it is lost");
        assert!(
            matches!(&error, Error::HiddenValue(name) if name == "c"),
            "{error}"
        );
    }

    #[test]
    fn says_what_is_wrong_with_the_text() {
        let original = original();
        let text = original.manifest().yaml(false).to_owned();
        let error = |text: &str| original.read(text).expect_err("wrong").to_string();
        let broken = text.replace("kind: Pod", "kind: [Pod");
        assert!(
            error(&broken).starts_with("this is not valid YAML: check line "),
            "{}",
            error(&broken)
        );
        let twice = text.replace("kind: Pod", "kind: Pod\nkind: Pod");
        assert_eq!(error(&twice), "this is not valid YAML: check line 3");
        assert_eq!(error("web"), "this is not valid YAML");
        assert_eq!(error(""), "this is not valid YAML");
        let renamed = text.replace("name: web", "name: api");
        assert!(error(&renamed).starts_with("the name can't be changed"));
    }

    #[test]
    fn text_that_looks_like_something_else_stays_text() {
        let words = [
            "yes",
            "on",
            "null",
            "~",
            "1.10",
            "0x1F",
            "012",
            "1e3",
            "",
            " a ",
            "a\nb\n",
            "a: b",
            "# no",
            "- x",
            "2026-01-01",
            "!x",
            "&a",
            "*a",
            "%",
            "@",
            "`",
            "\t",
            "a\r\nb",
            "é•\u{7f}",
            ".inf",
            "12:30:45",
            "\\n",
            "'",
            "\"",
            "\n\n x",
            "x\n\n",
            "0b1",
            "0o17",
            "2001-01-01",
            "!foo",
            "off",
            "n",
            "1_000",
            "<<",
            "=",
        ];
        let object = json!({
            "words": words.as_slice(),
            "names": words.map(|word| (word, word)).into_iter().collect::<BTreeMap<_, _>>(),
            "numbers": [1, -1, 1.5, 1e30, u64::MAX, i64::MIN],
            "others": [true, null, {}, []],
        });
        let text = write(&object);
        assert_eq!(read(&text).expect("valid"), object, "{text}");
    }

    #[test]
    fn keeps_what_others_changed_in_the_meantime() {
        let before = json!({ "a": 1, "b": { "c": 1, "d": 1, "e": 1 }, "f": [1] });
        let edited = json!({ "a": 1, "b": { "c": 2, "d": 1 }, "f": [1], "g": null });
        let now = json!({ "a": 9, "b": { "c": 1, "d": 9, "e": 1, "h": 9 }, "f": [9] });
        assert_eq!(
            merge(Some(&before), Some(&edited), Some(&now)),
            Some(json!({ "a": 9, "b": { "c": 2, "d": 9, "h": 9 }, "f": [9], "g": null }))
        );
    }
}
