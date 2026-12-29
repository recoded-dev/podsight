use std::{
    rc::Rc,
    time::{Duration, SystemTime},
};

use gpui_kit::{
    AppContext, Context, Entity, EventEmitter, Focusable, IntoElement, ParentElement, Render, Role,
    SharedString, Styled, Subscription, Task, Window, assets,
    base::TestSupportExt,
    component::{
        ActiveTheme, Icon, IconName, IndexPath, Sizable, StyledExt,
        alert::Alert,
        button::Button,
        select::{SearchableVec, Select, SelectEvent, SelectState},
        sidebar::{Sidebar, SidebarCollapsible, SidebarMenu, SidebarMenuItem},
        status_bar::StatusBar,
        table::{DataTable, TableEvent, TableState},
    },
    div,
    prelude::*,
    px,
};
use podsight_core::{Backend, Cluster, PodList, WatchState};

use crate::pod_table::PodTable;

/// Ages and health depend on the time, not only on what the cluster sends.
const TICK: Duration = Duration::from_secs(30);

type Names = SearchableVec<SharedString>;

/// One connected cluster: the sidebar and the pods.
pub struct ClusterView {
    backend: Rc<Backend>,
    cluster: Cluster,
    /// `None` means all namespaces.
    namespace: Option<String>,
    state: WatchState,
    /// Missing until the first complete list.
    count: Option<usize>,
    clusters: Entity<SelectState<Names>>,
    table: Entity<TableState<PodTable>>,
    /// Replacing this stops the previous watch.
    _watching: Task<()>,
    _ticking: Task<()>,
    _subscriptions: [Subscription; 2],
}

/// The user wants to connect to this context, possibly the same one again.
pub struct SwitchCluster(pub String);

impl EventEmitter<SwitchCluster> for ClusterView {}

