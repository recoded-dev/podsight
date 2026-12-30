//! The parts of an overview that only some kinds have.

use std::{sync::Arc, time::SystemTime};

use gpui_kit::{
    App, Context, IntoElement, ParentElement, Role, SharedString, Styled,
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
    Entry, Health, Ingress, PodRow, ResourceRow, Service, WatchState, WatchedList,
};

use crate::{
    details_view::DetailsView,
    overview::section,
    status::status_label,
    text::{line_icon, text},
};

/// More would make the overview slow. Copying gives all of it.
const LONGEST: usize = 5000;
/// A Service or a node can have hundreds.
const MOST_PODS: usize = 100;

pub fn service_sections(service: &Service, cx: &App) -> impl IntoElement + use<> {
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
        div()
            .id(("port", place))
            .test_support()
            .aria_label(format!("{leads}, {}", port.about))
            .h_flex()
            .flex_wrap()
            .gap_x_3()
            .child(leads)
            .child(div().text_sm().text_color(muted).child(port.about.clone()))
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
    cx: &App,
) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    let routes = ingress.routes.iter().enumerate().map(|(place, route)| {
        let is_missing = services.is_some_and(|services| Ingress::is_missing(route, services));
        let mut target = route.target.clone();
        if is_missing {
            target.push_str(" (does not exist)");
        }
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
            .aria_label(format!("{} → {target}", route.address))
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
                    .child(div().min_w_0().child(target)),
            )
    });
    section("Where requests go", cx).child(div().v_flex().gap_2().children(routes))
}

/// The pods that something else is about, with problems first.
pub fn pods_section(
    pods: &WatchedList<PodRow>,
    now: SystemTime,
    cx: &App,
) -> impl IntoElement + use<> {
    let note = match &pods.state {
        WatchState::Loading => Some("Loading…".to_owned()),
        WatchState::Stopped { message } => Some(message.clone()),
        _ if pods.items.is_empty() => Some("None.".to_owned()),
        _ => None,
    };
    let mut rows: Vec<_> = pods
        .items
        .iter()
        .map(|pod| (pod.health(now), pod))
        .collect();
    rows.sort_by_key(|(health, _)| match health {
        Health::NeedsAttention => 0,
        Health::Changing => 1,
        Health::Healthy => 2,
    });
    let more = rows.len().saturating_sub(MOST_PODS);
    let muted = cx.theme().muted_foreground;
    let count = (!rows.is_empty()).then(|| format!(" ({})", rows.len()));
    let title = format!("Pods{}", count.unwrap_or_default());
    section(title, cx)
        .children(note.map(|note| {
            div()
                .id("pods-note")
                .test_support()
                .aria_label(note.clone())
                .text_color(muted)
                .child(note)
        }))
        .child(
            div()
                .v_flex()
                .gap_1()
                .children(rows.into_iter().take(MOST_PODS).enumerate().map(
                    |(place, (health, pod))| {
                        div()
                            .id(("pod", place))
                            .role(Role::Group)
                            .test_support()
                            .aria_label(format!("{}, {}", pod.name, pod.status))
                            .h_flex()
                            .gap_3()
                            .justify_between()
                            .child(div().min_w_0().truncate().child(pod.name.clone()))
                            .child(div().flex_shrink_0().child(status_label(
                                health,
                                pod.status.clone(),
                                cx,
                            )))
                    },
                )),
        )
        .when(more > 0, |section| {
            section.child(div().text_color(muted).child(format!("And {more} more.")))
        })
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
