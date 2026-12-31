//! What PodSight remembers about how it looks.
//!
//! The file has kinds of resources and columns in it, but never the name or
//! address of a cluster, a namespace, or what is in them.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
};

use k8s_openapi::serde_json::{self, Map, Value, json};

/// How the list of one kind looks. Columns go by their title, because the
/// server can add others in between.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ListSettings {
    pub hidden: BTreeSet<String>,
    /// Only of columns that the user made wider or narrower.
    pub widths: BTreeMap<String, f32>,
    /// The column that the list is sorted by, and whether that is descending.
    pub sort: Option<(String, bool)>,
    pub group_by: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Appearance {
    /// Like the rest of the system, also when that changes.
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    /// The one in the file. It isn't written there for the system.
    fn key(self) -> Option<&'static str> {
        match self {
            Self::System => None,
            Self::Light => Some("light"),
            Self::Dark => Some("dark"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub appearance: Appearance,
    /// By [`crate::ResourceKind::key`].
    pub lists: BTreeMap<String, ListSettings>,
}

impl Settings {
    /// There is no file until the user changes something.
    pub fn load(file: &Path) -> io::Result<Self> {
        match fs::read_to_string(file) {
            Ok(text) => Ok(Self::parse(&text)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    /// Also makes the folder. The old file stays complete until the new one is.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        let new = file.with_extension("new");
        fs::write(&new, self.to_text())?;
        fs::rename(&new, file)
    }

    /// Leaves out what it doesn't understand. Someone may have edited it, or
    /// a newer version wrote it.
    fn parse(text: &str) -> serde_json::Result<Self> {
        let file: Value = serde_json::from_str(text)?;
        let lists = file["lists"].as_object().into_iter().flatten();
        let lists = lists.map(|(kind, list)| (kind.clone(), ListSettings::read(list)));
        let appearance = file["appearance"].as_str();
        let appearance = Appearance::ALL
            .into_iter()
            .find(|it| appearance.is_some() && it.key() == appearance);
        Ok(Self {
            appearance: appearance.unwrap_or_default(),
            lists: lists.collect(),
        })
    }

    fn to_text(&self) -> String {
        let lists = self.lists.iter();
        let lists: Map<_, _> = lists
            .filter(|(_, list)| **list != ListSettings::default())
            .map(|(kind, list)| (kind.clone(), list.write()))
            .collect();
        let mut file = json!({ "lists": lists });
        if let Some(appearance) = self.appearance.key() {
            file["appearance"] = json!(appearance);
        }
        format!("{file:#}\n")
    }
}

impl ListSettings {
    fn read(list: &Value) -> Self {
        let text = |value: &Value| value.as_str().map(str::to_owned);
        let hidden = list["hidden"].as_array().into_iter().flatten();
        let widths = list["widths"].as_object().into_iter().flatten();
        let widths = widths.filter_map(|(column, width)| {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "it is a few hundred pixels"
            )]
            let width = width.as_f64()? as f32;
            // A column that is a lot wider would push the others out of sight.
            (20. ..=4000.)
                .contains(&width)
                .then(|| (column.clone(), width))
        });
        let is_descending = list["sort"]["descending"].as_bool().unwrap_or(false);
        Self {
            hidden: hidden.filter_map(text).collect(),
            widths: widths.collect(),
            sort: text(&list["sort"]["column"]).map(|column| (column, is_descending)),
            group_by: text(&list["groupBy"]),
        }
    }

    fn write(&self) -> Value {
        let mut list = Map::new();
        if !self.hidden.is_empty() {
            list.insert("hidden".to_owned(), json!(self.hidden));
        }
        if !self.widths.is_empty() {
            let widths = self.widths.iter();
            let widths: BTreeMap<_, _> =
                widths.map(|(name, width)| (name, width.round())).collect();
            list.insert("widths".to_owned(), json!(widths));
        }
        if let Some((column, is_descending)) = &self.sort {
            let sort = json!({ "column": column, "descending": is_descending });
            list.insert("sort".to_owned(), sort);
        }
        if let Some(name) = &self.group_by {
            list.insert("groupBy".to_owned(), json!(name));
        }
        list.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some() -> Settings {
        let list = ListSettings {
            hidden: BTreeSet::from(["Node".to_owned()]),
            widths: BTreeMap::from([("Status".to_owned(), 240.)]),
            sort: Some(("CPU".to_owned(), true)),
            group_by: Some("Namespace".to_owned()),
        };
        Settings {
            appearance: Appearance::Dark,
            lists: BTreeMap::from([("pods".to_owned(), list)]),
        }
    }

    #[test]
    fn what_is_written_can_be_read() {
        let mut settings = some();
        let text = settings.to_text();
        assert_eq!(Settings::parse(&text).expect("valid"), settings);
        // Nothing to remember.
        let nothing = ListSettings::default();
        settings.lists.insert("secrets".to_owned(), nothing);
        assert_eq!(settings.to_text(), text);
    }

    #[test]
    fn a_strange_file_is_no_problem() {
        let text = r#"{ "new": 1, "appearance": "pink", "lists": { "pods": {
            "hidden": ["Node", 5], "widths": { "Name": -3, "Status": 1e99, "Age": 80 },
            "sort": "CPU", "groupBy": null
        } } }"#;
        let settings = Settings::parse(text).expect("it is JSON");
        assert_eq!(settings.appearance, Appearance::System);
        let pods = &settings.lists["pods"];
        assert_eq!(pods.hidden.len(), 1);
        assert_eq!(pods.widths, BTreeMap::from([("Age".to_owned(), 80.)]));
        assert_eq!((&pods.sort, &pods.group_by), (&None, &None));
        assert_eq!(Settings::parse("[]").expect("JSON"), Settings::default());
        assert!(Settings::parse("lists: pods").is_err());
    }

    #[test]
    fn a_file_is_only_made_when_there_is_something_to_save() {
        let folder = std::env::temp_dir().join(format!("podsight-test-{}", std::process::id()));
        let file = folder.join("deeper/settings.json");
        assert_eq!(Settings::load(&file).expect("nothing"), Settings::default());
        assert!(!folder.exists());
        for settings in [some(), Settings::default(), some()] {
            settings.save(&file).expect("saved");
            assert_eq!(Settings::load(&file).expect("loaded"), settings);
        }
        fs::remove_dir_all(&folder).expect("removed");
    }
}
