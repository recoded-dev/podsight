//! The dialogs that ask before anything in a cluster changes. Only this file
//! may confirm a change.

use std::{rc::Rc, time::SystemTime};

use gpui_kit::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled,
    Subscription, Task, Window,
    base::TestSupportExt,
    component::{
        ActiveTheme, Disableable, StyledExt, WindowExt,
        alert::Alert,
        button::{Button, ButtonVariants},
        dialog::DialogId,
        input::{Input, InputEvent, InputState, NumberInput},
        notification::Notification,
    },
    div,
    prelude::*,
    px, rems,
};
use podsight_core::{
    Action, Backend, Change, Cluster, Error, ResourceKind, ResourceRef, Result, Subject,
};

use crate::{
    overview::fact,
    text::{text, upper},
};

/// Kubernetes has no larger numbers for this.
const MOST_REPLICAS: u32 = i32::MAX.unsigned_abs();

/// Asks whether PodSight may change anything in a cluster.
pub fn allow_changes(
    cluster: &Cluster,
    when_allowed: impl Fn(&mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let cluster = cluster.clone();
    let when_allowed = Rc::new(when_allowed);
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (cluster, when_allowed) = (cluster.clone(), when_allowed.clone());
        dialog
            .w(px(460.))
            .title(format!("Allow changes to {}?", cluster.context()))
            .description(
                "This is for this workspace, until you switch to another cluster or quit \
                 PodSight. It still asks before each change.",
            )
            .confirm()
            .ok_text("Allow changes")
            .on_ok(move |_, _, cx| {
                cluster.set_read_only(false);
                when_allowed(cx);
                true
            })
    });
}

/// Shows what a change does and to what, and makes it if the user agrees.
pub struct Confirmation {
    backend: Rc<Backend>,
    cluster: Cluster,
    about: ResourceRef,
    action: Action,
    /// What the cluster has right now. Missing while it is asked.
    subject: Option<Subject>,
    /// What the user has to type first.
    field: Option<Entity<InputState>>,
    _typing: Option<Subscription>,
    problem: Option<SharedString>,
    is_sending: bool,
    dialog: Option<DialogId>,
    _task: Task<()>,
}

impl Confirmation {
    pub fn open(
        backend: Rc<Backend>,
        cluster: Cluster,
        about: ResourceRef,
        action: Action,
        window: &mut Window,
        cx: &mut App,
    ) {
        let title = format!("{} {}?", upper(action.verb()), what(&about));
        let this = cx.new(|cx| {
            let field = Field::of(action, &about).map(|field| {
                cx.new(|cx| {
                    let state = InputState::new(window, cx);
                    match field {
                        Field::Replicas => state
                            .min(0.)
                            .max(MOST_REPLICAS.into())
                            .validate(|text, _| text.chars().all(|it| it.is_ascii_digit())),
                        Field::Name => state,
                    }
                })
            });
            let mut this = Self {
                backend,
                cluster,
                about,
                action,
                subject: None,
                _typing: field.as_ref().map(|field| {
                    cx.subscribe(field, |_, _, event, cx| {
                        if let InputEvent::Change = event {
                            cx.notify();
                        }
                    })
                }),
                field,
                problem: None,
                is_sending: false,
                dialog: None,
                _task: Task::ready(()),
            };
            this.look_up(window, cx);
            this
        });
        let shown = this.clone();
        let dialog = window.open_alert_dialog(cx, move |dialog, _, _| {
            let (when_ok, when_cancelled) = (shown.clone(), shown.clone());
            dialog
                .w(px(480.))
                .title(title.clone())
                .child(shown.clone())
                // Its own buttons are in there.
                .footer(div())
                .pb_0()
                // Enter in a text field does this.
                .on_ok(move |_, window, cx| {
                    when_ok.update(cx, |this, cx| this.send(window, cx));
                    false
                })
                // The answer has to arrive somewhere.
                .on_cancel(move |_, _, cx| !when_cancelled.read(cx).is_sending)
        });
        this.update(cx, |this, _| this.dialog = Some(dialog));
    }

