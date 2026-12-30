use std::sync::Arc;

use gpui_kit::{
    AppContext, Context, Entity, EventEmitter, IntoElement, ParentElement, Render, SharedString,
    Styled, Subscription, Task, Window, actions, assets,
    base::TestSupportExt,
    component::{
        ActiveTheme, Disableable, IconName, Sizable, StyledExt,
        alert::Alert,
        button::{Button, ButtonVariants},
        input::{Editor, EditorState, InputEvent},
    },
    div,
    prelude::*,
};
use podsight_core::{Action, Edit, Manifest, ResourceRef, Subject, WatchState};

use crate::{
    actions::Actions,
    confirm::{Confirmation, allow_changes, discard_edits, sentence, what},
    text::{edit_text, read_only_editor},
};

actions!(yaml, [ReviewChanges]);

/// A resource the way Kubernetes stores it. Changes appear by themselves, but not
/// while the user selects text or searches, because that would move it.
pub struct YamlView {
    actions: Actions,
    about: ResourceRef,
    manifest: Option<Arc<Manifest>>,
    state: WatchState,
    /// Of Secrets and of environment variables, which can hold passwords.
    shows_values: bool,
    is_secret: bool,
    /// One of them in a sentence.
    noun: String,
    editor: Entity<EditorState>,
    /// The text on screen is not the newest.
    is_behind: bool,
    /// While the cluster is asked what to edit.
    starting: Option<Task<()>>,
    editing: Option<Editing>,
    /// Why the last thing that the user tried didn't work.
    problem: Option<SharedString>,
    _changed: Subscription,
    _watching: Task<()>,
}

/// The user's own version. The cluster doesn't have it yet.
struct Editing {
    /// What they started from.
    subject: Subject,
    /// Apart from the other one, which goes on following the cluster.
    editor: Entity<EditorState>,
    /// The text before the first change.
    start: SharedString,
    has_changes: bool,
    shows_values: bool,
    /// While the cluster looks at it.
    checking: Option<Task<()>>,
    _changed: Subscription,
}

/// The user wants to edit it. Whoever has the view makes room for that.
pub struct WantsEdit;

impl EventEmitter<WantsEdit> for YamlView {}

