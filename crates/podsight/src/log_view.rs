use std::{rc::Rc, sync::Arc};

use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement, Pixels,
    Render, Role, SharedString, Size, Styled, Subscription, Task, Window,
    base::{ElementExt, TestSupportExt},
    component::{
        ActiveTheme, Icon, IconName, Sizable, StyledExt,
        alert::Alert,
        button::{Button, ButtonVariants},
        input::{Editor, EditorState, RopeExt},
        menu::{DropdownMenu, PopupMenuItem},
    },
    div,
    prelude::*,
    rems,
};
use podsight_core::{
    Backend, Cluster, ContainerRole, ContainerState, LogLines, LogNews, LogState, LogStream,
    PodDetails,
};

/// How far from the end, in pixels, still counts as the end. Rounding can cause
/// a small difference.
const END: f64 = 2.;

/// What one container of a pod writes. Follows the end, but keeps still while
/// the user reads something above it or selects text.
pub struct LogView {
    backend: Rc<Backend>,
    cluster: Cluster,
    /// Missing until the pod is loaded.
    pod: Option<Arc<PodDetails>>,
    /// The name of the container on screen.
    container: Option<SharedString>,
    stream: Option<Following>,
    state: LogState,
    editor: Entity<EditorState>,
    /// The number of lines in the editor.
    count: usize,
    /// Lines that arrived while the text had to keep still.
    held: LogLines,
    is_at_end: bool,
    scroll: f64,
    size: Size<Pixels>,
    _scrolled: Subscription,
}

struct Following {
    stream: Rc<LogStream>,
    _receiving: Task<()>,
}

