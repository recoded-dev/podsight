//! Changes to a cluster. Everything that PodSight changes goes through here.
//!
//! The order of the types is the order of the steps: a [`Subject`] is what the
//! cluster has now, a [`Change`] is what the user wants to do with it, and only
//! a [`Confirmed`] one can be sent, with [`crate::Backend::change`].

use std::{fmt, time::SystemTime};

use futures_util::future::join3;
use k8s_openapi::{
    jiff::Timestamp,
    serde_json::{self, Value, json},
};
use kube::{
    api::{
        DeleteParams, GetParams, ListParams, Patch, PatchParams, Preconditions, PropagationPolicy,
    },
    core::{DynamicObject, Request, Resource},
};

use crate::{
    Cluster, Edit, Error, Manifest, ResourceKind, ResourceRef, Result,
    edit::Original,
    pods::age,
    resources::time,
    warnings::{autoscalers, warnings},
};

/// Who made a change, for Kubernetes' own records.
pub(crate) const MANAGER: &str = "podsight";

/// What the user can do with a resource, in the order of a menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Action {
    Restart,
    Scale,
    Edit,
    Delete,
}

impl Action {
    /// What the user wants to do, such as `restart`.
    pub fn verb(self) -> &'static str {
        match self {
            Self::Restart => "restart",
            Self::Scale => "scale",
            Self::Edit => "edit",
            Self::Delete => "delete",
        }
    }
}

/// The kinds that make new pods when the description of their pods changes.
const RESTARTABLE: [&str; 3] = ["deployments.apps", "statefulsets.apps", "daemonsets.apps"];

pub(crate) fn can_restart(kind: &ResourceKind) -> bool {
    RESTARTABLE.contains(&&*kind.key())
}

/// One resource as it is right now, to decide what to do with it.
#[derive(Clone, Debug)]
pub struct Subject {
    /// A change can't end up in another cluster than the one that was asked.
    cluster: Cluster,
    about: ResourceRef,
    /// Another resource can get the same name later, but never this.
    uid: String,
    created: Option<SystemTime>,
    original: Original,
    owner: Option<String>,
    warnings: Vec<String>,
    replicas: Option<u32>,
}

impl Subject {
    pub fn context(&self) -> &str {
        self.cluster.context()
    }

    pub fn about(&self) -> &ResourceRef {
        &self.about
    }

    pub(crate) fn cluster(&self) -> &Cluster {
        &self.cluster
    }

    pub(crate) fn uid(&self) -> &str {
        &self.uid
    }

    pub(crate) fn original(&self) -> &Original {
        &self.original
    }

    /// How Kubernetes stores it.
    pub fn manifest(&self) -> Manifest {
        self.original.manifest()
    }

    pub fn age(&self, now: SystemTime) -> Option<String> {
        Some(age(self.created?, now))
    }

    /// What made it and looks after it, such as `ReplicaSet web-5d9c`.
    pub fn owner(&self) -> Option<&str> {
        self.owner.as_deref()
    }

    /// Why the change may not do what the user expects.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// How many pods it should have. Only known when asked with
    /// [`Action::Scale`].
    pub fn replicas(&self) -> Option<u32> {
        self.replicas
    }

    pub fn restart(&self) -> Change {
        self.change(What::Restart)
    }

    pub fn scale(&self, replicas: u32) -> Change {
        self.change(What::Scale { replicas })
    }

    /// `text` is what the user made of the YAML.
    pub fn edit(&self, text: &str) -> Result<Edit> {
        Edit::new(self, text)
    }

    /// Puts the hidden values in what the user has so far.
    pub fn reveal(&self, text: &str) -> Result<String> {
        self.original.reveal(text)
    }

    pub fn delete(&self) -> Change {
        self.change(What::Delete)
    }

    fn change(&self, what: What) -> Change {
        Change {
            subject: self.clone(),
            what,
        }
    }
}

/// Something that the user could do. It does nothing by itself.
#[must_use = "a change has to be confirmed and sent"]
pub struct Change {
    subject: Subject,
    what: What,
}

enum What {
    Restart,
    Scale {
        replicas: u32,
    },
    /// With what there was when the user agreed.
    Edit(Box<(Edit, Value)>),
    Delete,
}

impl What {
    fn action(&self) -> Action {
        match self {
            Self::Restart => Action::Restart,
            Self::Scale { .. } => Action::Scale,
            Self::Edit(_) => Action::Edit,
            Self::Delete => Action::Delete,
        }
    }
}

impl Change {
    pub(crate) fn edit(edit: Edit, now: Value) -> Self {
        let subject = edit.subject().clone();
        subject.change(What::Edit(Box::new((edit, now))))
    }

    /// Only call this when the user has seen the context, the namespace and the
    /// resource, and agreed.
    pub fn confirm(self) -> Confirmed {
        Confirmed(self)
    }
}

/// A change that the user agreed to. It can't be copied, so it can be sent only
/// once.
#[must_use = "a change has to be sent"]
pub struct Confirmed(Change);

impl fmt::Debug for Confirmed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Change { subject, what } = &self.0;
        write!(f, "{} {:?}", what.action().verb(), subject.about)
    }
}

