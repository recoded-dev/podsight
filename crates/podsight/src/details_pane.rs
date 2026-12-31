use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    ParentElement, Render, Role, SharedString, Styled, Subscription, Window,
    base::TestSupportExt,
    component::{
        ActiveTheme, Disableable, IconName, Sizable, StyledExt,
        breadcrumb::{Breadcrumb, BreadcrumbItem},
        button::{Button, ButtonVariants},
        label::Label,
        menu::DropdownMenu,
    },
    div,
    prelude::*,
    rems,
};
use podsight_core::{Link, ResourceRef, WatchState};

use crate::{
    about::About,
    actions::Actions,
    details_view::{DetailsView, Follow, Page, Target},
    link::{followed, link_button},
    resource_table::part_of,
    shared::Shared,
    yaml_view::WantsEdit,
};

/// How many steps in each direction stay as they were. Every one of them keeps
/// asking the cluster for changes, so those further away are loaded again.
const KEPT: usize = 5;
/// How many earlier steps the path shows. The arrow goes back to the others.
const SHOWN: usize = 3;

/// Details of a resource, and of those that the user came from by following
/// links. Works like a tab of a browser.
pub struct DetailsPane {
    shared: Shared,
    actions: Actions,
    /// The first one was opened first.
    behind: Vec<Step>,
    current: Loaded,
    /// The last one is the next.
    ahead: Vec<Step>,
    /// A tab has its own button to close it.
    is_tab: bool,
    /// Around everything, also the arrows.
    focus: FocusHandle,
}

struct Step {
    about: About,
    /// The page to open when it is loaded again.
    page: Page,
    loaded: Option<Loaded>,
}

struct Loaded {
    view: Entity<DetailsView>,
    _subscriptions: [Subscription; 3],
}

impl Loaded {
    fn into_step(self, cx: &App) -> Step {
        let view = self.view.read(cx);
        Step {
            about: view.about().clone(),
            page: view.page(),
            loaded: Some(self),
        }
    }
}

pub enum PaneEvent {
    Close,
    /// Give it the whole page.
    OpenInTab,
    /// Edit it in a tab. There is more room, and clicking on something else in
    /// the list doesn't throw it away.
    Edit(ResourceRef),
    /// Open a tab with something else, and maybe show it.
    OpenTab {
        about: About,
        is_shown: bool,
    },
}

impl EventEmitter<PaneEvent> for DetailsPane {}