    /// The list on screen can be behind, and a name says nothing about whether
    /// it is still the same one.
    fn look_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.subject = None;
        let subject = self
            .backend
            .look_up(&self.cluster, &self.about, self.action);
        self._task = cx.spawn_in(window, async move |this, cx| {
            let subject = subject.await;
            this.update_in(cx, |this, window, cx| {
                match subject {
                    Ok(subject) => {
                        this.offer(&subject, window, cx);
                        this.subject = Some(subject);
                    }
                    // Why the change failed says more than this.
                    Err(error) => {
                        this.problem.get_or_insert_with(|| sentence(&error));
                    }
                }
                cx.notify();
            })
            .ok();
        });
    }

    /// Starts with the number that there is now.
    fn offer(&self, subject: &Subject, window: &mut Window, cx: &mut Context<Self>) {
        if let (Some(field), Some(now)) = (&self.field, subject.replicas()) {
            field.update(cx, |field, cx| {
                // Not when the user tries again.
                if field.value().is_empty() {
                    field.set_value(now.to_string(), window, cx);
                    field.focus(window, cx);
                    field.select_all(window, cx);
                }
            });
        }
    }

    /// How many replicas there are, and how many the user wants.
    fn numbers(&self, cx: &App) -> Option<(u32, u32)> {
        let now = self.subject.as_ref()?.replicas()?;
        let wanted = self.field.as_ref()?.read(cx).value().parse().ok()?;
        (wanted <= MOST_REPLICAS).then_some((now, wanted))
    }

    /// What to do if the user agrees, once that is clear.
    fn change(&self, cx: &App) -> Option<Change> {
        let subject = self.subject.as_ref().filter(|_| !self.is_sending)?;
        match self.action {
            Action::Restart => Some(subject.restart()),
            Action::Scale => {
                let (now, wanted) = self.numbers(cx)?;
                (now != wanted).then(|| subject.scale(wanted))
            }
            // Not offered yet.
            Action::Edit => None,
            Action::Delete => {
                let typed = self.field.as_ref().map(|field| field.read(cx).value());
                let is_sure = typed.is_none_or(|typed| typed == self.about.name.as_str());
                is_sure.then(|| subject.delete())
            }
        }
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(change) = self.change(cx) else {
            return;
        };
        self.is_sending = true;
        self.problem = None;
        // The user saw the context, the namespace and the resource, and agreed.
        let answer = self.backend.change(change.confirm());
        self._task = cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            this.update_in(cx, |this, window, cx| this.finish(answer, window, cx))
                .ok();
        });
        cx.notify();
    }

    fn finish(&mut self, answer: Result<()>, window: &mut Window, cx: &mut Context<Self>) {
        self.is_sending = false;
        match answer {
            Ok(()) => {
                window.push_notification(Notification::success(self.done(cx)), cx);
                self.close(window, cx);
            }
            Err(error) => {
                self.problem = Some(sentence(&error));
                // Before anyone tries again, see what there is now.
                self.look_up(window, cx);
            }
        }
        cx.notify();
    }

    fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = self.dialog {
            // Its content is this, which is in use until later.
            window.defer(cx, move |window, cx| {
                window.close_dialog_by_id(dialog, cx);
            });
        }
    }

    /// What will happen.
    fn explanation(&self, cx: &App) -> String {
        match self.action {
            Action::Restart => {
                "Kubernetes replaces its pods with new ones, the same way as for an \
                 update. Nothing else about it changes."
                    .to_owned()
            }
            Action::Scale => scale_explanation(self.numbers(cx), &self.about),
            Action::Edit => String::new(),
            Action::Delete => {
                let owner = self.subject.as_ref().and_then(Subject::owner);
                delete_explanation(&self.about, owner)
            }
        }
    }

    fn done(&self, cx: &App) -> String {
        let what = what(&self.about);
        match self.action {
            Action::Restart => format!("{what} is restarting."),
            Action::Scale => {
                let (_, wanted) = self.numbers(cx).unwrap_or_default();
                format!("{what} is scaling to {}.", count(wanted, &self.about))
            }
            Action::Edit => format!("{what} has changed."),
            Action::Delete => format!("{what} is being deleted."),
        }
    }

    fn replicas_field(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let title = upper(count(2, &self.about).trim_start_matches("2 "));
        let field = NumberInput::new(self.field.as_ref()?)
            .accessibility_label(title.clone())
            .disabled(self.subject.is_none() || self.is_sending);
        let field = div().w(rems(9.)).child(field);
        Some(fact(title, field, cx).items_center())
    }

    /// Typing a name takes a moment to think, for what can't be made again.
    fn name_field(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let title = format!("Type {} to delete it:", self.about.name);
        let field = Input::new(self.field.as_ref()?)
            .aria_label(title.clone())
            .disabled(self.is_sending);
        let title = div().text_color(cx.theme().muted_foreground).child(title);
        let field = div().id("change-name").test_support().child(field);
        Some(div().v_flex().gap_2().child(title).child(field))
    }

    fn facts(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let about = &self.about;
        let subject = self.subject.as_ref();
        let resource = match subject.and_then(|it| it.age(SystemTime::now())) {
            Some(age) => format!("{}, created {age} ago", what(about)),
            None => what(about),
        };
        let row = |id: &'static str, title: &str, value: String| {
            let value = div()
                .id(id)
                .test_support()
                .aria_label(value.clone())
                .child(text("value", value));
            fact(title.to_owned(), value, cx)
        };
        div()
            .v_flex()
            .gap_1()
            .child(row(
                "change-context",
                "Context",
                self.cluster.context().to_owned(),
            ))
            .children(
                about
                    .namespace()
                    .map(|namespace| row("change-namespace", "Namespace", namespace.to_owned())),
            )
            .child(row("change-resource", "Resource", resource))
    }
}

