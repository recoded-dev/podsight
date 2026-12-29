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
    cluster_view::{ClusterView, SwitchCluster},
};

/// The whole window: first the choice of a cluster, then that cluster.
pub struct Workspace {
    backend: Rc<Backend>,
    picker: Entity<ClusterPicker>,
    cluster: Option<OpenCluster>,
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
        let picker = cx.new(|_| ClusterPicker::new(backend.clone(), contexts));
        let connected = cx.subscribe_in(&picker, window, Self::open);
        window.set_window_title("PodSight");
        Self {
            backend,
            picker,
            cluster: None,
            _connected: connected,
        }
    }

    fn open(
        &mut self,
        picker: &Entity<ClusterPicker>,
        Connected(cluster): &Connected,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let contexts = picker.read(cx).names();
        window.set_window_title(&format!("{} – PodSight", cluster.context()));
        let view = cx.new(|cx| {
            ClusterView::new(self.backend.clone(), cluster.clone(), contexts, window, cx)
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
        SwitchCluster(context): &SwitchCluster,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.set_window_title("PodSight");
        self.cluster = None;
        self.picker
            .update(cx, |picker, cx| picker.connect(context.clone(), cx));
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
