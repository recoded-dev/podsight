//! Links from the details of one resource to another.

use gpui_kit::{
    App, ClickEvent, Context, Div, IntoElement, ParentElement, SharedString, Styled,
    base::TestSupportExt,
    component::{
        Sizable, StyledExt,
        button::{Button, ButtonVariants},
    },
    div,
    prelude::*,
};
use podsight_core::{Link, ResourceRef};

use crate::{
    details_view::{DetailsView, Follow, Target},
    overview::fact,
    text::{LINE_HEIGHT, text},
};

/// Shows other details in the same place, or in a new tab with ⌘ or Ctrl.
pub fn link(label: impl Into<SharedString>, to: ResourceRef, cx: &Context<DetailsView>) -> Button {
    let id = format!("link-{}-{}", to.kind.name, to.name);
    let button = link_button(id.into(), label.into()).large();
    button.on_click(cx.listener(move |_, click, _, cx| {
        if let Some(follow) = followed(click, &to, cx) {
            cx.emit(follow);
        }
    }))
}

/// Needs a size and something to do.
pub fn link_button(id: SharedString, label: SharedString) -> Button {
    Button::new(id)
        .link()
        // Looks like the text around it.
        .line_height(LINE_HEIGHT)
        .min_w_0()
        .max_w_full()
        .flex_shrink(1.)
        .accessibility_label(label.clone())
        .child(div().min_w_0().truncate().child(label))
}

/// Where a click on a link goes.
pub fn followed(click: &ClickEvent, to: &ResourceRef, cx: &App) -> Option<Follow> {
    // The second click of a double-click would hit whatever is now in the same
    // place.
    (click.click_count() < 2).then(|| Follow {
        to: to.clone().into(),
        target: if click.modifiers().secondary(cx) {
            Target::BackgroundTab
        } else {
            Target::Here
        },
    })
}

impl DetailsView {
    /// Links one below the other, with the kind in front if the title doesn't
    /// say it. Those that lead nowhere are only text.
    pub(crate) fn link_fact(&self, title: &'static str, links: &[Link], cx: &Context<Self>) -> Div {
        let kinds = self.shared.kinds.read(cx);
        let links = links.iter().enumerate().map(|(place, to)| {
            let label = if title == to.kind || title == "Helm release" {
                to.name.clone()
            } else {
                format!("{} {}", to.kind, to.name)
            };
            div()
                .id(("link", place))
                .test_support()
                .aria_label(label.clone())
                .h_flex()
                .child(match kinds.find(to) {
                    Some(to) => link(label, to, cx).into_any_element(),
                    None => text("value", label).into_any_element(),
                })
        });
        fact(title, div().v_flex().children(links), cx)
    }
}
