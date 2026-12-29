use std::rc::Rc;

use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Window,
    component::{ActiveTheme, StyledExt, TitleBar},
    div,
    prelude::*,
};
use podsight_core::{Backend, Contexts, Result};

use crate::{
    cluster_picker::{ClusterPicker, Connected},
    cluster_view::{ClusterEvent, ClusterView},
};

/// The whole window: first the choice of a cluster, then that cluster.
pub struct Workspace {
    backend: Rc<Backend>,
    picker: Entity<ClusterPicker>,
    cluster: Option<OpenCluster>,
    /// The context and namespace to go back to after a reconnect.
    resume: Option<(String, Option<String>)>,
    _connected: Subscription,
}

struct OpenCluster {
    view: Entity<ClusterView>,
    _switched: Subscription,
}

impl Workspace {
    pub fn new(
        backend: Backend,
        contexts: Result<Contexts>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let backend = Rc::new(backend);
        let picker = cx.new(|cx| ClusterPicker::new(backend.clone(), contexts, window, cx));
        let connected = cx.subscribe_in(&picker, window, Self::open);
        window.set_window_title("PodSight");
        Self {
            backend,
            picker,
            cluster: None,
            resume: None,
            _connected: connected,
        }
    }

    fn open(
        &mut self,
        _: &Entity<ClusterPicker>,
        Connected(cluster): &Connected,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.set_window_title(&format!("{} – PodSight", cluster.context()));
        let namespace = match self.resume.take() {
            Some((context, namespace)) if context == cluster.context() => namespace,
            _ => cluster.namespace().map(str::to_owned),
        };
        let view = cx.new(|cx| {
            let backend = self.backend.clone();
            ClusterView::new(backend, cluster.clone(), namespace, window, cx)
        });
        self.cluster = Some(OpenCluster {
            _switched: cx.subscribe_in(&view, window, Self::switch),
            view,
        });
        cx.notify();
    }

    fn switch(
        &mut self,
        _: &Entity<ClusterView>,
        event: &ClusterEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.set_window_title("PodSight");
        self.cluster = None;
        self.picker.update(cx, |picker, cx| {
            picker.start_over(window, cx);
            if let ClusterEvent::Reconnect { context, .. } = event {
                picker.connect(context.clone(), cx);
            }
        });
        self.resume = match event {
            ClusterEvent::Switch => None,
            ClusterEvent::Reconnect { context, namespace } => {
                Some((context.clone(), namespace.clone()))
            }
        };
        cx.notify();
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                TitleBar::new().child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("PodSight"),
                ),
            )
            .child(div().flex_1().min_h_0().map(|body| match &self.cluster {
                Some(cluster) => body.child(cluster.view.clone()),
                None => body.child(self.picker.clone()),
            }))
    }
}
