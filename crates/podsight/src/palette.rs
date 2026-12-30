//! Goes to anything by typing a part of its name.

use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, IntoElement, ParentElement, Render,
    SharedString, Styled, WeakEntity, Window, actions,
    component::{
        ActiveTheme, Icon, IconName, IndexPath, Sizable, StyledExt, WindowExt,
        command::{Command, CommandGroup, CommandItem, CommandState},
    },
    div,
    prelude::*,
    px,
};
use podsight_core::{ResourceKind, ResourceRef};

actions!(podsight, [OpenPalette]);

/// More would only be a list to scroll through. Typing more is faster.
const MOST: usize = 50;

/// Where to go.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// In the order of the tab bar.
    Tab(usize),
    Page(ResourceKind),
    Resource(ResourceRef),
    /// `None` is all of them.
    Namespace(Option<String>),
    /// In the order of the strip.
    Workspace(usize),
}

impl Place {
    /// The order of the groups and their titles.
    const GROUPS: [&'static str; 5] = [
        "Tabs",
        "Pages",
        "Resources",
        "Show only this namespace",
        "Workspaces",
    ];

    fn group(&self) -> usize {
        match self {
            Self::Tab(_) => 0,
            Self::Page(_) => 1,
            Self::Resource(_) => 2,
            Self::Namespace(_) => 3,
            Self::Workspace(_) => 4,
        }
    }

    fn icon(&self) -> IconName {
        match self {
            Self::Tab(_) | Self::Resource(_) => IconName::File,
            Self::Page(_) => IconName::ArrowRight,
            Self::Namespace(_) => IconName::Folder,
            Self::Workspace(_) => IconName::Network,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub place: Place,
    pub name: SharedString,
    /// Tells it apart from others with the same name.
    pub about: SharedString,
}

impl Choice {
    pub fn new(
        place: Place,
        name: impl Into<SharedString>,
        about: impl Into<SharedString>,
    ) -> Self {
        Self {
            place,
            name: name.into(),
            about: about.into(),
        }
    }

    /// How well it fits, with 0 as the best. Every word has to be somewhere,
    /// and at least one of them in the name, so `web shop` finds what is
    /// called web in the namespace shop.
    fn rank(&self, words: &[&str]) -> Option<usize> {
        let name = self.name.to_lowercase();
        let about = self.about.to_lowercase();
        let ranks = words.iter().map(|word| match name.find(word) {
            Some(0) if name.len() == word.len() => Some(0),
            Some(0) => Some(1),
            Some(place) if name[..place].ends_with(|it: char| !it.is_alphanumeric()) => Some(2),
            Some(_) => Some(3),
            None => about.contains(word).then_some(4),
        });
        let ranks: Option<Vec<_>> = ranks.collect();
        let best = ranks?.into_iter().min()?;
        (best < 4).then_some(best)
    }
}

/// What to show, by group: the places in `all`, the best ones first.
fn search(all: &[Choice], query: &str) -> Vec<(&'static str, Vec<usize>)> {
    let query = query.to_lowercase();
    let words: Vec<_> = query.split_whitespace().collect();
    let mut groups = Place::GROUPS.map(|_| Vec::new());
    for (index, choice) in all.iter().enumerate() {
        let rank = if words.is_empty() {
            // There can be thousands of these, and the list has them too.
            (!matches!(choice.place, Place::Resource(_))).then_some(0)
        } else {
            choice.rank(&words)
        };
        if let Some(rank) = rank {
            groups[choice.place.group()].push((rank, index));
        }
    }
    let groups = Place::GROUPS.into_iter().zip(groups);
    let groups = groups.filter(|(_, found)| !found.is_empty());
    groups
        .map(|(title, mut found)| {
            found.sort_unstable();
            found.truncate(MOST);
            (title, found.into_iter().map(|(_, index)| index).collect())
        })
        .collect()
}

pub struct Palette {
    state: Entity<CommandState>,
    /// What there was when it opened.
    all: Vec<Choice>,
    shown: Vec<(&'static str, Vec<usize>)>,
}

/// The user chose where to go.
pub struct Chosen(pub Place);

impl EventEmitter<Chosen> for Palette {}

impl Palette {
    /// Shows it in front of everything else.
    pub fn open(all: Vec<Choice>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        let state = cx.new(|cx| CommandState::new(window, cx));
        let this = cx.new(|_| Self {
            shown: search(&all, ""),
            all,
            state: state.clone(),
        });
        let palette = this.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let palette = palette.clone();
            dialog
                .w(px(560.))
                .p_0()
                .close_button(false)
                .content(move |content, _, _| content.child(palette.clone()))
        });
        state.update(cx, |state, cx| state.focus(window, cx));
        this
    }

    fn choose(&mut self, index: IndexPath, window: &mut Window, cx: &mut Context<Self>) {
        let found = self.shown.get(index.section);
        let found = found.and_then(|(_, group)| group.get(index.row));
        if let Some(found) = found {
            // This gives the focus back, so it has to come first.
            window.close_dialog(cx);
            cx.emit(Chosen(self.all[*found].place.clone()));
        }
    }

    fn item(&self, choice: &Choice) -> CommandItem {
        let Choice { place, name, about } = choice.clone();
        let label = if about.is_empty() {
            name.clone()
        } else {
            format!("{name}, {about}").into()
        };
        CommandItem::new().label(label).child(move |_, cx| {
            let muted = cx.theme().muted_foreground;
            div()
                .h_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(
                    Icon::new(place.icon())
                        .small()
                        .flex_shrink_0()
                        .text_color(muted),
                )
                .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(muted)
                        .child(about.clone()),
                )
        })
    }
}

