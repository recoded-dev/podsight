//! A container: the short version in the overview of its pod, and everything
//! about it in a tab of its own.

use std::time::SystemTime;

use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Div, IntoElement, ParentElement, Role, SharedString,
    Styled,
    base::TestSupportExt,
    component::{
        ActiveTheme, IconName, Sizable, StyledExt,
        button::{Button, ButtonVariants},
        clipboard::Clipboard,
        collapsible::Collapsible,
        tag::Tag,
    },
    div,
    prelude::*,
    rems,
};
use podsight_core::{
    CheckAbout, Container, ContainerRole, ContainerState, Exit, ForwardTarget, Health, ImageId,
    Limits, Link, Mount, MountSource, PodDetails, Usage, Variable,
};

use crate::{
    about::About,
    amount,
    details_view::{DetailsView, Follow, Target},
    forwards::forward_button,
    link::link,
    overview::{fact, section, status_fact},
    status::status_label,
    text::{text, upper},
};

/// Some people put a whole script in a command. The YAML has all of it.
const LONGEST: usize = 300;

impl DetailsView {
    fn usage_of(&self, container: &Container) -> Option<Usage> {
        let usage = self.usage.items.first().filter(|_| !self.is_deleted);
        usage.and_then(|usage| usage.container(&container.name))
    }

