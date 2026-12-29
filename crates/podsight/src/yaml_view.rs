use std::{rc::Rc, sync::Arc};

use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled,
    Subscription, Task, Window,
    base::TestSupportExt,
    component::{
        ActiveTheme, IconName, Sizable, StyledExt,
        button::{Button, ButtonVariants},
        input::{Editor, EditorState},
    },
    div,
    prelude::*,
};
use podsight_core::{Backend, Cluster, Manifest, ResourceRef, WatchState};

use crate::text::read_only_editor;

/// A resource the way Kubernetes stores it. Changes appear by themselves, but not
/// while the user selects text or searches, because that would move it.
pub struct YamlView {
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
    _changed: Subscription,
    _watching: Task<()>,
}

impl YamlView {
    pub fn new(
        backend: &Rc<Backend>,
        cluster: &Cluster,
        about: &ResourceRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| read_only_editor(window, cx).language("yaml").folding(true));
        let mut manifests = backend.watch_manifest(cluster, about);
        Self {
            manifest: None,
            state: WatchState::Loading,
            shows_values: false,
            is_secret: about.kind.key() == "secrets",
            noun: about.kind.singular(),
            is_behind: false,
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
        self.editor
            .update(cx, |editor, cx| editor.open_search(false, cx));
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

    fn toolbar(&self, manifest: &Manifest, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (icon, label) = if self.shows_values {
            (IconName::EyeOff, "Hide values")
        } else {
            (IconName::Eye, "Show values")
        };
        div()
            .h_flex()
            .flex_shrink_0()
            .flex_wrap()
            .gap_2()
            .px_3()
            .py_2()
            .when(manifest.has_hidden_values(), |toolbar| {
                toolbar.child(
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
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.shows_values = !this.shows_values;
                            this.show_newest(window, cx);
                        })),
                )
            })
            .child(
                Button::new("yaml-search")
                    .ghost()
                    .small()
                    .icon(IconName::Search)
                    .accessibility_label("Search in this YAML")
                    .tooltip("Search in this YAML")
                    .on_click(cx.listener(|this, _, _, cx| this.search(cx))),
            )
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

impl Render for YamlView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div().v_flex().size_full();
        let Some(manifest) = &self.manifest else {
            let nothing = self.nothing();
            return page.child(
                div()
                    .id("yaml-empty")
                    .test_support()
                    .aria_label(nothing.clone())
                    .p_3()
                    .text_color(cx.theme().muted_foreground)
                    .child(nothing),
            );
        };
        page.child(self.toolbar(manifest, cx)).child(
            div()
                .id("yaml")
                .test_support()
                .flex_1()
                .min_h_0()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(
                    Editor::new(&self.editor)
                        .readonly(true)
                        .appearance(false)
                        .aria_label("YAML")
                        .text_sm()
                        .size_full(),
                ),
        )
    }
}
