use std::collections::BTreeSet;

use gpui_kit::{
    App, Context, EventEmitter, IntoElement, ParentElement, SharedString, Styled, Task, Window,
    component::{
        ActiveTheme, IndexPath, Sizable, StyledExt,
        checkbox::Checkbox,
        list::{ListDelegate, ListItem, ListState},
    },
    div,
};
use podsight_core::is_namespace_name;

/// The chosen namespaces. None at all means that everything is shown.
pub type Namespaces = BTreeSet<String>;

/// One choice in the namespace switcher.
#[derive(Clone, Debug, PartialEq)]
struct Choice {
    title: SharedString,
    /// Missing for all namespaces.
    name: Option<String>,
}

impl Choice {
    /// What is chosen after ticking or unticking this one.
    fn toggled(&self, chosen: &Namespaces) -> Namespaces {
        let mut chosen = chosen.clone();
        match &self.name {
            Some(name) => {
                if !chosen.remove(name) {
                    chosen.insert(name.clone());
                }
            }
            None => chosen.clear(),
        }
        chosen
    }

    fn is_chosen(&self, chosen: &Namespaces) -> bool {
        match &self.name {
            Some(name) => chosen.contains(name),
            None => chosen.is_empty(),
        }
    }
}

/// The user chose other namespaces.
pub struct NamespacesChosen {
    pub namespaces: Namespaces,
    /// Whether to close the switcher.
    pub is_done: bool,
}

impl EventEmitter<NamespacesChosen> for ListState<NamespaceList> {}

/// The choices in the namespace switcher. Many users are not allowed to list
/// namespaces, so a name that is typed in full can always be chosen.
pub struct NamespaceList {
    /// All names, or the ones used so far if listing them is forbidden.
    names: BTreeSet<String>,
    chosen: Namespaces,
    /// What was chosen when the switcher opened. These come first, but don't
    /// jump around while the user ticks others.
    first: Namespaces,
    query: String,
    shown: Vec<Choice>,
    cursor: Option<IndexPath>,
}

impl NamespaceList {
    pub fn new(chosen: Namespaces) -> Self {
        let mut this = Self {
            names: BTreeSet::new(),
            chosen: Namespaces::new(),
            first: Namespaces::new(),
            query: String::new(),
            shown: Vec::new(),
            cursor: None,
        };
        this.choose(chosen);
        this
    }

    pub fn names(&self) -> &BTreeSet<String> {
        &self.names
    }

    pub fn chosen(&self) -> &Namespaces {
        &self.chosen
    }

    pub fn choose(&mut self, chosen: Namespaces) {
        // Keep typed names, and chosen ones that were deleted meanwhile.
        self.names.extend(chosen.iter().cloned());
        self.chosen = chosen;
        self.search();
    }

    pub fn set_names(&mut self, names: impl IntoIterator<Item = String>) {
        self.names = names.into_iter().collect();
        self.names.extend(self.chosen.iter().cloned());
        self.search();
    }

    pub fn start_over(&mut self) {
        self.first = self.chosen.clone();
        self.query.clear();
        self.search();
    }

    fn search(&mut self) {
        let query = self.query.trim().to_lowercase();
        let first = self.first.iter().filter(|name| self.names.contains(*name));
        let others = self.names.difference(&self.first);
        let names = first.chain(others).map(|name| Choice {
            title: name.clone().into(),
            name: Some(name.clone()),
        });
        let all = Choice {
            title: "All namespaces".into(),
            name: None,
        };
        self.shown = std::iter::once(all)
            .chain(names)
            .filter(|choice| choice.title.to_lowercase().contains(&query))
            .collect();
        if !self.names.contains(&query) && is_namespace_name(&query) {
            self.shown.push(Choice {
                title: format!("Use “{query}”").into(),
                name: Some(query),
            });
        }
    }

    fn toggle(&self, row: usize, cx: &mut Context<ListState<Self>>) {
        if let Some(choice) = self.shown.get(row) {
            cx.emit(NamespacesChosen {
                namespaces: choice.toggled(&self.chosen),
                is_done: false,
            });
        }
    }
}

