use gpui_kit::{
    App, SharedString, Task, Window,
    component::{
        IndexPath,
        searchable_list::{SearchableListDelegate, SearchableListItem},
    },
};
use podsight_core::is_namespace_name;

/// One choice in the namespace switcher. `None` means all namespaces.
#[derive(Clone, Debug, PartialEq)]
pub struct NamespaceChoice {
    title: SharedString,
    namespace: Option<String>,
}

impl NamespaceChoice {
    fn all() -> Self {
        Self {
            title: "All namespaces".into(),
            namespace: None,
        }
    }

    fn named(name: &str) -> Self {
        Self {
            title: name.to_owned().into(),
            namespace: Some(name.to_owned()),
        }
    }
}

impl SearchableListItem for NamespaceChoice {
    type Value = Option<String>;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.namespace
    }
}

/// The choices in the namespace switcher. Many users are not allowed to list
/// namespaces, so a name that is typed in full can always be chosen.
pub struct NamespaceList {
    choices: Vec<NamespaceChoice>,
    shown: Vec<NamespaceChoice>,
}

impl NamespaceList {
    pub fn new(names: &[String]) -> Self {
        let names = names.iter().map(|name| NamespaceChoice::named(name));
        let choices: Vec<_> = std::iter::once(NamespaceChoice::all())
            .chain(names)
            .collect();
        Self {
            shown: choices.clone(),
            choices,
        }
    }

    fn search(&mut self, query: &str) {
        let query = query.trim().to_lowercase();
        let matches = self.choices.iter().filter(|choice| choice.matches(&query));
        self.shown = matches.cloned().collect();
        let typed = Some(query);
        let is_listed = self.shown.iter().any(|choice| choice.namespace == typed);
        if let Some(name) = typed.filter(|name| !is_listed && is_namespace_name(name)) {
            self.shown.push(NamespaceChoice {
                title: format!("Use “{name}”").into(),
                namespace: Some(name),
            });
        }
    }
}

impl SearchableListDelegate for NamespaceList {
    type Item = NamespaceChoice;

    fn items_count(&self, section: usize) -> usize {
        if section == 0 { self.shown.len() } else { 0 }
    }

    fn item(&self, index: IndexPath) -> Option<&NamespaceChoice> {
        self.shown.get(index.row).filter(|_| index.section == 0)
    }

    fn position<V>(&self, value: &V) -> Option<IndexPath>
    where
        NamespaceChoice: SearchableListItem<Value = V>,
        V: PartialEq,
    {
        let row = self
            .shown
            .iter()
            .position(|choice| choice.value() == value)?;
        Some(IndexPath::default().row(row))
    }

    fn perform_search(&mut self, query: &str, _: &mut Window, _: &mut App) -> Task<()> {
        self.search(query);
        Task::ready(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(names: &[&str], query: &str) -> Vec<String> {
        let names: Vec<_> = names.iter().map(|name| (*name).to_owned()).collect();
        let mut list = NamespaceList::new(&names);
        list.search(query);
        list.shown
            .iter()
            .map(|choice| choice.title.to_string())
            .collect()
    }

    #[test]
    fn a_name_that_is_not_listed_can_be_typed() {
        assert_eq!(
            titles(&["blog", "shop"], ""),
            ["All namespaces", "blog", "shop"]
        );
        assert_eq!(titles(&["blog", "shop"], "shop"), ["shop"]);
        assert_eq!(titles(&["blog", "shop"], "sho"), ["shop", "Use “sho”"]);
        assert_eq!(titles(&[], " Team-A "), ["Use “team-a”"]);
        assert!(titles(&[], "../secrets").is_empty());
    }
}
