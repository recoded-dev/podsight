use std::rc::Rc;

use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    ParentElement, Render, Role, SharedString, Styled, Subscription, Task, Window,
    base::TestSupportExt,
    component::{
        ActiveTheme, Disableable, Icon, IconName, Sizable, StyledExt,
        button::Button,
        input::{Input, InputEvent, InputState},
        spinner::Spinner,
    },
    div,
    prelude::*,
    rems,
};
use podsight_core::{Backend, Cluster, ClusterContext};

use crate::known_clusters::Kubeconfig;

enum Connection {
    Idle,
    Connecting {
        context: String,
    },
    Failed {
        context: String,
        message: String,
    },
    /// Nothing yet, but the user refreshed the list. Holds what that found.
    Refreshed(Result<Vec<String>, String>),
}

/// The start page: pick a context explicitly, so nobody lands in production
/// by accident.
pub struct ClusterPicker {
    backend: Rc<Backend>,
    kubeconfig: Entity<Kubeconfig>,
    filter: Entity<InputState>,
    connection: Connection,
    /// Replacing or clearing this cancels the connection attempt.
    _connecting: Option<Task<()>>,
    _refreshing: Option<Task<()>>,
    _filtered: Subscription,
    _kubeconfig: Subscription,
}

/// The user picked a cluster and it answered.
pub struct Connected(pub Cluster);

impl EventEmitter<Connected> for ClusterPicker {}

