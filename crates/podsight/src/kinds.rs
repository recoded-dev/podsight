//! Which kinds of resources a cluster has.

use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{Context, SharedString, Task};
use podsight_core::{Action, Backend, Cluster, Link, ResourceKind, ResourceRef};

/// How old the answer has to be to ask again.
const MAX_AGE: Duration = Duration::from_secs(60);

/// The sidebar lists them, and a link needs them to know where it leads.
pub struct Kinds {
    backend: Rc<Backend>,
    cluster: Cluster,
    /// Only pods until the cluster answered.
    all: Vec<ResourceKind>,
    /// What can be done with each, in the same order.
    actions: Vec<Vec<Action>>,
    /// Why the others are missing.
    problem: Option<SharedString>,
    asked: Instant,
    _asking: Task<()>,
}

impl Kinds {
    pub fn new(backend: Rc<Backend>, cluster: Cluster, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            backend,
            cluster,
            all: vec![ResourceKind::pod()],
            actions: vec![Vec::new()],
            problem: None,
            asked: Instant::now(),
            _asking: Task::ready(()),
        };
        this.ask(cx);
        this
    }

    pub fn all(&self) -> &[ResourceKind] {
        &self.all
    }

    /// None until the cluster answered.
    pub fn actions(&self, kind: &ResourceKind) -> &[Action] {
        let place = self.all.iter().position(|it| it == kind);
        place.map_or(&[], |place| &self.actions[place])
    }

    pub fn problem(&self) -> Option<&SharedString> {
        self.problem.as_ref()
    }

    /// `None` if the cluster doesn't have such a kind.
    pub fn find(&self, link: &Link) -> Option<ResourceRef> {
        link.find(&self.all)
    }

    /// Someone may have installed something in the meantime.
    pub fn ask_if_old(&mut self, cx: &mut Context<Self>) {
        if self.asked.elapsed() > MAX_AGE {
            self.ask(cx);
        }
    }

    pub fn ask(&mut self, cx: &mut Context<Self>) {
        self.asked = Instant::now();
        let kinds = self.backend.discover(&self.cluster);
        self._asking = cx.spawn(async move |this, cx| {
            let kinds = kinds.await;
            this.update(cx, |this, cx| {
                match kinds {
                    Ok(kinds) => {
                        let kinds = kinds.into_iter().map(|found| (found.kind, found.actions));
                        (this.all, this.actions) = kinds.unzip();
                        this.problem = None;
                    }
                    // What was there before is still a good guess.
                    Err(_) if this.all.len() > 1 => {}
                    Err(error) => this.problem = Some(error.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        });
    }
}