impl ClusterView {
    pub fn new(
        backend: Rc<Backend>,
        cluster: Cluster,
        contexts: Vec<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let current = contexts.iter().position(|name| name == cluster.context());
        let clusters = cx.new(|cx| {
            let current = current.map(|row| IndexPath::default().row(row));
            SelectState::new(SearchableVec::new(contexts), current, window, cx).searchable(true)
        });
        let table = cx.new(|cx| {
            TableState::new(PodTable::new(), window, cx)
                .loop_selection(false)
                .col_movable(false)
                .col_selectable(false)
        });
        let subscriptions = [
            cx.subscribe(&clusters, |_, _, event: &SelectEvent<Names>, cx| {
                if let SelectEvent::Confirm(Some(name)) = event {
                    cx.emit(SwitchCluster(name.to_string()));
                }
            }),
            cx.subscribe(&table, |_, table, event, cx| {
                if let TableEvent::ColumnWidthsChanged(widths) = event {
                    table.update(cx, |table, _| {
                        table.delegate_mut().widths = Some(widths.clone());
                    });
                }
            }),
        ];
        // The arrow keys should work right away.
        table.focus_handle(cx).focus(window, cx);
        let mut this = Self {
            namespace: cluster.namespace().map(str::to_owned),
            backend,
            cluster,
            state: WatchState::Loading,
            count: None,
            clusters,
            table,
            _watching: Task::ready(()),
            _ticking: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(TICK).await;
                    if this.update(cx, Self::tick).is_err() {
                        return;
                    }
                }
            }),
            _subscriptions: subscriptions,
        };
        this.watch(cx);
        this
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        let mut pods = self
            .backend
            .watch_pods(&self.cluster, self.namespace.as_deref());
        self._watching = cx.spawn(async move |this, cx| {
            while let Some(list) = pods.next().await {
                if this.update(cx, |this, cx| this.show(list, cx)).is_err() {
                    return;
                }
            }
        });
    }

    fn show(&mut self, list: PodList, cx: &mut Context<Self>) {
        self.state = list.state;
        if self.state == WatchState::Live {
            self.count = Some(list.pods.len());
        }
        let is_loading = self.state == WatchState::Loading;
        let empty_message = match self.count {
            Some(_) => format!("No pods in {}.", self.place()).into(),
            None => SharedString::default(),
        };
        self.table.update(cx, |table, cx| {
            let delegate = table.delegate_mut();
            delegate.is_loading = is_loading;
            delegate.empty_message = empty_message;
            delegate.set_pods(list.pods, SystemTime::now());
            table.refresh(cx);
        });
        cx.notify();
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_now(SystemTime::now());
            table.refresh(cx);
        });
    }

    fn place(&self) -> SharedString {
        match &self.namespace {
            Some(name) => format!("namespace {name}").into(),
            None => "any namespace".into(),
        }
    }

    fn status(&self) -> (SharedString, IconName) {
        match &self.state {
            WatchState::Loading => ("Loading…".into(), IconName::LoaderCircle),
            WatchState::Live => ("Live".into(), IconName::CircleCheck),
            WatchState::Reconnecting { .. } => ("Reconnecting…".into(), IconName::LoaderCircle),
            WatchState::Stopped { .. } => ("Not updating".into(), IconName::TriangleAlert),
        }
    }

    /// Says what is wrong, and whether the pods on screen can be trusted.
    fn problem(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let (message, is_final) = match &self.state {
            WatchState::Loading | WatchState::Live => return None,
            WatchState::Reconnecting { message } => (message, false),
            WatchState::Stopped { message } => (message, true),
        };
        let title = match (self.count, is_final) {
            (Some(_), _) => "These pods may be out of date",
            (None, _) => "The pods could not be loaded",
        };
        let message = SharedString::from(format!("Reason: {message}"));
        let alert = if is_final {
            Alert::error("problem-text", message.clone())
        } else {
            Alert::warning("problem-text", message.clone())
        };
        let context = self.cluster.context().to_owned();
        Some(
            div()
                .id("problem")
                .role(Role::Group)
                .test_support()
                .aria_label(format!("{title}. {message}"))
                .h_flex()
                .gap_3()
                .px_2()
                .pb_3()
                .child(div().flex_1().min_w_0().child(alert.title(title)))
                .when(is_final, |row| {
                    row.child(Button::new("reconnect").label("Reconnect").on_click(
                        cx.listener(move |_, _, _, cx| cx.emit(SwitchCluster(context.clone()))),
                    ))
                }),
        )
    }

    fn sidebar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let caption = |text: &'static str| {
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(text)
        };
        let namespace = match &self.namespace {
            Some(name) => SharedString::from(name),
            None => "All namespaces".into(),
        };
        Sidebar::new("sidebar")
            .collapsible(SidebarCollapsible::None)
            .w(px(216.))
            .header(
                div()
                    .v_flex()
                    .w_full()
                    .gap_3()
                    .child(
                        div().v_flex().gap_1().child(caption("Cluster")).child(
                            Select::new(&self.clusters)
                                .id("cluster")
                                .accessibility_label("Cluster")
                                .search_placeholder("Find a cluster")
                                .small(),
                        ),
                    )
                    .child(
                        div().v_flex().gap_1().child(caption("Namespace")).child(
                            div()
                                .id("namespace")
                                .test_support()
                                .aria_label(namespace.clone())
                                .truncate()
                                .text_sm()
                                .child(namespace),
                        ),
                    ),
            )
            .child(
                SidebarMenu::new().child(
                    SidebarMenuItem::new("Pods")
                        .icon(Icon::new(assets::IconName::Box))
                        .active(true),
                ),
            )
    }
}

impl Render for ClusterView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (status, status_icon) = self.status();
        let count = self.count.map(|count| {
            div()
                .id("pod-count")
                .test_support()
                .aria_label(count.to_string())
                .text_color(cx.theme().muted_foreground)
                .child(count.to_string())
        });

        div()
            .h_flex()
            .size_full()
            .items_stretch()
            .child(self.sidebar(cx))
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .h_flex()
                            .flex_shrink_0()
                            .h_12()
                            .px_2()
                            .gap_2()
                            .child(div().font_semibold().child("Pods"))
                            .children(count),
                    )
                    .children(self.problem(cx))
                    .child(
                        div().flex_1().min_h_0().child(
                            DataTable::new(&self.table)
                                .accessibility_label("Pods")
                                .bordered(false),
                        ),
                    )
                    .child(
                        StatusBar::new()
                            .left(
                                div()
                                    .id("status")
                                    .role(Role::Status)
                                    .test_support()
                                    .aria_label(status.clone())
                                    .h_flex()
                                    .gap_1()
                                    .child(Icon::new(status_icon).xsmall())
                                    .child(status),
                            )
                            .right(format!("Kubernetes {}", self.cluster.version())),
                    ),
            )
    }
}
