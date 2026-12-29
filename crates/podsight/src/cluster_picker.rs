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
use podsight_core::{Backend, Cluster, ClusterContext, Contexts, Result};

enum Connection {
    Idle,
    Connecting { context: String },
    Failed { context: String, message: String },
}

/// The start page: pick a context explicitly, so nobody lands in production
/// by accident.
pub struct ClusterPicker {
    backend: Rc<Backend>,
    contexts: Rc<Result<Contexts>>,
    listed: Vec<ClusterContext>,
    filter: Entity<InputState>,
    connection: Connection,
    /// Replacing or clearing this cancels the connection attempt.
    _connecting: Option<Task<()>>,
    _filtered: Subscription,
}

/// The user picked a cluster and it answered.
pub struct Connected(pub Cluster);

impl EventEmitter<Connected> for ClusterPicker {}

impl ClusterPicker {
    pub fn new(
        backend: Rc<Backend>,
        contexts: Rc<Result<Contexts>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let listed = (*contexts).as_ref().map(Contexts::list).unwrap_or_default();
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Find a cluster"));
        let filtered = cx.subscribe(&filter, |_, _, event, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        });
        Self {
            backend,
            contexts,
            listed,
            filter,
            connection: Connection::Idle,
            _connecting: None,
            _filtered: filtered,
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
        let Ok(contexts) = &*self.contexts else {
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

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self._connecting = None;
        self.connection = Connection::Idle;
        cx.notify();
    }

    fn status(&self) -> (SharedString, bool) {
        if let Err(error) = &*self.contexts {
            return (error.to_string().into(), true);
        }
        if self.listed.is_empty() {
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
        let (status, is_problem) = self.status();
        let filter = self.filter.read(cx).value().trim().to_lowercase();
        let rows: Vec<_> = self
            .listed
            .iter()
            .filter(|context| context.name.to_lowercase().contains(&filter))
            .map(|context| self.row(context, cx))
            .collect();
        let cancel = matches!(self.connection, Connection::Connecting { .. }).then(|| {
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
                .child(div().text_xl().font_semibold().child("Choose a cluster"))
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
                .when(!self.listed.is_empty(), |page| {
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