impl DetailsPane {
    pub fn new(shared: &Shared, about: About, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            current: load(shared, about, window, cx),
            shared: shared.clone(),
            actions: Actions::new(
                shared.backend.clone(),
                shared.cluster.clone(),
                shared.kinds.clone(),
            ),
            behind: Vec::new(),
            ahead: Vec::new(),
            is_tab: false,
            focus: cx.focus_handle(),
        }
    }

    /// The details on screen.
    pub fn view(&self) -> &Entity<DetailsView> {
        &self.current.view
    }

    pub fn about<'a>(&self, cx: &'a App) -> &'a About {
        self.view().read(cx).about()
    }

    pub fn state<'a>(&self, cx: &'a App) -> &'a WatchState {
        self.view().read(cx).state()
    }

    /// Whether the arrows lead anywhere.
    pub fn has_history(&self) -> bool {
        !self.behind.is_empty() || !self.ahead.is_empty()
    }

    pub fn become_tab(&mut self, cx: &mut Context<Self>) {
        self.is_tab = true;
        cx.notify();
    }

    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    pub fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(place) = self.behind.len().checked_sub(1) {
            self.go_back_to(place, window, cx);
        }
    }

    /// Whether something gets lost when this goes away.
    pub fn has_changes(&self, cx: &App) -> bool {
        self.view().read(cx).has_changes(cx)
    }

    /// Lets the user edit the resource, if this is a tab.
    pub fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_tab {
            self.view()
                .clone()
                .update(cx, |view, cx| view.edit(window, cx));
        } else {
            cx.emit(PaneEvent::Edit(self.about(cx).resource.clone()));
        }
    }

    fn go_back_to(&mut self, place: usize, window: &mut Window, cx: &mut Context<Self>) {
        if place >= self.behind.len() || self.has_changes(cx) {
            return;
        }
        let mut passed = self.behind.split_off(place);
        let step = passed.remove(0);
        let left = self.replace(step, window, cx);
        self.ahead.push(left);
        self.ahead.extend(passed.into_iter().rev());
        self.forget_far_ones();
    }

    pub fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_changes(cx) {
            return;
        }
        if let Some(step) = self.ahead.pop() {
            let left = self.replace(step, window, cx);
            self.behind.push(left);
            self.forget_far_ones();
        }
    }

    fn follow_link(&mut self, link: &Follow, window: &mut Window, cx: &mut Context<Self>) {
        let about = link.to.clone();
        match link.target {
            Target::Here => self.follow(about, window, cx),
            Target::Tab | Target::BackgroundTab => cx.emit(PaneEvent::OpenTab {
                about,
                is_shown: link.target == Target::Tab,
            }),
        }
    }

    fn follow(&mut self, about: About, window: &mut Window, cx: &mut Context<Self>) {
        if about == *self.about(cx) {
            return;
        }
        if self.has_changes(cx) {
            cx.emit(PaneEvent::OpenTab {
                about,
                is_shown: true,
            });
            return;
        }
        let step = Step {
            about,
            page: Page::Overview,
            loaded: None,
        };
        let left = self.replace(step, window, cx);
        self.behind.push(left);
        self.ahead.clear();
        self.forget_far_ones();
    }

    /// Shows a step, and returns the one that was on screen.
    fn replace(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) -> Step {
        let has_focus = self.has_focus(window, cx);
        let next = step.loaded.unwrap_or_else(|| {
            let next = load(&self.shared, step.about, window, cx);
            next.view
                .update(cx, |view, cx| view.open(step.page, window, cx));
            next
        });
        let left = std::mem::replace(&mut self.current, next).into_step(cx);
        // What had the focus is gone. But the arrow keys in the list go on
        // working for someone who only used the shortcut.
        if has_focus {
            self.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
        left
    }

    fn forget_far_ones(&mut self) {
        for steps in [&mut self.behind, &mut self.ahead] {
            for step in steps.iter_mut().rev().skip(KEPT) {
                step.loaded = None;
            }
        }
    }

    fn header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let about = self.about(cx);
        // What the user is typing stays where it is.
        let has_changes = self.has_changes(cx);
        div()
            .h_flex()
            .flex_shrink_0()
            .gap_2()
            .px_3()
            .pt_2()
            .pb_1()
            .child(
                div()
                    .h_flex()
                    .flex_shrink_0()
                    .self_start()
                    .child(
                        icon_button("go-back", IconName::ArrowLeft, "Back")
                            .disabled(self.behind.is_empty() || has_changes)
                            .on_click(cx.listener(|this, _, window, cx| this.go_back(window, cx))),
                    )
                    .child(
                        icon_button("go-forward", IconName::ArrowRight, "Forward")
                            .disabled(self.ahead.is_empty() || has_changes)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.go_forward(window, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .h_flex()
                            .items_start()
                            .gap_2()
                            .child(
                                // The end of a name is often what tells it
                                // apart, so show all of it.
                                div()
                                    .id("details-of")
                                    .role(Role::Heading)
                                    .test_support()
                                    .aria_label(about.name().to_owned())
                                    .min_w_0()
                                    .font_semibold()
                                    .child(Label::new(about.name().to_owned()).selectable(true)),
                            )
                            .children(self.helm_badge(cx)),
                    )
                    .child(self.what_and_where(cx)),
            )
            .children(self.actions_button(cx))
            .when(!self.is_tab, |header| {
                let open = icon_button("open-in-tab", IconName::Maximize, "Open in tab");
                let close = icon_button("close-details", IconName::Close, "Close details");
                header.child(
                    div()
                        .h_flex()
                        .flex_shrink_0()
                        .self_start()
                        .child(
                            open.on_click(cx.listener(|_, _, _, cx| cx.emit(PaneEvent::OpenInTab))),
                        )
                        .child(
                            close.on_click(cx.listener(|_, _, _, cx| cx.emit(PaneEvent::Close))),
                        ),
                )
            })
    }

    /// What it is and where, with links to that.
    fn what_and_where(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let about = self.about(cx);
        let ResourceRef {
            kind,
            namespace,
            name,
        } = &about.resource;
        let place = |title: &str, name: &str, to: Option<ResourceRef>| {
            let name = SharedString::from(name.to_owned());
            let id = format!("in-{title}");
            div()
                .h_flex()
                .min_w_0()
                .gap_1()
                .child(div().flex_shrink_0().child(format!("in {title}")))
                .child(match to {
                    Some(to) => link_button(id.into(), name)
                        .small()
                        .on_click(cx.listener(move |this, click, window, cx| {
                            if let Some(follow) = followed(click, &to, cx) {
                                this.follow_link(&follow, window, cx);
                            }
                        }))
                        .into_any_element(),
                    None => name.into_any_element(),
                })
        };
        let is_container = about.container.is_some();
        let what = if is_container {
            "Container".to_owned()
        } else {
            kind.name.clone()
        };
        let pod = is_container.then(|| place("pod", name, Some(about.resource.clone())));
        let namespace = kind.is_namespaced.then(|| {
            let to = self.shared.kinds.read(cx).find(&Link::namespace(namespace));
            place("namespace", namespace, to)
        });
        div()
            .id("what-and-where")
            .role(Role::Group)
            .test_support()
            .aria_label(about.what_and_where())
            .h_flex()
            // Long names go to the next line.
            .flex_wrap()
            .gap_x_1()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(what)
            .children(pod)
            .children(namespace)
    }

    /// Leads to the release that this is part of. Not in the overview, so that
    /// the logs and the YAML have it too.
    fn helm_badge(&self, cx: &Context<Self>) -> Option<Button> {
        let release = self.view().read(cx).release();
        // For a container, the link to its pod says enough.
        let release = release.filter(|_| self.about(cx).container.is_none())?;
        let button = Button::new("helm")
            .outline()
            .xsmall()
            .flex_shrink_0()
            .label("Helm")
            .accessibility_label(part_of(&release.name))
            .tooltip(part_of(&release.name));
        Some(match self.shared.kinds.read(cx).find(release) {
            Some(to) => button.on_click(cx.listener(move |this, click, window, cx| {
                if let Some(follow) = followed(click, &to, cx) {
                    this.follow_link(&follow, window, cx);
                }
            })),
            None => button.disabled(true),
        })
    }

    fn actions_button(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let about = self.about(cx);
        // A container is changed through its pod.
        let resource = about.is(&about.resource).then(|| about.resource.clone())?;
        if self.actions.of(&resource, cx).is_empty() {
            return None;
        }
        let actions = self.actions.clone();
        let button = icon_button("actions", IconName::Ellipsis, "Actions");
        let this = cx.weak_entity();
        Some(
            div()
                .flex_shrink_0()
                .self_start()
                .child(button.dropdown_menu(move |menu, _, cx| {
                    let this = this.clone();
                    let edit = move |window: &mut Window, cx: &mut App| {
                        this.update(cx, |this, cx| this.edit(window, cx)).ok();
                    };
                    actions.menu(&resource, edit, menu, cx)
                })),
        )
    }

    /// The way from the first resource to this one.
    fn path(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.behind.is_empty() {
            return None;
        }
        let hidden = self.behind.len().saturating_sub(SHOWN);
        let earlier = (hidden > 0).then(|| (hidden - 1, "…".to_owned()));
        let shown = self.behind.iter().enumerate().skip(hidden);
        let shown = shown.map(|(place, step)| (place, step.about.kind_and_name()));
        let links = earlier.into_iter().chain(shown).map(|(place, name)| {
            let item =
                BreadcrumbItem::new(name).on_click(cx.listener(move |this, _, window, cx| {
                    this.go_back_to(place, window, cx);
                }));
            item.max_w(rems(14.)).truncate()
        });
        let here = self.about(cx).kind_and_name();
        let steps = self.behind.iter().map(|step| step.about.kind_and_name());
        let label: Vec<_> = steps.chain([here.clone()]).collect();
        let here = BreadcrumbItem::new(here).max_w(rems(14.)).truncate();
        Some(
            div()
                .id("path")
                .role(Role::Group)
                .test_support()
                .aria_label(label.join(" → "))
                .flex_shrink_0()
                .px_3()
                .py_1()
                .child(Breadcrumb::new().flex_wrap().children(links).child(here)),
        )
    }
}