/// What a dialog asks for.
enum Field {
    Replicas,
    Name,
}

impl Field {
    fn of(action: Action, about: &ResourceRef) -> Option<Self> {
        match action {
            Action::Restart | Action::Edit => None,
            Action::Scale => Some(Self::Replicas),
            Action::Delete => takes_much_along(&about.kind).then_some(Self::Name),
        }
    }
}

/// Deleting one of these can take data or a large part of the cluster with it.
fn takes_much_along(kind: &ResourceKind) -> bool {
    [
        "namespaces",
        "nodes",
        "persistentvolumes",
        "persistentvolumeclaims",
        "customresourcedefinitions.apiextensions.k8s.io",
    ]
    .contains(&&*kind.key())
}

/// What else is gone, or comes back.
fn delete_explanation(about: &ResourceRef, owner: Option<&str>) -> String {
    let effect = match (&*about.kind.key(), owner) {
        ("pods", Some(owner)) => {
            return format!(
                "Kubernetes stops it. {owner} usually starts a new one in its place, so \
                 this is also how to restart a single pod."
            );
        }
        (_, Some(owner)) => {
            return format!("{owner} made it, and may make it again.");
        }
        ("pods", None) => "Kubernetes stops it, and nothing starts it again.",
        (
            "deployments.apps" | "statefulsets.apps" | "daemonsets.apps" | "replicasets.apps"
            | "jobs.batch",
            None,
        ) => "Its pods stop and are deleted too.",
        ("cronjobs.batch", None) => "The Jobs that it made are deleted too.",
        ("namespaces", None) => {
            "Everything in it is deleted too: its pods, Services, Secrets and volume claims."
        }
        ("nodes", None) => {
            "Kubernetes forgets this node and deletes the pods on it. The machine itself \
             keeps running."
        }
        ("persistentvolumes" | "persistentvolumeclaims", None) => {
            "The data that is stored on it can be lost."
        }
        ("customresourcedefinitions.apiextensions.k8s.io", None) => {
            "Everything of this kind is deleted too, in the whole cluster."
        }
        ("services" | "ingresses.networking.k8s.io", None) => {
            "Whatever is behind it can't be reached through it anymore."
        }
        ("configmaps" | "secrets", None) => "Pods that need it can't start without it.",
        _ => "",
    };
    format!("{effect} This can't be undone.")
        .trim_start()
        .to_owned()
}

/// `3 pods`. Kinds that someone added can have replicas of anything.
fn count(number: u32, about: &ResourceRef) -> String {
    let noun = if about.kind.is_custom() {
        "replica"
    } else {
        "pod"
    };
    let end = if number == 1 { "" } else { "s" };
    format!("{number} {noun}{end}")
}

/// What happens when it goes from one number to the other. Saying how many
/// start or stop shows a zero too many.
fn scale_explanation(numbers: Option<(u32, u32)>, about: &ResourceRef) -> String {
    match numbers {
        None => "Choose how many there should be.".to_owned(),
        Some((now, wanted)) if now == wanted => {
            format!("It has {} now. Choose another number.", count(now, about))
        }
        Some((now, 0)) => format!(
            "Kubernetes stops {}. Nothing is left running until you scale it up again.",
            if now == 1 {
                "the only one".to_owned()
            } else {
                format!("all {}", count(now, about))
            }
        ),
        Some((now, wanted)) if now < wanted => {
            format!("Kubernetes starts {} more.", wanted - now)
        }
        Some((now, wanted)) => {
            format!(
                "Kubernetes stops {} of {}.",
                now - wanted,
                count(now, about)
            )
        }
    }
}