impl Confirmed {
    pub(crate) fn cluster(&self) -> &Cluster {
        &self.0.subject.cluster
    }

    /// Sends it, and never again: an error can also mean that the answer got
    /// lost.
    pub(crate) async fn send(&self) -> Result<()> {
        let Change { subject, what } = &self.0;
        let Subject { about, uid, .. } = subject;
        let cluster = &subject.cluster;
        if cluster.is_read_only() {
            return Err(Error::ReadOnly);
        }
        let resources = resources(about);
        let params = PatchParams {
            field_manager: Some(MANAGER.to_owned()),
            ..PatchParams::default()
        };
        // Kubernetes refuses a patch with another uid than the resource has.
        let request = match what {
            What::Restart => {
                // The same thing as `kubectl rollout restart` does.
                let now = Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
                let annotations = json!({ "kubectl.kubernetes.io/restartedAt": now });
                let patch = json!({
                    "metadata": { "uid": uid },
                    "spec": { "template": { "metadata": { "annotations": annotations } } },
                });
                resources.patch(&about.name, &params, &Patch::Merge(patch))
            }
            What::Scale { replicas } => {
                let patch = json!({
                    "metadata": { "uid": uid },
                    "spec": { "replicas": replicas },
                });
                let patch = Patch::Merge(patch);
                resources.patch_subresource("scale", &about.name, &params, &patch)
            }
            What::Edit(edit) => return edit.0.apply(&edit.1).await,
            What::Delete => {
                let params = DeleteParams {
                    // What it made goes too, but doesn't have to be gone first.
                    propagation_policy: Some(PropagationPolicy::Background),
                    preconditions: Some(Preconditions {
                        uid: Some(uid.clone()),
                        resource_version: None,
                    }),
                    ..DeleteParams::default()
                };
                resources.delete(&about.name, &params)
            }
        };
        let request = request.map_err(kube::Error::BuildRequest)?;
        // Not `Client::request`, which would log an answer that it can't read.
        let answer = cluster.client().request_text(request).await;
        let to_do = || about.to_do(what.action());
        answer.map_err(|error| Error::of_change(error, to_do))?;
        Ok(())
    }
}

/// Asks what the cluster has now. `action` is what the user wants to do.
pub(crate) async fn look_up(
    cluster: &Cluster,
    about: &ResourceRef,
    action: Action,
) -> Result<Subject> {
    let object = get(cluster, about, None);
    let scale = async {
        if action != Action::Scale {
            return Ok(None);
        }
        // Every kind has its own place for the number, except here.
        let scale = get(cluster, about, Some("scale")).await?;
        let replicas = scale.pointer("/spec/replicas").and_then(Value::as_u64);
        // Kubernetes leaves out a zero.
        let replicas = u32::try_from(replicas.unwrap_or(0));
        replicas.map(Some).map_err(|_| Error::UnknownAnswer)
    };
    let autoscalers = async {
        let autoscalers = autoscalers(about).filter(|_| action == Action::Scale)?;
        // It is only for a warning, and not everyone may see them.
        get(cluster, &autoscalers, None).await.ok()
    };
    let (object, replicas, autoscalers) = join3(object, scale, autoscalers).await;
    let (object, replicas) = (object?, replicas?);
    let owner = owner(&object);
    let warnings = warnings(
        about,
        &object,
        action,
        owner.as_deref(),
        autoscalers.as_ref(),
    );
    let metadata = |field: &str| object.get("metadata")?.get(field)?.as_str();
    let uid = metadata("uid").ok_or(Error::UnknownAnswer)?.to_owned();
    let created = metadata("creationTimestamp").and_then(time);
    Ok(Subject {
        cluster: cluster.clone(),
        about: about.clone(),
        uid,
        created,
        original: Original::new(object, about.kind.key() == "secrets"),
        owner,
        warnings,
        replicas,
    })
}

/// Asks for a resource, or for one part of it. Without a name, it is a list.
pub(crate) async fn get(
    cluster: &Cluster,
    about: &ResourceRef,
    part: Option<&str>,
) -> Result<Value> {
    let resources = resources(about);
    let request = match part {
        Some(part) => resources.get_subresource(part, &about.name),
        None if about.name.is_empty() => resources.list(&ListParams::default()),
        None => resources.get(&about.name, &GetParams::default()),
    };
    let request = request.map_err(kube::Error::BuildRequest)?;
    let answer = cluster.client().request_text(request).await;
    let text = answer.map_err(|error| match Error::from(error) {
        error if error.is_status(404) => Error::Gone,
        error if error.is_status(403) => Error::Forbidden(about.action()),
        error => error,
    })?;
    serde_json::from_str(&text).map_err(|_| Error::UnknownAnswer)
}

fn owner(object: &Value) -> Option<String> {
    let owners = object.pointer("/metadata/ownerReferences")?.as_array()?;
    let owner = owners.iter().find(|it| it["controller"] == true)?;
    let (kind, name) = (owner["kind"].as_str()?, owner["name"].as_str()?);
    Some(format!("{kind} {name}"))
}

pub(crate) fn resources(about: &ResourceRef) -> Request {
    Request::new(DynamicObject::url_path(
        &about.kind.api(),
        about.namespace(),
    ))
}
