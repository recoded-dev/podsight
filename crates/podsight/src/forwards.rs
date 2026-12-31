//! The ports of a cluster that are available on this computer.

use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, Context, Div, Entity, IntoElement, ParentElement, Role, SharedString, Styled,
    Task, assets,
    base::TestSupportExt,
    component::{
        ActiveTheme, Disableable, Icon, IconName, Sizable, StyledExt,
        button::{Button, ButtonVariants},
        clipboard::Clipboard,
        popover::Popover,
    },
    div,
    prelude::*,
    rems,
};
use podsight_core::{Backend, Cluster, ForwardState, ForwardTarget};

/// They stop when the user leaves the cluster, because this is gone then.
pub struct Forwards {
    backend: Rc<Backend>,
    cluster: Cluster,
    all: Vec<Running>,
}

struct Running {
    target: ForwardTarget,
    /// The port on this computer, once there is one.
    port: Option<u16>,
    state: ForwardState,
    /// Dropping this stops it.
    _forwarding: Task<()>,
}

impl Forwards {
    pub fn new(backend: Rc<Backend>, cluster: Cluster) -> Self {
        Self {
            backend,
            cluster,
            all: Vec::new(),
        }
    }

    fn find(&self, target: &ForwardTarget) -> Option<&Running> {
        self.all.iter().find(|it| it.target == *target)
    }

    fn start(&mut self, target: ForwardTarget, cx: &mut Context<Self>) {
        // One that could not start can be tried again.
        self.all.retain(|it| it.target != target);
        let starting = self.backend.forward(&self.cluster, &target);
        let about = target.clone();
        let forwarding = cx.spawn(async move |this, cx| {
            let mut forward = match starting.await {
                Ok(forward) => forward,
                Err(error) => {
                    let state = ForwardState {
                        pod: None,
                        problem: Some(error.to_string()),
                    };
                    this.update(cx, |this, cx| this.set(&about, None, state, cx))
                        .ok();
                    return;
                }
            };
            let port = Some(forward.port());
            let mut state = ForwardState::default();
            loop {
                let update = this.update(cx, |this, cx| this.set(&about, port, state, cx));
                state = match (update, forward.next().await) {
                    (Ok(()), Some(state)) => state,
                    _ => return,
                };
            }
        });
        self.all.push(Running {
            target,
            port: None,
            state: ForwardState::default(),
            _forwarding: forwarding,
        });
        cx.notify();
    }

    fn set(
        &mut self,
        target: &ForwardTarget,
        port: Option<u16>,
        state: ForwardState,
        cx: &mut Context<Self>,
    ) {
        if let Some(running) = self.all.iter_mut().find(|it| it.target == *target) {
            (running.port, running.state) = (port, state);
            cx.notify();
        }
    }

    fn stop(&mut self, target: &ForwardTarget, cx: &mut Context<Self>) {
        self.all.retain(|it| it.target != *target);
        cx.notify();
    }
}

fn address(port: u16) -> SharedString {
    format!("localhost:{port}").into()
}

fn open_button(target: &ForwardTarget, port: u16) -> Button {
    let url = target.url(port);
    Button::new(SharedString::from(format!("open-{port}")))
        .ghost()
        .xsmall()
        .label(address(port))
        .icon(IconName::ExternalLink)
        .tooltip("Open in the browser")
        .on_click(move |_, _, cx| cx.open_url(&url))
}

fn stop_button(forwards: &Entity<Forwards>, target: &ForwardTarget) -> Button {
    let (forwards, target) = (forwards.clone(), target.clone());
    Button::new(SharedString::from(format!("stop-{}", target.title())))
        .ghost()
        .xsmall()
        .label("Stop")
        .accessibility_label(format!("Stop forwarding {}", target.title()))
        .on_click(move |_, _, cx| {
            forwards.update(cx, |forwards, cx| forwards.stop(&target, cx));
        })
}