    pub(crate) fn container_card(
        &self,
        container: &Container,
        now: SystemTime,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let name = container.name.clone();
        let is_open = self.expanded.contains(&name);
        let usage = self.usage_of(container);
        let usage_text = usage.map(|usage| usage_text(usage, container.limits));
        let (health, status) = container.status();
        let restarts = restarts(container);
        let label = [Some(name.clone()), Some(status.clone())]
            .into_iter()
            .chain([restarts.clone(), usage_text.clone()])
            .flatten()
            .collect::<Vec<_>>()
            .join(", ");
        let theme = cx.theme();
        let (icon, toggle) = if is_open {
            (IconName::ChevronDown, "less")
        } else {
            (IconName::ChevronRight, "more")
        };
        let header = div()
            .h_flex()
            .gap_2()
            .child(
                Button::new(SharedString::from(format!("more-{name}")))
                    .ghost()
                    .small()
                    .compact()
                    // Lines the icon up with what is below it.
                    .ml(rems(-0.25))
                    .min_w_0()
                    .icon(icon)
                    .accessibility_label(format!("Show {toggle} about {name}"))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_base()
                            .font_semibold()
                            .child(name.clone()),
                    )
                    .on_click(cx.listener({
                        let name = name.clone();
                        move |this, _, _, cx| {
                            if !this.expanded.remove(&name) {
                                this.expanded.insert(name.clone());
                            }
                            cx.notify();
                        }
                    })),
            )
            .children(role(container).map(|role| Tag::secondary().small().child(role)))
            .child(div().flex_1())
            .child(
                Button::new(SharedString::from(format!("open-{name}")))
                    .ghost()
                    .small()
                    .icon(IconName::Maximize)
                    .accessibility_label(format!("Open {name} in tab"))
                    .tooltip("Open in tab")
                    .on_click(cx.listener({
                        let to = About::container(self.about().resource.clone(), name.clone());
                        move |_, click: &ClickEvent, _, cx| {
                            let target = if click.modifiers().secondary(cx) {
                                Target::BackgroundTab
                            } else {
                                Target::Tab
                            };
                            let to = to.clone();
                            cx.emit(Follow { to, target });
                        }
                    })),
            );
        let small = |id: &'static str, value: String| {
            text(id, value).text_sm().text_color(theme.muted_foreground)
        };
        div()
            .id(SharedString::from(format!("container-{name}")))
            .role(Role::Group)
            .test_support()
            .aria_label(label)
            .p_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .child(
                Collapsible::new()
                    .open(is_open)
                    .v_flex()
                    .gap_1()
                    .child(header)
                    .child(status_label(health, status, cx))
                    .children(restarts)
                    // When it is open, these two are below, with more.
                    .children(usage_text.filter(|_| !is_open))
                    .children(message(container).map(|it| small("message", it)))
                    .when(!is_open, |card| {
                        card.child(small("image", container.image.clone()))
                    })
                    .content(div().v_flex().gap_1().pt_2().children(facts(
                        container,
                        usage,
                        self.ports(container, cx),
                        now,
                        cx,
                    ))),
            )
    }

    /// For a tab of its own.
    pub(crate) fn container_overview(
        &self,
        pod: &PodDetails,
        container: &Container,
        now: SystemTime,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let (health, status) = container.status();
        let usage = self.usage_of(container);
        let is_running = container.state == ContainerState::Running && !self.is_deleted;
        let problem = self.usage_problem();
        let problem = problem.filter(|_| usage.is_none() && is_running);
        // What is wrong with the pod can be about another container.
        let explanation = (health != Health::Healthy)
            .then(|| self.explanation(&pod.only(&container.name), now, cx))
            .flatten();
        let to = self.about().resource.clone();
        let setup = &container.setup;
        let variables = setup.variables.iter().enumerate();
        let variables = variables.map(|(place, it)| self.variable_row(place, it, cx));
        let mounts = setup.mounts.iter().enumerate();
        let mounts = mounts.map(|(place, it)| self.mount_row(place, it, cx));
        div()
            .v_flex()
            .gap_5()
            .children(explanation)
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .child(status_fact(health, &status, cx))
                    .children(message(container).map(|it| named_fact("Message", it, cx)))
                    .children(restarts(container).map(|it| named_fact("Restarts", it, cx)))
                    .children(role(container).map(|it| named_fact("Role", it, cx)))
                    .child(fact(
                        "Pod",
                        div().h_flex().child(link(to.name.clone(), to, cx)),
                        cx,
                    ))
                    .children(facts(container, usage, self.ports(container, cx), now, cx))
                    .children(problem.map(|it| named_fact("Usage", it, cx))),
            )
            .when(!setup.variables.is_empty(), |overview| {
                overview.child(section("Environment variables", cx).children(variables))
            })
            .when(!setup.mounts.is_empty(), |overview| {
                overview.child(section("Files from elsewhere", cx).children(mounts))
            })
    }

    /// The ports that a container says it has, each with a way to use it here.
    fn ports(&self, container: &Container, cx: &Context<Self>) -> Option<Div> {
        let forwards = &self.shared.forwards;
        let about = &self.about().resource;
        let ports = container.setup.ports.iter().enumerate();
        let ports = ports.map(|(place, port)| {
            let target = ForwardTarget::of_pod(about, port).filter(|_| !self.is_deleted);
            let forward = target.map(|target| forward_button(forwards, target, cx));
            let (buttons, problem) = forward.unzip();
            div()
                .id(("port", place))
                .role(Role::Group)
                .test_support()
                .aria_label(port.text.clone())
                .v_flex()
                .child(
                    div()
                        .h_flex()
                        .flex_wrap()
                        .gap_x_3()
                        .child(text("value", port.text.clone()))
                        .children(buttons),
                )
                .children(problem.flatten())
        });
        (!container.setup.ports.is_empty()).then(|| div().v_flex().children(ports))
    }

    fn variable_row(
        &self,
        place: usize,
        variable: &Variable,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let (name, before, from) = match variable {
            Variable::Written { name } => {
                (name.clone(), "Its value is in the pod's YAML".into(), None)
            }
            Variable::Field { name, field } => (name.clone(), format!("From {field}"), None),
            Variable::Key { name, key, from } => (name.clone(), format!("{key} from"), Some(from)),
            Variable::All { prefix, from } if prefix.is_empty() => (
                "Several".to_owned(),
                "Everything from".to_owned(),
                Some(from),
            ),
            Variable::All { prefix, from } => (
                format!("{prefix}…"),
                "Everything from".to_owned(),
                Some(from),
            ),
        };
        self.source_row(("variable", place), name, before, from, cx)
    }

    fn mount_row(
        &self,
        place: usize,
        mount: &Mount,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let from = if mount.is_read_only {
            "Read-only, from"
        } else {
            "From"
        };
        let (before, from) = match &mount.from {
            MountSource::Resource(link) => (from.to_owned(), Some(link)),
            MountSource::Empty => ("Starts empty, and goes away with the pod".to_owned(), None),
            MountSource::Node(path) => (format!("{from} {path} on the node"), None),
            MountSource::Other(name) => (format!("{from} the volume {name}"), None),
        };
        self.source_row(("mount", place), mount.path.clone(), before, from, cx)
    }

    /// A name, and below it where that comes from.
    fn source_row(
        &self,
        id: (&'static str, usize),
        name: String,
        before: String,
        from: Option<&Link>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let from = from.map(|from| {
            let label = format!("{} {}", from.kind, from.name);
            (label, self.shared.kinds.read(cx).find(from))
        });
        let label = match &from {
            Some((source, _)) => format!("{name}: {before} {source}"),
            None => format!("{name}: {before}"),
        };
        div()
            .id(id)
            .test_support()
            .aria_label(label)
            .v_flex()
            .child(text("name", name))
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .gap_1()
                    .text_color(cx.theme().muted_foreground)
                    .child(before)
                    .children(from.map(|(label, to)| match to {
                        Some(to) => link(label, to, cx).into_any_element(),
                        None => label.into_any_element(),
                    })),
            )
    }
}