impl ClusterPicker {
    pub fn new(
        backend: Rc<Backend>,
        kubeconfig: Entity<Kubeconfig>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Find a cluster"));
        let filtered = cx.subscribe(&filter, |_, _, event, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        });
        let refreshed = cx.observe(&kubeconfig, |this, _, cx| {
            // What an earlier refresh found is out of date now.
            if let Connection::Refreshed(_) = this.connection {
                this.connection = Connection::Idle;
            }
            cx.notify();
        });
        Self {
            backend,
            kubeconfig,
            filter,
            connection: Connection::Idle,
            _connecting: None,
            _refreshing: None,
            _filtered: filtered,
            _kubeconfig: refreshed,
        }
    }

    /// Shows all clusters again.
    pub fn start_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.update(cx, |filter, cx| {
            filter.set_value("", window, cx);
        });
        self.cancel(cx);
    }

    pub fn connect(&mut self, context: String, cx: &mut Context<Self>) {
        let Ok(contexts) = self.kubeconfig.read(cx).contexts() else {
            return;
        };
        let request = self.backend.connect(contexts, &context);
        self.connection = Connection::Connecting {
            context: context.clone(),
        };
        self._connecting = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |this, cx| {
                this.connection = match result {
                    Ok(cluster) => {
                        cx.emit(Connected(cluster));
                        Connection::Idle
                    }
                    Err(error) => Connection::Failed {
                        context,
                        message: error.to_string(),
                    },
                };
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Reads the kubeconfig again, for clusters that were added meanwhile.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let kubeconfig = self.kubeconfig.clone();
        let read = kubeconfig.read(cx).reader();
        self._refreshing = Some(cx.spawn(async move |this, cx| {
            let contexts = cx.background_spawn(async move { read() }).await;
            let found = kubeconfig.update(cx, |kubeconfig, cx| kubeconfig.replace(contexts, cx));
            this.update(cx, |this, cx| {
                // The user can have picked a cluster meanwhile.
                if !matches!(this.connection, Connection::Connecting { .. }) {
                    this.connection = Connection::Refreshed(found);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self._connecting = None;
        self.connection = Connection::Idle;
        cx.notify();
    }

    fn status(&self, cx: &App) -> (SharedString, bool) {
        let kubeconfig = self.kubeconfig.read(cx);
        if let Err(error) = kubeconfig.contexts() {
            return (error.to_string().into(), true);
        }
        if kubeconfig.listed().is_empty() {
            return ("No contexts found in your kubeconfig.".into(), true);
        }
        match &self.connection {
            Connection::Idle => (
                "From your kubeconfig. PodSight connects only to the one you pick.".into(),
                false,
            ),
            Connection::Connecting { context } => {
                (format!("Connecting to {context}…").into(), false)
            }
            Connection::Failed { context, message } => (
                format!("Could not connect to {context}: {message}").into(),
                true,
            ),
            Connection::Refreshed(Ok(found)) => match &found[..] {
                [] => ("No new clusters.".into(), false),
                [name] => (format!("Found {name}.").into(), false),
                names => (format!("Found {} new clusters.", names.len()).into(), false),
            },
            Connection::Refreshed(Err(problem)) => {
                (format!("Could not refresh: {problem}").into(), true)
            }
        }
    }

    fn row(&self, context: &ClusterContext, cx: &Context<Self>) -> impl IntoElement + use<> {
        let name = context.name.clone();
        let connecting = match &self.connection {
            Connection::Connecting { context } => Some(context == &name),
            _ => None,
        };
        let note = context.is_current.then_some("kubectl's current");
        Button::new(SharedString::from(format!("context-{name}")))
            .outline()
            .accessibility_label(match note {
                Some(note) => format!("{name}, {note}"),
                None => name.clone(),
            })
            .disabled(connecting.is_some())
            .w_full()
            .h_11()
            .child(
                div()
                    .h_flex()
                    .w_full()
                    .gap_3()
                    .justify_between()
                    .child(div().min_w_0().truncate().child(name.clone()))
                    .map(|row| match connecting {
                        Some(true) => row.child(Spinner::new()),
                        _ => row.children(note.map(|note| {
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(note)
                        })),
                    }),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.connect(name.clone(), cx)))
    }
}

impl Focusable for ClusterPicker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.filter.focus_handle(cx)
    }
}

impl Render for ClusterPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (status, is_problem) = self.status(cx);
        let listed = self.kubeconfig.read(cx).listed();
        let filter = self.filter.read(cx).value().trim().to_lowercase();
        let rows: Vec<_> = listed
            .iter()
            .filter(|context| context.name.to_lowercase().contains(&filter))
            .map(|context| self.row(context, cx))
            .collect();
        let is_connecting = matches!(self.connection, Connection::Connecting { .. });
        let refresh = Button::new("refresh")
            .outline()
            .small()
            .flex_shrink_0()
            .icon(IconName::RefreshCw)
            .label("Refresh")
            .tooltip("Read your kubeconfig again")
            .disabled(is_connecting)
            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
        let cancel = is_connecting.then(|| {
            Button::new("cancel-connection")
                .label("Cancel")
                .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
        });

        div().id("contexts").size_full().overflow_y_scroll().child(
            div()
                .v_flex()
                .w_full()
                .max_w(rems(32.))
                .mx_auto()
                .px_4()
                .py_12()
                .gap_4()
                .child(
                    div()
                        .h_flex()
                        .justify_between()
                        .child(div().text_xl().font_semibold().child("Choose a cluster"))
                        .child(refresh),
                )
                .child(
                    // The minimum height fits the button, so the list below
                    // doesn't move when the button appears.
                    div()
                        .h_flex()
                        .min_h_8()
                        .gap_3()
                        .justify_between()
                        .child(
                            div()
                                .id("status")
                                .role(Role::Status)
                                .test_support()
                                .aria_label(status.clone())
                                .min_w_0()
                                .text_sm()
                                .text_color(if is_problem {
                                    cx.theme().red
                                } else {
                                    cx.theme().muted_foreground
                                })
                                .child(status),
                        )
                        .children(cancel),
                )
                .when(!listed.is_empty(), |page| {
                    page.child(
                        Input::new(&self.filter)
                            .id("find-cluster")
                            .cleanable(true)
                            .prefix(Icon::new(IconName::Search).small()),
                    )
                })
                .when(rows.is_empty() && !filter.is_empty(), |page| {
                    page.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("No cluster has this in its name."),
                    )
                })
                .child(div().v_flex().gap_2().children(rows)),
        )
    }
}
