use gpui_kit::{
    Context, IntoElement, ParentElement, Render, SharedString, Styled, Task, Window,
    base::TestSupportExt,
    component::{
        ActiveTheme, StyledExt,
        button::{Button, ButtonVariants},
        label::Label,
    },
    div,
    prelude::*,
    px,
};
use podsight_core::{Backend, ClusterContext, Contexts, Result};

enum Connection {
    Idle,
    Connecting,
    Connected { version: String },
    Failed { message: String },
}

/// The first screen: pick a context explicitly, so nobody lands in production
/// by accident.
pub struct ClusterPicker {
    backend: Backend,
    contexts: Result<Contexts>,
    listed: Vec<ClusterContext>,
    selected: Option<String>,
    connection: Connection,
    /// Replacing or clearing this cancels the connection attempt.
    _connecting: Option<Task<()>>,
}

impl ClusterPicker {
    pub fn new(backend: Backend, contexts: Result<Contexts>) -> Self {
        let listed = contexts.as_ref().map(Contexts::list).unwrap_or_default();
        Self {
            backend,
            contexts,
            listed,
            selected: None,
            connection: Connection::Idle,
            _connecting: None,
        }
    }

    fn connect(&mut self, name: String, cx: &mut Context<Self>) {
        let Ok(contexts) = &self.contexts else {
            return;
        };
        let request = self.backend.connect(contexts, &name);
        self.selected = Some(name);
        self.connection = Connection::Connecting;
        self._connecting = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |this, cx| {
                this.connection = match result {
                    Ok(cluster) => Connection::Connected {
                        version: cluster.version().to_owned(),
                    },
                    Err(error) => Connection::Failed {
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
        self.selected = None;
        self.connection = Connection::Idle;
        cx.notify();
    }

    fn status(&self) -> SharedString {
        if let Err(error) = &self.contexts {
            return error.to_string().into();
        }
        if self.listed.is_empty() {
            return "No contexts found in your kubeconfig.".into();
        }
        let name = self.selected.as_deref().unwrap_or_default();
        match &self.connection {
            Connection::Idle => "Pick a cluster to connect to.".into(),
            Connection::Connecting => format!("Connecting to {name}…").into(),
            Connection::Connected { version } => {
                format!("Connected to {name} (Kubernetes {version})").into()
            }
            Connection::Failed { message } => {
                format!("Could not connect to {name}: {message}").into()
            }
        }
    }
}

impl Render for ClusterPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.status();
        let connecting = matches!(self.connection, Connection::Connecting);
        let buttons = self
            .listed
            .iter()
            .map(|context| {
                let name = context.name.clone();
                let label = if context.is_current {
                    format!("{name} (kubectl current)")
                } else {
                    name.clone()
                };
                let selected = self.selected.as_ref() == Some(&name);
                Button::new(SharedString::from(format!("context-{name}")))
                    .label(label)
                    .when(selected, |button| button.primary())
                    .on_click(cx.listener(move |this, _, _, cx| this.connect(name.clone(), cx)))
            })
            .collect::<Vec<_>>();

        div()
            .size_full()
            .v_flex()
            .gap_3()
            .p_6()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(Label::new("Choose a cluster").text_size(px(20.)))
            .child(
                // The minimum height fits the button, so the list below
                // doesn't move when the button appears.
                div()
                    .h_flex()
                    .min_h_8()
                    .gap_3()
                    .child(
                        div()
                            .id("status")
                            .role(gpui_kit::Role::Status)
                            .test_support()
                            .aria_label(status.clone())
                            .min_w_0()
                            .child(status),
                    )
                    .when(connecting, |row| {
                        row.child(
                            Button::new("cancel-connection")
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                        )
                    }),
            )
            .child(
                div()
                    .id("contexts")
                    .v_flex()
                    .flex_1()
                    .min_h_0()
                    .gap_2()
                    .items_start()
                    .overflow_y_scroll()
                    .children(buttons),
            )
    }
}