fn updating<T: 'static>(
    this: &WeakEntity<Palette>,
    act: fn(&mut Palette, T, &mut Window, &mut Context<Palette>),
) -> impl Fn(T, &mut Window, &mut App) + 'static {
    let this = this.clone();
    move |value, window, cx| {
        this.update(cx, |this, cx| act(this, value, window, cx))
            .ok();
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let search_again = updating(&this, |this, query: String, _, cx| {
            this.shown = search(&this.all, &query);
            cx.notify();
        });
        let groups = self.shown.iter().map(|(title, found)| {
            let items = found.iter().map(|index| self.item(&self.all[*index]));
            CommandGroup::new().label(*title).items(items)
        });
        let command = Command::new(&self.state)
            .placeholder("Go to a page, a resource, a namespace…")
            .bordered(false)
            .large()
            .max_h(px(400.))
            // Ours finds words in any order, and puts the best ones first.
            .filterable(false)
            .on_query(move |query, window, cx| search_again(query.to_owned(), window, cx))
            .on_confirm(updating(&this, Self::choose))
            .empty(|_, _, cx| {
                div()
                    .p_4()
                    .text_color(cx.theme().muted_foreground)
                    .child("Nothing found. Resources are only here once you opened their page.")
            });
        div()
            .id("palette")
            // The shortcut closes it as well.
            .on_action(|_: &OpenPalette, window, cx| window.close_dialog(cx))
            .child(groups.fold(command, Command::group))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_best_ones_come_first() {
        let resource = |name: &str, namespace: &str| {
            let about = ResourceRef::new(ResourceKind::pod(), namespace, name);
            let place = Place::Resource(about);
            Choice::new(place, name.to_owned(), format!("Pod in {namespace}"))
        };
        let all = [
            resource("cobweb", "shop"),
            resource("my-web", "shop"),
            resource("web-1", "shop"),
            resource("web", "blog"),
            resource("api", "web"),
            Choice::new(Place::Page(ResourceKind::pod()), "Pods", ""),
        ];
        let found = |query: &str| {
            let groups = search(&all, query).into_iter();
            let names = groups.flat_map(|(_, found)| found);
            names.map(|index| &*all[index].name).collect::<Vec<_>>()
        };
        assert_eq!(found("web"), ["web", "web-1", "my-web", "cobweb"]);
        assert_eq!(found("Shop WEB "), ["web-1", "my-web", "cobweb"]);
        assert_eq!(found("pod"), ["Pods"], "not everything that is a pod");
        assert_eq!(found("web nothing"), [""; 0]);
        assert_eq!(found(""), ["Pods"]);
    }
}