fn problem(message: &str, cx: &App) -> Div {
    let icon = Icon::new(IconName::TriangleAlert).xsmall();
    div()
        .h_flex()
        .items_start()
        .gap_1()
        .text_sm()
        .child(icon.mt_1().flex_shrink_0().text_color(cx.theme().yellow))
        .child(
            div()
                .id("forward-problem")
                .test_support()
                .aria_label(message.to_owned())
                .flex_1()
                .min_w_0()
                .child(format!("It does not work: {message}")),
        )
}

/// What a port in the details has next to it.
pub fn forward_button(
    forwards: &Entity<Forwards>,
    target: ForwardTarget,
    cx: &App,
) -> (Div, Option<Div>) {
    let running = forwards.read(cx).find(&target);
    let message = running.and_then(|running| running.state.problem.as_ref());
    let message = message.map(|message| problem(message, cx));
    let buttons = div().h_flex().gap_1();
    let buttons = match running {
        Some(Running {
            port: Some(port), ..
        }) => buttons
            .child(open_button(&target, *port))
            .child(stop_button(forwards, &target)),
        running => {
            let is_starting = running.is_some_and(|it| it.state.problem.is_none());
            let forwards = forwards.clone();
            let title = target.title();
            buttons.child(
                Button::new("forward")
                    .ghost()
                    .xsmall()
                    .label("Forward")
                    .accessibility_label(format!("Forward {title}"))
                    .tooltip("Make this port available on this computer")
                    .disabled(is_starting)
                    .loading(is_starting)
                    .on_click(move |_, _, cx| {
                        let target = target.clone();
                        forwards.update(cx, |forwards, cx| forwards.start(target, cx));
                    }),
            )
        }
    };
    (buttons, message)
}

/// Says on every page what is forwarded, for the status bar.
pub fn forwards_button(forwards: &Entity<Forwards>, cx: &App) -> Option<AnyElement> {
    let all = &forwards.read(cx).all;
    let label = match all.len() {
        0 => return None,
        1 => "1 port forwarded".to_owned(),
        count => format!("{count} ports forwarded"),
    };
    let has_problem = all.iter().any(|it| it.state.problem.is_some());
    let icon = if has_problem {
        Icon::new(IconName::TriangleAlert).text_color(cx.theme().yellow)
    } else {
        Icon::new(assets::IconName::Cable)
    };
    let button = Button::new("forwards")
        .ghost()
        .xsmall()
        .icon(icon)
        .label(label);
    let forwards = forwards.clone();
    let popover = Popover::new("forwards-list")
        .trigger(button)
        .content(move |_, _, cx| list(&forwards, cx));
    Some(popover.into_any_element())
}

fn list(forwards: &Entity<Forwards>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let rows = forwards.read(cx).all.iter().map(|running| {
        let (target, state) = (&running.target, &running.state);
        let title = target.title();
        let from = match &state.pod {
            Some(pod) => format!("Namespace {}, pod {pod}", target.namespace()),
            None => format!("Namespace {}", target.namespace()),
        };
        div()
            .id(SharedString::from(format!("forward-{title}")))
            .role(Role::Group)
            .test_support()
            .aria_label(format!("{title}. {from}"))
            .v_flex()
            .gap_0p5()
            .child(div().font_semibold().child(title))
            .child(div().text_color(muted).child(from))
            .children(state.problem.as_ref().map(|it| problem(it, cx)))
            .child(
                div()
                    .h_flex()
                    .gap_1()
                    // Lines the first button up with the text.
                    .ml(rems(-0.25))
                    .children(running.port.map(|port| open_button(target, port)))
                    .children(running.port.map(|port| {
                        Clipboard::new(SharedString::from(format!("copy-{port}")))
                            .tooltip("Copy the address")
                            .value(address(port))
                    }))
                    .child(stop_button(forwards, target)),
            )
    });
    div()
        .v_flex()
        .gap_4()
        .w(rems(20.))
        .text_sm()
        .children(rows)
        .child(
            div().text_color(muted).child(
                "Only this computer can use these. They stop when you switch cluster or quit.",
            ),
        )
}
