use std::{cmp::Reverse, collections::BTreeSet, rc::Rc, sync::Arc};

use gpui_kit::{
    App, AppContext, ClickEvent, Context, Entity, FocusHandle, Focusable, IntoElement,
    ParentElement, Pixels, Render, Role, SharedString, Size, Styled, Subscription, Task, Window,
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
    Backend, Cluster, Container, ContainerRole, ContainerState, LogChoice, LogLines, LogNews,
    LogSource, LogState, LogStream, PodDetails, PodFilter, WatchState, WatchedList,
};

use crate::{cluster_view::ClearLogs, text::read_only_editor};

/// How far from the end, in pixels, still counts as the end. Rounding can cause
/// a small difference.
const END: f64 = 2.;

/// How many pods to read at the same time. Each container takes a connection,
/// and nobody can follow what hundreds of them write.
const MOST_PODS: usize = 20;

/// What the containers of a pod write, or those of all pods of a workload.
/// Follows the end, but keeps still while the user reads something above it,
/// selects text or searches.
pub struct LogView {
    backend: Rc<Backend>,
    cluster: Cluster,
    /// Shows nothing else, for a tab about one container.
    only: Option<String>,
    /// Set for a workload. Then each line says which pod wrote it.
    workload: Option<Workload>,
    /// Missing until they are loaded.
    pods: Option<Vec<Arc<PodDetails>>>,
    /// What is on screen.
    choice: Option<LogChoice>,
    stream: Option<Following>,
    state: LogState,
    editor: Entity<EditorState>,
    /// The number of lines in the editor.
    count: usize,
    /// Lines that arrived while the text had to keep still.
    held: LogLines,
    is_at_end: bool,
    /// The user removed the lines before the ones on screen.
    is_cleared: bool,
    scroll: f64,
    size: Size<Pixels>,
    focus: FocusHandle,
    _scrolled: Subscription,
}

struct Workload {
    filter: PodFilter,
    /// Whether the pods are up to date.
    state: WatchState,
    /// How many pods there are, also those that are not read.
    count: usize,
    _watching: Task<()>,
}

struct Following {
    stream: Rc<LogStream>,
    _receiving: Task<()>,
}

