use std::rc::Rc;

use gpui_kit::{
    App, AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Render, SharedString,
    Styled, Subscription, Window, div,
};
use podsight_core::{Backend, ResourceKind};

use crate::{
    cluster_picker::{ClusterPicker, Connected},
    cluster_view::{ClusterEvent, ClusterView, Shown, Summary},
    known_clusters::Kubeconfig,
    palette::{Choice, Place},
};

/// One tile of the strip: first the choice of a cluster, then that cluster.
pub struct Workspace {
    backend: Rc<Backend>,
    picker: Entity<ClusterPicker>,
    cluster: Option<OpenCluster>,
    /// The context and page to go back to after a reconnect.
    resume: Option<(String, Shown)>,
    /// Only the workspace on screen may take the focus.
    is_in_front: bool,
    _connected: Subscription,
}

struct OpenCluster {
    view: Entity<ClusterView>,
    summary: Summary,
    _subscriptions: [Subscription; 2],
}

impl Workspace {
    pub fn new(
        backend: Rc<Backend>,
        kubeconfig: Entity<Kubeconfig>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let picker = cx.new(|cx| ClusterPicker::new(backend.clone(), kubeconfig, window, cx));
        let connected = cx.subscribe_in(&picker, window, Self::open);
        Self {
            backend,
            picker,
            cluster: None,
            resume: None,
            is_in_front: false,
            _connected: connected,
        }
    }

    pub fn cluster_name(&self, cx: &App) -> Option<SharedString> {
        let cluster = self.cluster.as_ref()?;
        Some(cluster.view.read(cx).cluster_name())
    }

    pub fn summary(&self, _: &App) -> Summary {
        let cluster = self.cluster.as_ref();
        cluster.map(|cluster| cluster.summary).unwrap_or_default()
    }

    pub fn set_in_front(&mut self, is_in_front: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.is_in_front = is_in_front;
        self.focus(window, cx);
    }

    /// Everything that the palette can go to in this workspace.
    pub fn choices(&self, cx: &App) -> Vec<Choice> {
        let cluster = self.cluster.as_ref();
        cluster.map_or_else(Vec::new, |cluster| cluster.view.read(cx).choices(cx))
    }

    pub fn go_to(&self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(cluster) = &self.cluster {
            cluster
                .view
                .update(cx, |view, cx| view.go_to(place, window, cx));
        }
    }

    /// Closes the tab in front. Returns whether there was one.
    pub fn close_tab(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.cluster.as_ref().is_some_and(|cluster| {
            cluster
                .view
                .update(cx, |view, cx| view.close_tab(window, cx))
        })
    }

    /// What the user edited and didn't send to the cluster yet.
    pub fn unsent(&self, cx: &App) -> Vec<String> {
        let cluster = self.cluster.as_ref();
        cluster.map_or_else(Vec::new, |cluster| cluster.view.read(cx).unsent(cx))
    }

    /// Lets the user type or use the arrow keys right away.
    fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_in_front {
            return;
        }
        let focus = match &self.cluster {
            Some(cluster) => cluster.view.focus_handle(cx),
            None => self.picker.focus_handle(cx),
        };
        focus.focus(window, cx);
    }

    fn open(
        &mut self,
        _: &Entity<ClusterPicker>,
        Connected(cluster): &Connected,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = match self.resume.take() {
            Some((context, shown)) if context == cluster.context() => shown,
            _ => Shown {
                kind: ResourceKind::pod(),
                namespaces: cluster.namespace().map(str::to_owned).into_iter().collect(),
                is_read_only: cluster.is_read_only(),
            },
        };
        let view = cx.new(|cx| {
            let backend = self.backend.clone();
            ClusterView::new(backend, cluster.clone(), shown, window, cx)
        });
        self.cluster = Some(OpenCluster {
            _subscriptions: [
                cx.subscribe_in(&view, window, Self::leave),
                cx.observe(&view, Self::summarize),
            ],
            summary: Summary::default(),
            view,
        });
        self.focus(window, cx);
        cx.notify();
    }

    /// Passes on only what the strip shows. Otherwise every change in a
    /// cluster in the background would draw the window again.
    fn summarize(&mut self, view: Entity<ClusterView>, cx: &mut Context<Self>) {
        let summary = view.read(cx).summary(cx);
        if let Some(cluster) = &mut self.cluster
            && cluster.summary != summary
        {
            cluster.summary = summary;
            cx.notify();
        }
    }

    fn leave(
        &mut self,
        _: &Entity<ClusterView>,
        event: &ClusterEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cluster = None;
        self.picker.update(cx, |picker, cx| {
            picker.start_over(window, cx);
            if let ClusterEvent::Reconnect { context, .. } = event {
                picker.connect(context.clone(), cx);
            }
        });
        self.resume = match event {
            ClusterEvent::Switch => None,
            ClusterEvent::Reconnect { context, shown } => Some((context.clone(), shown.clone())),
        };
        self.focus(window, cx);
        cx.notify();
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let page = div().size_full();
        match &self.cluster {
            Some(cluster) => page.child(cluster.view.clone()),
            None => page.child(self.picker.clone()),
        }
    }
}
