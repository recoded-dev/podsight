//! The parts of an overview that only some kinds have.

use std::{sync::Arc, time::SystemTime};

use gpui_kit::{
    App, Context, Div, Entity, IntoElement, ParentElement, Role, SharedString, Styled,
    base::TestSupportExt,
    component::{
        ActiveTheme, IconName, Sizable, StyledExt,
        button::{Button, ButtonVariants},
        clipboard::Clipboard,
    },
    div,
    prelude::*,
};
use podsight_core::{
    Entry, ForwardTarget, Health, Ingress, PodRow, ResourceKind, ResourceRef, ResourceRow, Service,
    ServicePort, WatchState, WatchedList,
};

use crate::{
    details_view::DetailsView,
    forwards::{Forwards, forward_button},
    link::link,
    overview::section,
    status::status_label,
    text::{line_icon, text},
};

/// More would make the overview slow. Copying gives all of it.
const LONGEST: usize = 5000;
/// A Service or a node can have hundreds.
const MOST_MEMBERS: usize = 100;

/// `target` says what to forward for a port, if that is possible.
pub fn service_sections(
    service: &Service,
    target: impl Fn(&ServicePort) -> Option<ForwardTarget>,
    forwards: &Entity<Forwards>,
    cx: &App,
) -> Div {
    let muted = cx.theme().muted_foreground;
    let reach = service.reach.iter().enumerate();
    let reach = section("How to reach it", cx).children(reach.map(|(place, sentence)| {
        div()
            .id(("reach", place))
            .test_support()
            .aria_label(sentence.clone())
            .child(text("sentence", sentence.clone()))
    }));
    let ports = service.ports.iter().enumerate().map(|(place, port)| {
        let leads = format!("{} → port {} of its pods", port.port, port.target);
        let forward = target(port).map(|target| forward_button(forwards, target, cx));
        let (buttons, problem) = forward.unzip();
        div()
            .id(("port", place))
            .role(Role::Group)
            .test_support()
            .aria_label(format!("{leads}, {}", port.about))
            .v_flex()
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .gap_x_3()
                    .child(leads)
                    .child(div().text_sm().text_color(muted).child(port.about.clone()))
                    .children(buttons),
            )
            .children(problem.flatten())
    });
    div()
        .v_flex()
        .gap_5()
        .child(reach)
        .when(!service.ports.is_empty(), |sections| {
            sections.child(section("Ports", cx).child(div().v_flex().gap_1().children(ports)))
        })
}

/// `services` are those in the namespace, once they are known.
pub fn ingress_section(
    ingress: &Ingress,
    services: Option<&[Arc<ResourceRow>]>,
    cx: &Context<DetailsView>,
) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    let routes = ingress.routes.iter().enumerate().map(|(place, route)| {
        let is_missing = services.is_some_and(|services| Ingress::is_missing(route, services));
        let mut target = route.target.clone();
        if is_missing {
            target.push_str(" (does not exist)");
        }
        let service = route.service.as_ref();
        let name = service.map(|service| service.name.as_str());
        let parts = name.into_iter().chain([target.as_str()]);
        let parts: Vec<_> = parts.filter(|part| !part.is_empty()).collect();
        let label = format!("{} → {}", route.address, parts.join(", "));
        let below = if route.is_exact {
            "only this address"
        } else {
            "and everything below it"
        };
        let has_below = route.address.contains('/');
        div()
            .id(("route", place))
            .role(Role::Group)
            .test_support()
            .aria_label(label)
            .v_flex()
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .gap_x_3()
                    .child(text("address", route.address.clone()))
                    .when(has_below, |line| {
                        line.child(div().text_sm().text_color(muted).child(below))
                    }),
            )
            .child(
                div()
                    .h_flex()
                    .items_start()
                    .gap_2()
                    .child(if is_missing {
                        line_icon(IconName::TriangleAlert).text_color(cx.theme().red)
                    } else {
                        line_icon(IconName::ArrowRight).text_color(muted)
                    })
                    .children(service.map(|service| {
                        let name = service.name.clone();
                        if is_missing {
                            div().min_w_0().child(name)
                        } else {
                            div().min_w_0().child(link(name, service.clone(), cx))
                        }
                    }))
                    .child(div().min_w_0().child(target)),
            )
    });
    section("Where requests go", cx).child(div().v_flex().gap_2().children(routes))
}

/// Others that belong to the one on screen.
pub struct Member {
    about: ResourceRef,
    status: String,
    health: Health,
}

impl Member {
    pub fn pod(pod: &PodRow, now: SystemTime) -> Self {
        Self {
            about: ResourceRef::new(ResourceKind::pod(), &pod.namespace, &pod.name),
            status: pod.status.clone(),
            health: pod.health(now),
        }
    }

    pub fn job(job: &ResourceRow, now: SystemTime) -> Self {
        let status = job.status.as_ref();
        Self {
            about: ResourceRef::new(ResourceKind::job(), &job.namespace, &job.name),
            status: status.map(|status| status.text.clone()).unwrap_or_default(),
            health: job.health(now).unwrap_or(Health::Healthy),
        }
    }
}