impl LogView {
    pub fn new(
        backend: &Rc<Backend>,
        cluster: &Cluster,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .line_number(false)
                .folding(false)
                .soft_wrap(true)
                .scroll_beyond_last_line(Some(0))
                .active_line_only_when_focused(true);
            // Also keeps the editor from remembering every line to undo it.
            editor.set_readonly(true, cx);
            editor
        });
        Self {
            backend: backend.clone(),
            cluster: cluster.clone(),
            pod: None,
            container: None,
            stream: None,
            state: LogState::Loading,
            count: 0,
            held: LogLines::default(),
            is_at_end: true,
            scroll: 0.,
            size: Size::default(),
            _scrolled: cx.observe_in(&editor, window, Self::follow_scrolling),
            editor,
        }
    }

    /// Call this with everything new about the pod.
    pub fn set_pod(&mut self, pod: &Arc<PodDetails>, window: &mut Window, cx: &mut Context<Self>) {
        self.pod = Some(pod.clone());
        if self.container.is_none()
            && let Some(container) = pod.container_to_read()
        {
            self.show(container.name.clone().into(), window, cx);
        }
        let has_ended = matches!(self.state, LogState::Ended | LogState::NoLogs { .. });
        if has_ended && self.is_running() {
            self.resume();
        }
        cx.notify();
    }

    /// Asks for the logs again, because the connection may be dead.
    pub fn resume(&self) {
        if let Some(following) = &self.stream {
            following.stream.resume();
        }
    }

    fn is_running(&self) -> bool {
        let containers = self.pod.iter().flat_map(|pod| &pod.containers);
        containers.into_iter().any(|container| {
            let is_shown = self.container.as_ref();
            is_shown.is_some_and(|name| *name == container.name)
                && container.state == ContainerState::Running
        })
    }

    fn show(&mut self, container: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pod) = &self.pod else {
            return;
        };
        let row = &pod.row;
        let stream =
            Rc::new(
                self.backend
                    .follow_logs(&self.cluster, &row.namespace, &row.name, &container),
            );
        self.container = Some(container);
        self.state = LogState::Loading;
        self.count = 0;
        self.held = LogLines::default();
        self.is_at_end = true;
        self.editor
            .update(cx, |editor, cx| editor.set_value("", window, cx));
        self.stream = Some(Following {
            stream: stream.clone(),
            _receiving: cx.spawn_in(window, async move |this, cx| {
                loop {
                    let news = stream.next().await;
                    let update = this.update_in(cx, |this, window, cx| {
                        this.receive(news, window, cx);
                    });
                    if update.is_err() {
                        return;
                    }
                }
            }),
        });
        cx.notify();
    }

    fn receive(&mut self, news: LogNews, window: &mut Window, cx: &mut Context<Self>) {
        self.state = news.state;
        self.held.append(news.lines);
        if self.is_at_end && !self.has_selection(cx) {
            self.add_held(window, cx);
        }
        cx.notify();
    }

    fn has_selection(&self, cx: &App) -> bool {
        !self.editor.read(cx).selected_range().is_empty()
    }

    /// Moves the lines that were held to the editor, and shows the end.
    fn add_held(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lines = std::mem::take(&mut self.held);
        if lines.is_empty() {
            return;
        }
        let count = self.count + lines.len();
        let surplus = count.saturating_sub(LogLines::MAX);
        let keeps_some = surplus < self.count;
        self.count = count - surplus;
        self.editor.update(cx, |editor, cx| {
            let mut text = lines.iter().collect::<Vec<_>>().join("\n");
            let end = editor.text().len();
            let first = if keeps_some {
                text.insert(0, '\n');
                editor.text().line_start_offset(surplus)
            } else {
                end
            };
            editor.replace_ranges([(0..first, String::new()), (end..end, text)], window, cx);
        });
        self.scroll_to_end(cx);
    }

    fn scroll_to_end(&mut self, cx: &mut Context<Self>) {
        self.is_at_end = true;
        // The editor only knows how far that is after it has laid out the new
        // lines. It then corrects a number that is too large.
        self.editor.update(cx, |editor, cx| {
            editor.set_scroll_y_f64(f64::from(f32::MIN), cx)
        });
    }

    fn go_to_end(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            let end = editor.selected_range().end;
            editor.set_selected_range(end..end, cx);
        });
        self.add_held(window, cx);
        self.scroll_to_end(cx);
        cx.notify();
    }

    /// Runs after each change in the editor, also those made by the user.
    fn follow_scrolling(
        &mut self,
        editor: Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = editor.read(cx);
        let scroll = editor.scroll_y_f64();
        // Other things also change where the end is, such as a smaller window.
        // Only scrolling means that the user wants to read something else.
        if scroll != self.scroll {
            self.scroll = scroll;
            let height = f64::from(f32::from(editor.input_bounds().size.height));
            self.is_at_end = editor.content_height_f64() + scroll <= height + END;
            cx.notify();
        }
        if self.is_at_end && !self.held.is_empty() && !self.has_selection(cx) {
            // The editor is still busy with the change.
            cx.defer_in(window, Self::add_held);
        }
    }

    fn toolbar(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let containers = self.pod.iter().flat_map(|pod| &pod.containers);
        let containers: Vec<_> = containers
            .map(|container| {
                let name = SharedString::from(container.name.clone());
                let title = match container.role {
                    ContainerRole::Main => name.clone(),
                    ContainerRole::Setup => format!("{name} (setup)").into(),
                    ContainerRole::Sidecar => format!("{name} (sidecar)").into(),
                };
                (name, title)
            })
            .collect();
        let lines = match self.count {
            1 => "1 line".to_owned(),
            count => format!("{} lines", grouped(count)),
        };
        let status = match &self.state {
            LogState::Loading => "Loading…".to_owned(),
            LogState::Ended if self.count > 0 => format!("The container stopped. {lines}"),
            _ if self.count > 0 => lines,
            _ => String::new(),
        };
        if containers.len() < 2 && status.is_empty() {
            return None;
        }
        let current = self.container.clone().unwrap_or_default();
        let this = cx.weak_entity();
        let toolbar = div()
            .h_flex()
            .flex_shrink_0()
            .gap_2()
            .px_3()
            .py_2()
            .text_sm()
            .when(containers.len() > 1, |toolbar| {
                toolbar.child(
                    Button::new("log-container")
                        .outline()
                        .small()
                        .label(format!("Container: {current}"))
                        .dropdown_caret(true)
                        .dropdown_menu(move |menu, _, _| {
                            containers.iter().fold(menu, |menu, (name, title)| {
                                let (this, name) = (this.clone(), name.clone());
                                menu.item(
                                    PopupMenuItem::new(title.clone())
                                        .checked(name == current)
                                        .on_click(move |_, window, cx| {
                                            let name = name.clone();
                                            this.update(cx, |this, cx| {
                                                this.show(name, window, cx);
                                            })
                                            .ok();
                                        }),
                                )
                            })
                        }),
                )
            })
            .child(div().flex_1())
            .child(
                div()
                    .id("log-status")
                    .test_support()
                    .aria_label(status.clone())
                    .text_color(cx.theme().muted_foreground)
                    .child(status),
            );
        Some(toolbar)
    }

    /// Says why nothing new arrives.
    fn problem(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let (LogState::Reconnecting { message } | LogState::Stopped { message }) = &self.state
        else {
            return None;
        };
        let title = if self.count > 0 {
            "These logs may be out of date"
        } else {
            "The logs could not be loaded"
        };
        let message = SharedString::from(format!("Reason: {message}"));
        Some(
            div()
                .id("log-problem")
                .role(Role::Group)
                .test_support()
                .aria_label(format!("{title}. {message}"))
                .px_3()
                .pb_2()
                .child(
                    Alert::warning("log-problem-text", message)
                        .title(title)
                        .icon(Icon::new(IconName::TriangleAlert).text_color(cx.theme().yellow))
                        .text_color(cx.theme().foreground),
                ),
        )
    }

    /// What to say instead of an empty page.
    fn nothing(&self) -> Option<SharedString> {
        if self.count > 0 {
            return None;
        }
        Some(match &self.state {
            LogState::Live => "The container has not written anything yet.".into(),
            LogState::Ended => "The container stopped without writing anything.".into(),
            LogState::NoLogs { message } => {
                format!("There are no logs yet. Kubernetes says: {message}").into()
            }
            LogState::Loading | LogState::Reconnecting { .. } | LogState::Stopped { .. } => {
                return None;
            }
        })
    }
}