/// Such as `Deployment web`.
fn what(about: &ResourceRef) -> String {
    format!("{} {}", about.kind.name, about.name)
}

/// Errors are parts of a sentence.
fn sentence(error: &Error) -> SharedString {
    let text = upper(&error.to_string());
    if text.ends_with('.') {
        text.into()
    } else {
        format!("{text}.").into()
    }
}

impl Render for Confirmation {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let explanation = self.explanation(cx);
        let warnings = self.subject.as_ref().map(Subject::warnings);
        let warnings = warnings.unwrap_or_default();
        let is_waiting = self.subject.is_none() && self.problem.is_none();
        let buttons = div()
            .h_flex()
            .justify_end()
            .gap_2()
            // The first one gets the focus, so Enter doesn't change anything by
            // itself.
            .child(
                Button::new("cancel")
                    .label("Cancel")
                    .disabled(self.is_sending)
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            )
            .child(
                Button::new("ok")
                    .map(|button| match self.action {
                        Action::Delete => button.danger(),
                        _ => button.primary(),
                    })
                    .label(upper(self.action.verb()))
                    .loading(self.is_sending || is_waiting)
                    .disabled(self.change(cx).is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
            );
        div()
            .v_flex()
            .gap_4()
            .child(self.facts(cx))
            .when(self.action == Action::Scale, |dialog| {
                dialog.children(self.replicas_field(cx))
            })
            .child(
                div()
                    .id("change-explanation")
                    .test_support()
                    .aria_label(explanation.clone())
                    .child(explanation),
            )
            .when(self.action == Action::Delete, |dialog| {
                dialog.children(self.name_field(cx))
            })
            .children(warnings.iter().enumerate().map(|(place, warning)| {
                div()
                    .id(("change-warning", place))
                    .test_support()
                    .aria_label(warning.clone())
                    .child(Alert::warning("warning", warning.clone()))
            }))
            .children(self.problem.clone().map(|problem| {
                div()
                    .id("change-problem")
                    .test_support()
                    .aria_label(problem.clone())
                    .child(Alert::error("problem", problem))
            }))
            .child(buttons)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_scaling_does() {
        let deployment = ResourceKind::new("apps", "v1", "deployments", "Deployment", true);
        let machines = ResourceKind::new("example.com", "v1", "machines", "Machines", true);
        let explain = |kind: &ResourceKind, now, wanted| {
            let about = ResourceRef::new(kind.clone(), "shop", "web");
            scale_explanation(Some((now, wanted)), &about)
        };
        for (now, wanted, expected) in [
            (3, 3, "It has 3 pods now. Choose another number."),
            (3, 30, "Kubernetes starts 27 more."),
            (3, 2, "Kubernetes stops 1 of 3 pods."),
            (0, 1, "Kubernetes starts 1 more."),
            (
                3,
                0,
                "Kubernetes stops all 3 pods. Nothing is left running until you scale it up again.",
            ),
            (
                1,
                0,
                "Kubernetes stops the only one. Nothing is left running until you scale it up again.",
            ),
        ] {
            assert_eq!(explain(&deployment, now, wanted), expected);
        }
        assert_eq!(
            explain(&machines, 2, 1),
            "Kubernetes stops 1 of 2 replicas."
        );
    }

    #[test]
    fn says_what_is_gone_after_deleting() {
        let explain = |kind: ResourceKind, owner| {
            delete_explanation(&ResourceRef::new(kind, "shop", "web"), owner)
        };
        let pod = explain(ResourceKind::pod(), Some("ReplicaSet web-7d"));
        assert!(pod.contains("ReplicaSet web-7d usually starts a new one"));
        assert!(!pod.contains("undone"), "{pod}");
        let pod = explain(ResourceKind::pod(), None);
        assert_eq!(
            pod,
            "Kubernetes stops it, and nothing starts it again. This can't be undone."
        );
        let other = ResourceKind::new("example.com", "v1", "machines", "Machine", true);
        assert_eq!(explain(other, None), "This can't be undone.");
    }
}
