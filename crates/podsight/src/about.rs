use gpui_kit::SharedString;
use podsight_core::{ResourceKind, ResourceRef};

/// What details are about: a resource, or one container of a pod.
#[derive(Clone, Debug, PartialEq)]
pub struct About {
    /// The pod, if this is about a container.
    pub resource: ResourceRef,
    pub container: Option<String>,
}

impl From<ResourceRef> for About {
    fn from(resource: ResourceRef) -> Self {
        Self {
            resource,
            container: None,
        }
    }
}

impl About {
    pub fn container(pod: ResourceRef, name: impl Into<String>) -> Self {
        Self {
            resource: pod,
            container: Some(name.into()),
        }
    }

    /// Whether it is about this resource, and not about a container in it.
    pub fn is(&self, resource: &ResourceRef) -> bool {
        self.resource == *resource && self.container.is_none()
    }

    pub fn name(&self) -> &str {
        self.container.as_ref().unwrap_or(&self.resource.name)
    }

    /// What it takes to tell this from others with the same name, in a tab. A
    /// Deployment and its Service often have the same name, and every pod of a
    /// Deployment has the same containers.
    pub fn hint(&self) -> Option<String> {
        if self.container.is_some() {
            Some(format!("in {}", self.resource.name))
        } else if self.resource.kind == ResourceKind::pod() {
            None
        } else {
            Some(self.resource.kind.name.clone())
        }
    }

    pub fn kind_and_name(&self) -> String {
        let name = self.name();
        if self.container.is_some() {
            format!("Container {name}")
        } else if self.resource.kind == ResourceKind::pod() {
            name.to_owned()
        } else {
            format!("{} {name}", self.resource.kind.name)
        }
    }

    /// For under the name: `Pod in namespace shop`.
    pub fn what_and_where(&self) -> SharedString {
        let ResourceRef {
            kind,
            namespace,
            name,
        } = &self.resource;
        if self.container.is_some() {
            format!("Container in pod {name} in namespace {namespace}").into()
        } else if kind.is_namespaced {
            format!("{} in namespace {namespace}", kind.name).into()
        } else {
            kind.name.clone().into()
        }
    }
}