impl LogView {
    pub fn new(
        backend: &Rc<Backend>,
        cluster: &Cluster,
        only: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| read_only_editor(window, cx));
        Self {
            backend: backend.clone(),
            cluster: cluster.clone(),
            only,
            workload: None,
            pods: None,
            choice: None,
            stream: None,
            state: LogState::Loading,
            count: 0,
            held: LogLines::default(),
            is_at_end: true,
            is_cleared: false,
            focus: cx.focus_handle(),
            scroll: 0.,
            size: Size::default(),
            _scrolled: cx.observe_in(&editor, window, Self::follow_scrolling),
            editor,
        }
    }

    /// Reads all pods of a workload together, also those that it makes later.
    pub fn read_workload(
        &mut self,
        filter: &PodFilter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .workload
            .as_ref()
            .is_some_and(|it| it.filter == *filter)
        {
            return;
        }
        let mut watch = self.backend.watch_details_of(&self.cluster, filter);
        self.workload = Some(Workload {
            filter: filter.clone(),
            state: WatchState::Loading,
            count: 0,
            _watching: cx.spawn_in(window, async move |this, cx| {
                while let Some(list) = watch.next().await {
                    let update = this.update_in(cx, |this, window, cx| {
                        this.receive_pods(list, window, cx);
                    });
                    if update.is_err() {
                        return;
                    }
                }
            }),
        });
        cx.notify();
    }

    fn receive_pods(
        &mut self,
        list: WatchedList<PodDetails>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workload) = &mut self.workload else {
            return;
        };
        let is_live = list.state == WatchState::Live;
        let was_live = std::mem::replace(&mut workload.state, list.state) == WatchState::Live;
        // Until it is live, the list can be empty while there are pods.
        if is_live {
            workload.count = list.items.len();
            let known = self.pods.as_deref().unwrap_or_default();
            let pods = pods_to_read(list.items, known);
            self.set_pods(pods, window, cx);
            if !was_live {
                self.resume();
            }
        }
        cx.notify();
    }

    /// Call this with everything new about the pod, or about all of them.
    pub fn set_pods(
        &mut self,
        pods: Vec<Arc<PodDetails>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let names = names(&pods);
        let first = pods.first().and_then(|pod| match &self.only {
            Some(name) => pod.container(name),
            None => pod.container_to_read(),
        });
        let first = first.map(|container| container.name.clone());
        self.pods = Some(pods);
        match &mut self.choice {
            // A container for debugging can be added while the pod runs.
            Some(choice) if choice.containers.len() > 1 && names.len() > 1 => {
                choice.containers = names;
            }
            Some(_) => {}
            None => {
                if let Some(first) = first {
                    let choice = LogChoice {
                        containers: vec![first],
                        is_previous: false,
                    };
                    self.show(choice, window, cx);
                }
            }
        }
        if let Some(following) = &self.stream {
            following.stream.set_sources(self.sources());
            let pods = self.pods.iter().flatten();
            for (pod, container) in pods.flat_map(|pod| {
                let containers = pod.containers.iter();
                containers.map(move |container| (&pod.row.name, container))
            }) {
                if container.state == ContainerState::Running {
                    following.stream.container_runs(pod, &container.name);
                }
            }
        }
        cx.notify();
    }

    /// The chosen containers of all pods.
    fn sources(&self) -> Vec<LogSource> {
        let pods = self.pods.iter().flatten().map(|pod| &**pod);
        let containers = self.choice.as_ref().map(|choice| &*choice.containers);
        LogSource::of(
            pods,
            containers.unwrap_or_default(),
            self.workload.is_some(),
        )
    }

    /// Asks for the logs again, because the connection may be dead.
    pub fn resume(&self) {
        if let Some(following) = &self.stream {
            following.stream.resume();
        }
    }

    pub fn show(&mut self, choice: LogChoice, window: &mut Window, cx: &mut Context<Self>) {
        let pod = self.pods.as_ref().and_then(|pods| pods.first());
        let Some(namespace) = pod.map(|pod| pod.row.namespace.clone()) else {
            return;
        };
        let is_previous = choice.is_previous;
        self.choice = Some(choice);
        let stream = Rc::new(self.backend.follow_logs(
            &self.cluster,
            &namespace,
            self.sources(),
            is_previous,
        ));
        self.state = LogState::Loading;
        self.count = 0;
        self.held = LogLines::default();
        self.is_at_end = true;
        self.is_cleared = false;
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
        if self.is_at_end && !self.is_in_use(cx) {
            self.add_held(window, cx);
        }
        cx.notify();
    }

    /// New lines would move what the user looks at.
    fn is_in_use(&self, cx: &App) -> bool {
        let editor = self.editor.read(cx);
        !editor.selected_range().is_empty() || editor.search_session().open
    }

    pub fn search(&mut self, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |editor, cx| editor.open_search(false, cx));
    }

    /// Removes the lines from the screen. They stay in the cluster.
    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.count = 0;
        self.held = LogLines::default();
        self.is_at_end = true;
        self.is_cleared = true;
        self.editor.update(cx, |editor, cx| {
            editor.close_search(cx);
            editor.set_value("", window, cx);
        });
        // The editor disappears, and shortcuts need something with the focus.
        if self.focus.contains_focused(window, cx) {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    fn show_earlier(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(choice) = self.choice.clone() {
            self.show(choice, window, cx);
        }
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
            // Removing all lines scrolls too, before the new height is known.
            self.is_at_end =
                self.count == 0 || editor.content_height_f64() + scroll <= height + END;
            cx.notify();
        }
        if self.is_at_end && !self.held.is_empty() && !self.is_in_use(cx) {
            // The editor is still busy with the change.
            cx.defer_in(window, Self::add_held);
        }
    }

    fn toolbar(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let is_offered = |name: &str| self.only.as_ref().is_none_or(|only| only == name);
        let mut offered = BTreeSet::new();
        let containers = self.containers();
        let containers: Vec<_> = containers
            // Most pods of a workload have the same ones.
            .filter(|container| is_offered(&container.name) && offered.insert(&container.name))
            .map(|container| {
                let name = SharedString::from(container.name.clone());
                let title = match container.role {
                    ContainerRole::Main => name.clone(),
                    ContainerRole::Init => format!("{name} (init)").into(),
                    ContainerRole::Sidecar => format!("{name} (sidecar)").into(),
                };
                (name, title)
            })
            .collect();
        let choice = self.choice.clone()?;
        let shows_several = self.shows_several();
        // Kubernetes only has an earlier run after the container started again.
        let has_previous = choice.is_previous
            || self
                .containers()
                .any(|it| choice.containers.contains(&it.name) && it.restarts > 0);
        let lines = match self.count {
            1 => "1 line".to_owned(),
            count => format!("{} lines", grouped(count)),
        };
        let status = match &self.state {
            LogState::Loading => "Loading…".to_owned(),
            LogState::Ended if self.count > 0 && !choice.is_previous => {
                let who = if shows_several {
                    "All containers"
                } else {
                    "The container"
                };
                format!("{who} stopped. {lines}")
            }
            _ if self.count > 0 || self.is_cleared => lines,
            _ => String::new(),
        };
        let read = self.pods.as_ref().map_or(0, Vec::len);
        let status = match &self.workload {
            Some(workload) if workload.count > read => {
                format!("Only {read} of {} pods. {status}", workload.count)
            }
            _ => status,
        };
        if containers.len() < 2 && !has_previous && status.is_empty() {
            return None;
        }
        let current = match choice.containers.as_slice() {
            [container] => format!("Container: {container}"),
            _ => "All containers".to_owned(),
        };
        let chosen = choice.containers.clone();
        let this = cx.weak_entity();
        let choose = move |choice: LogChoice| {
            let this = this.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                let choice = choice.clone();
                this.update(cx, |this, cx| this.show(choice, window, cx))
                    .ok();
            }
        };
        let choose_run = choose.clone();
        let toolbar = div()
            .h_flex()
            .flex_shrink_0()
            .flex_wrap()
            .gap_2()
            .px_3()
            .py_2()
            .text_sm()
            .when(containers.len() > 1, |toolbar| {
                toolbar.child(
                    Button::new("log-container")
                        .outline()
                        .small()
                        .label(current)
                        .dropdown_caret(true)
                        .dropdown_menu(move |menu, _, _| {
                            let item = |title: SharedString, containers: Vec<String>| {
                                PopupMenuItem::new(title)
                                    .checked(containers == chosen)
                                    .on_click(choose(LogChoice {
                                        containers,
                                        is_previous: false,
                                    }))
                            };
                            let all = containers.iter().map(|(name, _)| name.to_string());
                            let menu = menu
                                .item(item("All containers".into(), all.collect()))
                                .separator();
                            containers.iter().fold(menu, |menu, (name, title)| {
                                menu.item(item(title.clone(), vec![name.to_string()]))
                            })
                        }),
                )
            })
            .when(has_previous, |toolbar| {
                let name = |is_previous| {
                    if is_previous {
                        "Before the last restart"
                    } else {
                        "Since the last restart"
                    }
                };
                toolbar.child(
                    Button::new("log-run")
                        .outline()
                        .small()
                        .label(name(choice.is_previous))
                        .dropdown_caret(true)
                        .dropdown_menu(move |menu, _, _| {
                            [false, true].into_iter().fold(menu, |menu, is_previous| {
                                let containers = choice.containers.clone();
                                let item = PopupMenuItem::new(name(is_previous))
                                    .checked(is_previous == choice.is_previous)
                                    .on_click(choose_run(LogChoice {
                                        containers,
                                        is_previous,
                                    }));
                                menu.item(item)
                            })
                        }),
                )
            })
            .when(self.count > 0, |toolbar| {
                toolbar
                    .child(
                        Button::new("log-search")
                            .ghost()
                            .small()
                            .icon(IconName::Search)
                            .accessibility_label("Search in these logs")
                            .tooltip("Search in these logs")
                            .on_click(cx.listener(|this, _, _, cx| this.search(cx))),
                    )
                    .child(
                        Button::new("log-clear")
                            .ghost()
                            .small()
                            .label("Clear")
                            .tooltip_with_action("Clear these logs", &ClearLogs, None)
                            .on_click(cx.listener(|this, _, window, cx| this.clear(window, cx))),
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

    fn containers(&self) -> impl Iterator<Item = &Container> {
        self.pods.iter().flatten().flat_map(|pod| &pod.containers)
    }

    /// Whether more than one container writes these logs.
    fn shows_several(&self) -> bool {
        let choice = self.choice.as_ref();
        self.workload.is_some() || choice.is_some_and(|choice| choice.containers.len() > 1)
    }

    /// Says why nothing new arrives.
    fn problem(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let workload = self.workload.as_ref().map(|workload| &workload.state);
        let message = match (&self.state, workload) {
            (LogState::Reconnecting { message } | LogState::Stopped { message }, _)
            | (
                _,
                Some(
                    WatchState::Reconnecting { message }
                    | WatchState::Stopped { message }
                    | WatchState::Incomplete { message },
                ),
            ) => message,
            _ => return None,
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
        if self.workload.is_some() && self.pods.as_ref().is_some_and(Vec::is_empty) {
            return Some("There are no pods now, so nothing writes logs.".into());
        }
        let shows_several = self.shows_several();
        Some(match &self.state {
            LogState::Live if self.is_cleared => "Cleared. New lines appear here.".into(),
            _ if self.is_cleared => "Cleared.".into(),
            LogState::Live if shows_several => {
                "The containers have not written anything yet.".into()
            }
            LogState::Live => "The container has not written anything yet.".into(),
            LogState::Ended if shows_several => {
                "The containers stopped without writing anything.".into()
            }
            LogState::Ended => "The container stopped without writing anything.".into(),
            LogState::NoLogs { message } => {
                let is_previous = self.choice.as_ref().is_some_and(|it| it.is_previous);
                let title = if is_previous {
                    "Kubernetes no longer has these logs."
                } else {
                    "There are no logs yet."
                };
                format!("{title} Kubernetes says: {message}").into()
            }
            LogState::Loading | LogState::Reconnecting { .. } | LogState::Stopped { .. } => {
                return None;
            }
        })
    }
}

/// Those of all containers, each once.
fn names(pods: &[Arc<PodDetails>]) -> Vec<String> {
    let mut names = Vec::new();
    for container in pods.iter().flat_map(|pod| &pod.containers) {
        if !names.contains(&container.name) {
            names.push(container.name.clone());
        }
    }
    names
}

/// Keeps reading the same pods if there are too many, and prefers new ones for
/// the free places.
fn pods_to_read(mut pods: Vec<Arc<PodDetails>>, known: &[Arc<PodDetails>]) -> Vec<Arc<PodDetails>> {
    if pods.len() > MOST_PODS {
        let known: BTreeSet<_> = known.iter().map(|pod| &pod.uid).collect();
        pods.sort_by_key(|pod| (!known.contains(&pod.uid), Reverse(pod.row.created)));
        pods.truncate(MOST_PODS);
        pods.sort_by(|a, b| a.row.name.cmp(&b.row.name));
    }
    pods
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
            .id("logs")
            .track_focus(&self.focus)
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
                                .v_flex()
                                .items_start()
                                .gap_2()
                                .text_color(cx.theme().muted_foreground)
                                .child(nothing)
                                .when(self.is_cleared, |page| {
                                    page.child(
                                        Button::new("log-earlier")
                                            .outline()
                                            .small()
                                            .label("Show earlier lines")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.show_earlier(window, cx);
                                            })),
                                    )
                                }),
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