impl ListDelegate for NamespaceList {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.shown.len()
    }

    fn render_item(
        &mut self,
        index: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let choice = self.shown.get(index.row)?;
        let tick = Checkbox::new(("tick", index.row))
            .small()
            .accessibility_label(choice.title.clone())
            .checked(choice.is_chosen(&self.chosen))
            // Tab goes from the search field to the end of the list.
            .tab_stop(false)
            .on_click(cx.listener(move |list, _, _, cx| {
                // Or the row would hear of it too, and show only this one.
                cx.stop_propagation();
                list.delegate().toggle(index.row, cx);
            }));
        let item = ListItem::new(("namespace", index.row))
            .accessibility_label(choice.title.clone())
            .px_2()
            .text_sm()
            .rounded(cx.theme().radius)
            .child(
                div()
                    .h_flex()
                    .w_full()
                    .gap_2()
                    .child(tick)
                    .child(div().min_w_0().truncate().child(choice.title.clone())),
            );
        Some(item)
    }

    fn item_accessibility_label(&self, index: IndexPath, _: &App) -> Option<SharedString> {
        Some(self.shown.get(index.row)?.title.clone())
    }

    fn set_selected_index(
        &mut self,
        index: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.cursor = index;
    }

    /// A click on a name or Enter shows only that one. With ⌘ or Ctrl, it does
    /// the same as its checkbox.
    fn confirm(&mut self, secondary: bool, _: &mut Window, cx: &mut Context<ListState<Self>>) {
        let Some(row) = self.cursor.map(|cursor| cursor.row) else {
            return;
        };
        if secondary {
            self.toggle(row, cx);
        } else if let Some(choice) = self.shown.get(row) {
            cx.emit(NamespacesChosen {
                namespaces: choice.name.iter().cloned().collect(),
                is_done: true,
            });
        }
    }

    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        query.clone_into(&mut self.query);
        self.search();
        Task::ready(())
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        div()
            .p_2()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child("A namespace can't have this name.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn titles(list: &NamespaceList) -> Vec<&str> {
        list.shown.iter().map(|choice| &*choice.title).collect()
    }

    fn search(names: &[&str], query: &str) -> Vec<String> {
        let mut list = NamespaceList::new(set(&[]));
        list.set_names(set(names));
        query.clone_into(&mut list.query);
        list.search();
        titles(&list).into_iter().map(str::to_owned).collect()
    }

    #[test]
    fn a_name_that_is_not_listed_can_be_typed() {
        assert_eq!(
            search(&["blog", "shop"], ""),
            ["All namespaces", "blog", "shop"]
        );
        assert_eq!(search(&["blog", "shop"], "shop"), ["shop"]);
        assert_eq!(search(&["blog", "shop"], "sho"), ["shop", "Use “sho”"]);
        assert_eq!(search(&[], " Team-A "), ["Use “team-a”"]);
        assert!(search(&[], "../secrets").is_empty());
    }

    #[test]
    fn chosen_names_come_first_and_stay_in_the_list() {
        let mut list = NamespaceList::new(set(&["shop"]));
        list.set_names(set(&["blog", "test"]));
        assert_eq!(titles(&list), ["All namespaces", "blog", "shop", "test"]);

        list.start_over();
        assert_eq!(titles(&list), ["All namespaces", "shop", "blog", "test"]);
        // Nothing moves under the pointer.
        list.choose(set(&["shop", "test"]));
        assert_eq!(titles(&list), ["All namespaces", "shop", "blog", "test"]);
    }

    #[test]
    fn ticking_combines_namespaces() {
        let list = {
            let mut list = NamespaceList::new(set(&[]));
            list.set_names(set(&["blog", "shop"]));
            list
        };
        let [all, blog, shop] = &list.shown[..] else {
            panic!("{:?}", list.shown);
        };
        assert!(all.is_chosen(&set(&[])));
        assert_eq!(blog.toggled(&set(&[])), set(&["blog"]));
        assert_eq!(shop.toggled(&set(&["blog"])), set(&["blog", "shop"]));
        assert_eq!(blog.toggled(&set(&["blog", "shop"])), set(&["shop"]));
        // Without any left, it is all of them again.
        assert_eq!(shop.toggled(&set(&["shop"])), set(&[]));
        assert_eq!(all.toggled(&set(&["blog", "shop"])), set(&[]));
    }
}
