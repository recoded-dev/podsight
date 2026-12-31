use std::{collections::HashSet, sync::Arc};

use gpui_kit::Context;
use podsight_core::{ClusterContext, Contexts, Result};

/// Reads the file. That can take a while, for example from a network drive.
pub type Read = Arc<dyn Fn() -> Result<Contexts> + Send + Sync>;

/// What is in the user's kubeconfig. All workspaces share it, so each of them
/// knows the clusters that were found in another.
pub struct Kubeconfig {
    contexts: Result<Contexts>,
    listed: Vec<ClusterContext>,
    read: Read,
}

impl Kubeconfig {
    pub fn new(read: impl Fn() -> Result<Contexts> + Send + Sync + 'static) -> Self {
        let contexts = read();
        Self {
            listed: list(&contexts),
            contexts,
            read: Arc::new(read),
        }
    }

    pub fn contexts(&self) -> &Result<Contexts> {
        &self.contexts
    }

    pub fn listed(&self) -> &[ClusterContext] {
        &self.listed
    }

    pub fn reader(&self) -> Read {
        self.read.clone()
    }

    /// Takes over what was read, and returns the names that are new. If the
    /// file can't be read now, the clusters from before stay.
    pub fn replace(
        &mut self,
        contexts: Result<Contexts>,
        cx: &mut Context<Self>,
    ) -> Result<Vec<String>, String> {
        let problem = contexts.as_ref().err().map(ToString::to_string);
        let mut found = Vec::new();
        if problem.is_none() || self.contexts.is_err() {
            let listed = list(&contexts);
            let known: HashSet<_> = self.listed.iter().map(|known| &known.name).collect();
            let names = listed.iter().map(|context| &context.name);
            found = names
                .filter(|name| !known.contains(name))
                .cloned()
                .collect();
            self.contexts = contexts;
            self.listed = listed;
            cx.notify();
        }
        problem.map_or(Ok(found), Err)
    }
}

fn list(contexts: &Result<Contexts>) -> Vec<ClusterContext> {
    contexts.as_ref().map(Contexts::list).unwrap_or_default()
}