impl YamlView {
    pub fn new(
        actions: Actions,
        about: &ResourceRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| read_only_editor(window, cx).language("yaml").folding(true));
        let mut manifests = actions.backend.watch_manifest(&actions.cluster, about);
        Self {
            actions,
            about: about.clone(),
            manifest: None,
            state: WatchState::Loading,
            shows_values: false,
            is_secret: about.kind.key() == "secrets",
            noun: about.kind.singular(),
            is_behind: false,
            starting: None,
            editing: None,
            problem: None,
            _changed: cx.observe_in(&editor, window, |this, _, window, cx| {
                if this.is_behind && !this.is_in_use(cx) {
                    // The editor is still busy with the change.
                    cx.defer_in(window, Self::show_newest);
                }
            }),
            editor,
            _watching: cx.spawn_in(window, async move |this, cx| {
                while let Some(list) = manifests.next().await {
                    let update = this.update_in(cx, |this, window, cx| {
                        this.state = list.state;
                        // The last one stays when the pod is deleted.
                        if let Some(manifest) = list.items.into_iter().next()
                            && this.manifest.as_ref() != Some(&manifest)
                        {
                            this.manifest = Some(manifest);
                            this.is_behind = true;
                            if !this.is_in_use(cx) {
                                this.show_newest(window, cx);
                            }
                        }
                        cx.notify();
                    });
                    if update.is_err() {
                        return;
                    }
                }
            }),
        }
    }

    pub fn search(&mut self, cx: &mut Context<Self>) {
        let editing = self.editing.as_ref().map(|editing| &editing.editor);
        let editor = editing.unwrap_or(&self.editor).clone();
        editor.update(cx, |editor, cx| editor.open_search(false, cx));
    }

    fn is_in_use(&self, cx: &Context<Self>) -> bool {
        let editor = self.editor.read(cx);
        !editor.selected_range().is_empty() || editor.search_session().open
    }

    fn show_newest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(manifest) = &self.manifest else {
            return;
        };
        let yaml = manifest.yaml(self.shows_values).to_owned();
        self.is_behind = false;
        self.editor.update(cx, |editor, cx| {
            let scroll = editor.scroll_y_f64();
            editor.set_value(yaml, window, cx);
            editor.set_scroll_y_f64(scroll, cx);
        });
        cx.notify();
    }

    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// Whether something gets lost when this view goes away.
    pub fn has_changes(&self) -> bool {
        self.editing.as_ref().is_some_and(|it| it.has_changes)
    }

    /// In a read-only cluster, the user has to allow changes first.
    fn ask_to_edit(&self, window: &mut Window, cx: &mut Context<Self>) {
        let cluster = &self.actions.cluster;
        if !cluster.is_read_only() {
            cx.emit(WantsEdit);
            return;
        }
        let this = cx.weak_entity();
        let edit = move |_: &mut Window, cx: &mut gpui_kit::App| {
            this.update(cx, |_, cx| cx.emit(WantsEdit)).ok();
        };
        allow_changes(cluster, edit, window, cx);
    }

    /// Starts from what the cluster has right now.
    pub fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() || self.starting.is_some() {
            return;
        }
        self.problem = None;
        let Actions {
            backend, cluster, ..
        } = &self.actions;
        let subject = backend.look_up(cluster, &self.about, Action::Edit);
        self.starting = Some(cx.spawn_in(window, async move |this, cx| {
            let subject = subject.await;
            this.update_in(cx, |this, window, cx| {
                this.starting = None;
                match subject {
                    Ok(subject) => this.start(subject, window, cx),
                    Err(error) => this.problem = Some(sentence(&error)),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn start(&mut self, subject: Subject, window: &mut Window, cx: &mut Context<Self>) {
        let text = SharedString::from(subject.manifest().yaml(self.shows_values).to_owned());
        let scroll = self.editor.read(cx).scroll_y_f64();
        let editor = cx.new(|cx| {
            let mut editor = edit_text(window, cx).language("yaml");
            editor.set_value(text.clone(), window, cx);
            editor.set_scroll_y_f64(scroll, cx);
            editor
        });
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        self.editing = Some(Editing {
            subject,
            _changed: cx.subscribe(&editor, |this, editor, event, cx| {
                if let (InputEvent::Change, Some(editing)) = (event, &mut this.editing) {
                    editing.has_changes = editor.read(cx).value() != editing.start;
                    cx.notify();
                }
            }),
            editor,
            start: text,
            has_changes: false,
            shows_values: self.shows_values,
            checking: None,
        });
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.editing = None;
        self.problem = None;
        cx.notify();
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_changes() {
            self.stop(cx);
            return;
        }
        let this = cx.weak_entity();
        let stop = move |_: &mut Window, cx: &mut gpui_kit::App| {
            this.update(cx, |this, cx| this.stop(cx)).ok();
        };
        discard_edits(&[what(&self.about)], stop, window, cx);
    }

    /// Fills in what is hidden, and keeps what the user did.
    fn reveal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = &mut self.editing else {
            return;
        };
        let text = editing.editor.read(cx).value();
        match editing.subject.reveal(&text) {
            Ok(text) => {
                self.problem = None;
                editing.shows_values = true;
                editing.start = editing.subject.manifest().yaml(true).to_owned().into();
                editing.has_changes = editing.start != text.as_str();
                editing.editor.update(cx, |editor, cx| {
                    let scroll = editor.scroll_y_f64();
                    editor.set_value(text, window, cx);
                    editor.set_scroll_y_f64(scroll, cx);
                });
            }
            Err(error) => self.problem = Some(sentence(&error)),
        }
        cx.notify();
    }

    /// Lets the cluster try it out, and then shows the user what would change.
    fn review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editing = self.editing.as_mut().filter(|it| it.checking.is_none());
        let Some(editing) = editing else {
            return;
        };
        self.problem = None;
        cx.notify();
        let text = editing.editor.read(cx).value();
        let edit = match editing.subject.edit(&text) {
            Ok(edit) => edit,
            Err(error) => {
                self.problem = Some(sentence(&error));
                return;
            }
        };
        let review = self.actions.backend.try_out(&edit);
        editing.checking = Some(cx.spawn_in(window, async move |this, cx| {
            let review = review.await;
            this.update_in(cx, |this, window, cx| {
                if let Some(editing) = &mut this.editing {
                    editing.checking = None;
                }
                match review {
                    Ok(review) if !review.changes_something() => {
                        let same = "Nothing would change. The cluster has it like this already.";
                        this.problem = Some(same.into());
                    }
                    Ok(review) => this.confirm(edit, review, window, cx),
                    Err(error) => this.problem = Some(sentence(&error)),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn confirm(
        &self,
        edit: Edit,
        review: podsight_core::Review,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        let shows_values = self.editing.as_ref().is_some_and(|it| it.shows_values);
        let when_done = move |_: &mut Window, cx: &mut gpui_kit::App| {
            this.update(cx, |this, cx| this.stop(cx)).ok();
        };
        Confirmation::review(
            &self.actions,
            edit,
            review,
            shows_values,
            when_done,
            window,
            cx,
        );
    }

    fn search_button(cx: &Context<Self>) -> Button {
        Button::new("yaml-search")
            .ghost()
            .small()
            .icon(IconName::Search)
            .accessibility_label("Search in this YAML")
            .tooltip("Search in this YAML")
            .on_click(cx.listener(|this, _, _, cx| this.search(cx)))
    }

    fn values_button(&self, shows_values: bool) -> Button {
        let (icon, label) = if shows_values {
            (IconName::EyeOff, "Hide values")
        } else {
            (IconName::Eye, "Show values")
        };
        Button::new("yaml-values")
            .outline()
            .small()
            .icon(icon)
            .label(label)
            .tooltip(if self.is_secret {
                "The values of a Secret, as Kubernetes stores them: in base64"
            } else {
                "Environment variables can hold passwords"
            })
    }

    fn toolbar(&self, manifest: &Manifest, cx: &Context<Self>) -> impl IntoElement + use<> {
        let can_edit = self.actions.of(&self.about, cx).contains(&Action::Edit);
        let is_read_only = self.actions.cluster.is_read_only();
        bar()
            .when(can_edit, |toolbar| {
                toolbar.child(
                    Button::new("yaml-edit")
                        .outline()
                        .small()
                        // A button that does nothing wouldn't say why.
                        .map(|button| {
                            if is_read_only {
                                let tooltip = "This cluster is read-only. Click to allow changes.";
                                button
                                    .icon(assets::IconName::Lock)
                                    .label("Edit…")
                                    .tooltip(tooltip)
                            } else {
                                button.label("Edit")
                            }
                        })
                        .loading(self.starting.is_some())
                        .on_click(cx.listener(|this, _, window, cx| this.ask_to_edit(window, cx))),
                )
            })
            .when(manifest.has_hidden_values(), |toolbar| {
                let button = self.values_button(self.shows_values);
                toolbar.child(button.on_click(cx.listener(|this, _, window, cx| {
                    this.shows_values = !this.shows_values;
                    this.show_newest(window, cx);
                })))
            })
            .child(Self::search_button(cx))
            .child(div().flex_1())
            .when(self.is_behind, |toolbar| {
                toolbar.child(
                    Button::new("yaml-newest")
                        .secondary()
                        .small()
                        .label("Show the newest version")
                        .on_click(cx.listener(|this, _, window, cx| this.show_newest(window, cx))),
                )
            })
    }

    fn edit_bar(&self, editing: &Editing, cx: &Context<Self>) -> impl IntoElement + use<> {
        let is_checking = editing.checking.is_some();
        // Hiding them again could hide what the user just typed.
        let has_hidden = !editing.shows_values && editing.subject.manifest().has_hidden_values();
        bar()
            .child(
                Button::new("yaml-review")
                    .primary()
                    .small()
                    // It asks before it changes anything.
                    .label("Review changes…")
                    .loading(is_checking)
                    .disabled(!editing.has_changes || is_checking)
                    .on_click(cx.listener(|this, _, window, cx| this.review(window, cx))),
            )
            .child(
                Button::new("yaml-cancel")
                    .outline()
                    .small()
                    .label("Cancel")
                    .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))),
            )
            .when(has_hidden, |toolbar| {
                let button = self.values_button(false).disabled(is_checking);
                toolbar.child(
                    button.on_click(cx.listener(|this, _, window, cx| this.reveal(window, cx))),
                )
            })
            .child(Self::search_button(cx))
    }

    /// What to say while there is no text.
    fn nothing(&self) -> SharedString {
        match &self.state {
            WatchState::Loading => "Loading…".into(),
            WatchState::Live => format!("This {} does not exist anymore.", self.noun).into(),
            WatchState::Reconnecting { message }
            | WatchState::Stopped { message }
            | WatchState::Incomplete { message } => {
                format!("The YAML could not be loaded. Reason: {message}").into()
            }
        }
    }
}

fn bar() -> gpui_kit::Div {
    div()
        .h_flex()
        .flex_shrink_0()
        .flex_wrap()
        .gap_2()
        .px_3()
        .py_2()
}

impl Render for YamlView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div().v_flex().size_full().on_action(cx.listener(
            |this, _: &ReviewChanges, window, cx| {
                if this.has_changes() {
                    this.review(window, cx);
                }
            },
        ));
        let problem = self.problem.clone().map(|problem| {
            div()
                .id("yaml-problem")
                .test_support()
                .aria_label(problem.clone())
                .flex_shrink_0()
                .px_3()
                .pb_2()
                .child(Alert::warning("yaml-problem-text", problem))
        });
        let page = match (&self.editing, &self.manifest) {
            (Some(editing), _) => page.child(self.edit_bar(editing, cx)),
            (None, Some(manifest)) => page.child(self.toolbar(manifest, cx)),
            (None, None) => {
                let nothing = self.nothing();
                return page.children(problem).child(
                    div()
                        .id("yaml-empty")
                        .test_support()
                        .aria_label(nothing.clone())
                        .p_3()
                        .text_color(cx.theme().muted_foreground)
                        .child(nothing),
                );
            }
        };
        let editing = self.editing.as_ref();
        let editor = Editor::new(editing.map_or(&self.editor, |it| &it.editor));
        page.children(problem).child(
            div()
                .id(if editing.is_some() {
                    "yaml-editor"
                } else {
                    "yaml"
                })
                .test_support()
                .flex_1()
                .min_h_0()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(
                    editor
                        .readonly(editing.is_none_or(|it| it.checking.is_some()))
                        .appearance(false)
                        .aria_label("YAML")
                        .text_sm()
                        .size_full(),
                ),
        )
    }
}