/// What the overview of a pod has no space for.
fn facts(
    container: &Container,
    usage: Option<Usage>,
    ports: Option<Div>,
    now: SystemTime,
    cx: &App,
) -> Vec<AnyElement> {
    let (setup, limits) = (&container.setup, container.limits);
    let ago = |age: Option<String>| age.map(|age| format!("{age} ago"));
    let cpu = amounts(
        usage.map(|usage| usage.cpu),
        setup.requests.cpu,
        limits.cpu,
        amount::short_cores,
    );
    let memory = amounts(
        usage.map(|usage| usage.memory),
        setup.requests.memory,
        limits.memory,
        amount::memory,
    );
    let last = container.last_exit.as_ref().or(match &container.state {
        ContainerState::Stopped(exit) => Some(exit),
        _ => None,
    });
    let state = [
        ("CPU cores", Some(cpu)),
        ("Memory", Some(memory)),
        ("Started", ago(container.age(now))),
        ("Last stop", last.map(|exit| exit_text(exit, now))),
    ];
    let mut facts = vec![
        ("Command", setup.command.as_deref().map(shorten)),
        ("Arguments", setup.arguments.as_deref().map(shorten)),
    ];
    facts.extend(setup.checks.iter().map(|check| {
        let name = match check.about {
            CheckAbout::Started => "Start check",
            CheckAbout::Ready => "Ready check",
            CheckAbout::Alive => "Live check",
        };
        (name, Some(check.text.clone()))
    }));
    let named = |(name, value): (_, Option<String>)| Some(named_fact(name, value?, cx));
    let ports = ports.map(|ports| fact("Ports", ports, cx));
    let state = state.into_iter().filter_map(named);
    let facts = state
        .chain(ports)
        .chain(facts.into_iter().filter_map(named));
    [Some(named_fact("Image", container.image.clone(), cx))]
        .into_iter()
        .chain([container.image_id.as_ref().map(|id| id_fact(id, cx))])
        .flatten()
        .chain(facts)
        .map(IntoElement::into_any_element)
        .collect()
}

fn named_fact(name: &'static str, value: impl Into<SharedString>, cx: &App) -> Div {
    let value = value.into();
    let id = format!("container-{}", name.to_lowercase().replace(' ', "-"));
    let value = div()
        .id(SharedString::from(id))
        .test_support()
        .aria_label(value.clone())
        .child(text(name, value));
    fact(name, value, cx)
}

/// Too long to read, so what matters is to copy it, and to compare how it
/// starts.
fn id_fact(id: &ImageId, cx: &App) -> Div {
    let (name, id) = match id {
        ImageId::Digest(id) => ("Digest", id),
        ImageId::Local(id) => ("Image ID", id),
    };
    let id = SharedString::from(id.clone());
    let value = div()
        .id("container-image-id")
        .test_support()
        .aria_label(id.clone())
        .h_flex()
        .gap_1()
        .child(div().min_w_0().truncate().child(id.clone()))
        .child(
            Clipboard::new("copy-image-id")
                .tooltip(format!("Copy {id}"))
                .accessibility_label(format!("Copy {}", name.to_lowercase()))
                .value(id),
        );
    fact(name, value, cx)
}

/// Such as `0.25 in use, 0.1 reserved, at most 0.5`.
fn amounts(
    used: Option<f64>,
    reserved: Option<f64>,
    limit: Option<f64>,
    text: fn(f64) -> String,
) -> String {
    let parts = [
        used.map(|it| format!("{} in use", text(it))),
        reserved.map(|it| format!("{} reserved", text(it))),
        Some(limit.map_or("no limit".to_owned(), |it| format!("at most {}", text(it)))),
    ];
    upper(&parts.into_iter().flatten().collect::<Vec<_>>().join(", "))
}

/// Such as `Error, exit code 1, 5m ago`.
fn exit_text(exit: &Exit, now: SystemTime) -> String {
    let age = exit.age(now).map(|age| format!(", {age} ago"));
    let age = age.unwrap_or_default();
    format!("{}, exit code {}{age}", exit.reason, exit.code)
}

fn shorten(text: &str) -> String {
    match text.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

fn role(container: &Container) -> Option<&'static str> {
    match container.role {
        ContainerRole::Main => None,
        ContainerRole::Init => Some("Init"),
        ContainerRole::Sidecar => Some("Sidecar"),
    }
}

fn restarts(container: &Container) -> Option<String> {
    let times = match container.restarts {
        0 => return None,
        1 => "once".to_owned(),
        count => format!("{count} times"),
    };
    Some(match &container.last_exit {
        Some(exit) => format!("Restarted {times}. Last time: {}.", lower(&exit.summary())),
        None => format!("Restarted {times}."),
    })
}

/// What Kubernetes says about why it doesn't run.
fn message(container: &Container) -> Option<String> {
    match &container.state {
        ContainerState::Waiting { message, .. } => message.clone(),
        ContainerState::Stopped(exit) => exit.message.clone(),
        ContainerState::NotStarted | ContainerState::Running => None,
    }
}

/// Such as `Uses 0.25 of 0.5 CPU cores and 64 MiB of 256 MiB memory.`
fn usage_text(usage: Usage, limits: Limits) -> String {
    let of = |used: f64, limit: Option<f64>, text: fn(f64) -> String| match limit {
        Some(limit) => format!("{} of {}", text(used), text(limit)),
        None => text(used),
    };
    format!(
        "Uses {} CPU cores and {} memory.",
        of(usage.cpu, limits.cpu, amount::short_cores),
        of(usage.memory, limits.memory, amount::memory)
    )
}

/// For the middle of a sentence.
fn lower(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().map(|first| first.to_lowercase());
    first.into_iter().flatten().chain(letters).collect()
}