fn load(
    shared: &Shared,
    about: About,
    window: &mut Window,
    cx: &mut Context<DetailsPane>,
) -> Loaded {
    let view = cx.new(|cx| DetailsView::new(shared, about, window, cx));
    Loaded {
        _subscriptions: [
            cx.subscribe_in(&view, window, |this, _, link: &Follow, window, cx| {
                this.follow_link(link, window, cx);
            }),
            cx.subscribe_in(&view, window, |this, _, _: &WantsEdit, window, cx| {
                this.edit(window, cx);
            }),
            // A tab shows whether something needs attention.
            cx.observe(&view, |_, _, cx| cx.notify()),
        ],
        view,
    }
}

fn icon_button(id: &'static str, icon: IconName, name: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .icon(icon)
        .accessibility_label(name)
        .tooltip(name)
}

impl Focusable for DetailsPane {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.view().focus_handle(cx)
    }
}

impl Render for DetailsPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("details")
            .key_context(if self.view().read(cx).is_editing(cx) {
                "Details Editing"
            } else {
                "Details"
            })
            .track_focus(&self.focus)
            .v_flex()
            .size_full()
            .child(self.header(cx))
            // Below the arrows, so that they stay where they are.
            .children(self.path(cx))
            .child(div().flex_1().min_h_0().child(self.view().clone()))
    }
}