/// `id` is for one of them, and `title` for all.
pub fn members_section(
    id: &'static str,
    title: &str,
    state: &WatchState,
    members: Vec<Member>,
    cx: &Context<DetailsView>,
) -> impl IntoElement + use<> {
    let note = match state {
        WatchState::Loading => Some("Loading…".to_owned()),
        WatchState::Stopped { message } => Some(message.clone()),
        _ if members.is_empty() => Some("None.".to_owned()),
        _ => None,
    };
    let more = members.len().saturating_sub(MOST_MEMBERS);
    let muted = cx.theme().muted_foreground;
    let title = match members.len() {
        0 => title.to_owned(),
        count => format!("{title} ({count})"),
    };
    let first = members.first().map(|member| member.about.namespace.clone());
    let has_many_places = members
        .iter()
        .any(|member| Some(&member.about.namespace) != first.as_ref());
    let rows = members.into_iter().take(MOST_MEMBERS).enumerate();
    let rows = rows.map(|(place, member)| {
        let Member {
            about,
            status,
            health,
        } = member;
        let namespace = has_many_places.then(|| about.namespace.clone());
        div()
            .id((id, place))
            .role(Role::Group)
            .test_support()
            .aria_label(format!("{}, {status}", about.name))
            .h_flex()
            .gap_3()
            .justify_between()
            .child(
                div()
                    .h_flex()
                    .min_w_0()
                    .gap_2()
                    .child(link(about.name.clone(), about, cx))
                    .children(namespace.map(|namespace| {
                        div()
                            .flex_shrink_0()
                            .text_sm()
                            .text_color(muted)
                            .child(namespace)
                    })),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .child(status_label(health, status, cx)),
            )
    });
    section(title, cx)
        .children(note.map(|note| {
            div()
                .id(SharedString::from(format!("{id}s-note")))
                .test_support()
                .aria_label(note.clone())
                .text_color(muted)
                .child(note)
        }))
        .child(div().v_flex().gap_1().children(rows))
        .when(more > 0, |section| {
            section.child(div().text_color(muted).child(format!("And {more} more.")))
        })
}

/// With problems first.
pub fn pods_section(
    pods: &WatchedList<PodRow>,
    now: SystemTime,
    cx: &Context<DetailsView>,
) -> impl IntoElement + use<> {
    let mut members: Vec<_> = pods.items.iter().map(|pod| Member::pod(pod, now)).collect();
    members.sort_by_key(|member| match member.health {
        Health::NeedsAttention => 0,
        Health::Changing => 1,
        Health::Healthy => 2,
    });
    members_section("pod", "Pods", &pods.state, members, cx)
}

fn size(bytes: usize) -> String {
    match bytes {
        1 => "1 byte".to_owned(),
        0..1024 => format!("{bytes} bytes"),
        _ => format!("{} KiB", bytes.div_ceil(1024)),
    }
}

impl DetailsView {
    pub(crate) fn entries_section(
        &self,
        entries: &[Entry],
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let title = if entries.is_empty() {
            "No values"
        } else {
            "Values"
        };
        let entries = entries.iter().map(|entry| self.entry_row(entry, cx));
        section(title, cx).child(div().v_flex().gap_3().children(entries))
    }

    fn entry_row(&self, entry: &Entry, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let name = SharedString::from(entry.name.clone());
        let is_shown = !entry.is_secret || self.revealed.contains(&entry.name);
        let value = match entry.text() {
            None => Err("Not text, so it can't be shown."),
            Some("") => Err("Empty."),
            Some(value) => Ok(value),
        };
        let shown = value.map(|value| match value.char_indices().nth(LONGEST) {
            Some((end, _)) => (value[..end].to_owned(), true),
            None => (value.to_owned(), false),
        });
        let can_toggle = entry.is_secret && value.is_ok();
        let (icon, toggle) = if is_shown {
            (IconName::EyeOff, "Hide")
        } else {
            (IconName::Eye, "Show")
        };
        let header = div()
            .h_flex()
            .gap_2()
            .child(div().min_w_0().font_semibold().child(name.clone()))
            .child(
                div()
                    .flex_1()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(size(entry.size())),
            )
            .when(can_toggle, |header| {
                let name = entry.name.clone();
                header.child(
                    Button::new(SharedString::from(format!("show-{name}")))
                        .ghost()
                        .xsmall()
                        .icon(icon)
                        .label(toggle)
                        .accessibility_label(format!("{toggle} {name}"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.revealed.remove(&name) {
                                this.revealed.insert(name.clone());
                            }
                            cx.notify();
                        })),
                )
            })
            .when(value.is_ok(), |header| {
                // Only looked up when the user clicks, so that a value is not
                // in more places than it has to be.
                let (view, wanted) = (cx.entity().downgrade(), entry.name.clone());
                header.child(
                    Clipboard::new(SharedString::from(format!("copy-{name}")))
                        .tooltip("Copy")
                        .accessibility_label(format!("Copy {name}"))
                        .value_fn(move |_, cx| {
                            let view = view.upgrade();
                            let value = view.and_then(|view| view.read(cx).value_of(&wanted));
                            value.unwrap_or_default().into()
                        }),
                )
            });
        let label = match &shown {
            Err(message) => format!("{name}: {message}"),
            Ok(_) if !is_shown => format!("{name}: hidden"),
            Ok((value, _)) => format!("{name}: {value}"),
        };
        div()
            .id(SharedString::from(format!("entry-{name}")))
            .role(Role::Group)
            .test_support()
            .aria_label(label)
            .v_flex()
            .gap_1()
            .child(header)
            .map(|row| match shown {
                Err(message) => row.child(div().text_color(theme.muted_foreground).child(message)),
                Ok((value, is_cut)) if is_shown => row
                    .child(
                        div()
                            .p_2()
                            .rounded(theme.radius)
                            .bg(theme.muted)
                            .text_sm()
                            .font_family(theme.mono_font_family.clone())
                            .child(text("value", value)),
                    )
                    .when(is_cut, |row| {
                        row.child(
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child("This is only the start. Copy it to get everything."),
                        )
                    }),
                Ok(_) => row,
            })
    }
}