/// Such as `10,000`.
fn grouped(number: usize) -> String {
    if number < 1_000 {
        return number.to_string();
    }
    format!("{},{:03}", grouped(number / 1_000), number % 1_000)
}

impl Focusable for LogView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl Render for LogView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let nothing = self.nothing();
        let is_still = !self.is_at_end || !self.held.is_empty();
        let this = cx.weak_entity();
        div()
            .v_flex()
            .size_full()
            .children(self.toolbar(cx))
            .children(self.problem(cx))
            .child(
                div()
                    .id("log")
                    .test_support()
                    .relative()
                    .flex_1()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .min_h_0()
                    .on_prepaint(move |bounds, window, cx| {
                        // The end is somewhere else in a panel of another size.
                        window.defer(cx, move |_, cx| {
                            this.update(cx, |this, cx| {
                                if this.size != bounds.size {
                                    this.size = bounds.size;
                                    if this.is_at_end {
                                        this.scroll_to_end(cx);
                                    }
                                }
                            })
                            .ok();
                        });
                    })
                    .map(|log| match nothing {
                        Some(nothing) => log.child(
                            div()
                                .id("log-empty")
                                .test_support()
                                .aria_label(nothing.clone())
                                .p_3()
                                .text_color(cx.theme().muted_foreground)
                                .child(nothing),
                        ),
                        None => log.child(
                            Editor::new(&self.editor)
                                .readonly(true)
                                .appearance(false)
                                .aria_label("Logs")
                                .text_sm()
                                .size_full(),
                        ),
                    })
                    .when(is_still && self.count > 0, |log| {
                        let label = match self.held.len() {
                            0 => "Go to the end".to_owned(),
                            1 => "1 new line".to_owned(),
                            LogLines::MAX => {
                                format!("More than {} new lines", grouped(LogLines::MAX))
                            }
                            count => format!("{} new lines", grouped(count)),
                        };
                        log.child(
                            div()
                                .absolute()
                                .bottom_3()
                                .left_0()
                                .right_0()
                                .h_flex()
                                .justify_center()
                                .child(
                                    Button::new("log-end")
                                        .secondary()
                                        .small()
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .shadow_md()
                                        .icon(IconName::ArrowDown)
                                        .label(label)
                                        .min_w(rems(8.))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.go_to_end(window, cx);
                                        })),
                                ),
                        )
                    }),
            )
    }
}
