//! The dialogs that ask before anything in a cluster changes. Only this file
//! may confirm a change.

use std::{rc::Rc, time::SystemTime};

use gpui_kit::{
    App, AppContext, Context, IntoElement, ParentElement, Render, SharedString, Styled, Task,
    Window,
    base::TestSupportExt,
    component::{
        Disableable, StyledExt, WindowExt,
        alert::Alert,
        button::{Button, ButtonVariants},
        dialog::DialogId,
        notification::Notification,
    },
    div,
    prelude::*,
    px,
};
use podsight_core::{Action, Backend, Change, Cluster, Error, ResourceRef, Result, Subject};

use crate::{
    overview::fact,
    text::{text, upper},
};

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
            let mut this = Self {
                backend,
                cluster,
                about,
                action,
                subject: None,
                problem: None,
                is_sending: false,
                dialog: None,
                _task: Task::ready(()),
            };
            this.look_up(cx);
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
    fn look_up(&mut self, cx: &mut Context<Self>) {
        self.subject = None;
        let subject = self
            .backend
            .look_up(&self.cluster, &self.about, self.action);
        self._task = cx.spawn(async move |this, cx| {
            let subject = subject.await;
            this.update(cx, |this, cx| {
                match subject {
                    Ok(subject) => this.subject = Some(subject),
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

    /// What to do if the user agrees, once that is clear.
    fn change(&self) -> Option<Change> {
        let subject = self.subject.as_ref().filter(|_| !self.is_sending)?;
        match self.action {
            Action::Restart => Some(subject.restart()),
            Action::Scale | Action::Delete => None,
        }
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(change) = self.change() else {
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
                window.push_notification(Notification::success(self.done()), cx);
                self.close(window, cx);
            }
            Err(error) => {
                self.problem = Some(sentence(&error));
                // Before anyone tries again, see what there is now.
                self.look_up(cx);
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
    fn explanation(&self) -> &'static str {
        match self.action {
            Action::Restart => {
                "Kubernetes replaces its pods with new ones, the same way as for an \
                 update. Nothing else about it changes."
            }
            Action::Scale | Action::Delete => "",
        }
    }

    fn done(&self) -> String {
        let what = what(&self.about);
        match self.action {
            Action::Restart => format!("{what} is restarting."),
            Action::Scale | Action::Delete => what,
        }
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
                    .primary()
                    .label(upper(self.action.verb()))
                    .loading(self.is_sending || is_waiting)
                    .disabled(self.change().is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
            );
        div()
            .v_flex()
            .gap_4()
            .child(self.explanation())
            .child(self.facts(cx))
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
