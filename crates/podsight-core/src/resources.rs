//! What a list shows about a resource of any kind.

use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use k8s_openapi::{apimachinery::pkg::apis::meta::v1::Time, serde_json::Value};

use crate::{
    Health, ResourceKind, Status, TableColumn,
    pods::{age, system_time},
    table::TableRow,
};

#[derive(Clone, Debug, PartialEq)]
pub struct ResourceRow {
    pub name: String,
    /// Empty for resources that are not in a namespace.
    pub namespace: String,
    pub created: Option<SystemTime>,
    /// Only for kinds that have a health.
    pub status: Option<Status>,
    /// What the cells are about. Shared by all rows of a list.
    pub columns: Arc<[TableColumn]>,
    pub cells: Vec<Cell>,
    /// The `uid` of what created it.
    owner: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cell {
    Text(String),
    /// The server only says how long ago it was, which is soon out of date.
    Time(SystemTime),
}

impl Cell {
    fn new(cell: &Value, column: &TableColumn, now: SystemTime) -> Self {
        let text = text(cell);
        let ago = duration(&text).filter(|_| column.is_time);
        match ago.and_then(|ago| now.checked_sub(ago)) {
            Some(time) => Self::Time(time),
            None => Self::Text(text),
        }
    }

    pub fn text(&self, now: SystemTime) -> String {
        match self {
            Self::Text(text) => text.clone(),
            Self::Time(time) => age(*time, now),
        }
    }
}

impl ResourceRow {
    pub(crate) fn new(row: &TableRow, kind: &ResourceKind) -> Self {
        let now = SystemTime::now();
        Self {
            name: row.metadata("name").unwrap_or_default().to_owned(),
            namespace: row.metadata("namespace").unwrap_or_default().to_owned(),
            created: row.metadata("creationTimestamp").and_then(time),
            status: Status::of(kind, &row.object),
            cells: row
                .cells
                .iter()
                .zip(&*row.columns)
                .map(|(cell, column)| Cell::new(cell, column, now))
                .collect(),
            columns: row.columns.clone(),
            owner: owner(&row.object).map(str::to_owned),
        }
    }

    pub fn is_made_by(&self, uid: &str) -> bool {
        self.owner.as_deref() == Some(uid)
    }

    pub fn health(&self, now: SystemTime) -> Option<Health> {
        Some(self.status.as_ref()?.health(now))
    }

    /// Short enough for a table.
    pub fn age(&self, now: SystemTime) -> Option<String> {
        Some(age(self.created?, now))
    }
}

fn owner(object: &Value) -> Option<&str> {
    let owners = object.pointer("/metadata/ownerReferences")?.as_array()?;
    let is_controller = |owner: &&Value| owner.get("controller") == Some(&Value::Bool(true));
    owners.iter().find(is_controller)?.get("uid")?.as_str()
}

pub(crate) fn time(text: &str) -> Option<SystemTime> {
    let time = k8s_openapi::serde_json::from_value::<Time>(text.into()).ok()?;
    Some(system_time(&time))
}

/// Reads how Kubernetes writes a duration, such as `45s`, `5m12s` or `2y45d`.
pub fn duration(text: &str) -> Option<Duration> {
    let mut seconds = 0_u64;
    let mut rest = text;
    while !rest.is_empty() {
        let (number, after) = rest.split_at(rest.find(|it: char| !it.is_ascii_digit())?);
        let mut letters = after.chars();
        let unit = match letters.next()? {
            's' => 1,
            'm' => 60,
            'h' => 3600,
            'd' => 24 * 3600,
            'y' => 365 * 24 * 3600,
            _ => return None,
        };
        let part = number.parse::<u64>().ok()?.checked_mul(unit)?;
        seconds = seconds.checked_add(part)?;
        rest = letters.as_str();
    }
    (!text.is_empty()).then_some(Duration::from_secs(seconds))
}

/// The server writes `<none>` where there is nothing to show.
fn text(cell: &Value) -> String {
    let text = match cell {
        Value::Null => return String::new(),
        Value::String(text) => text,
        other => return other.to_string(),
    };
    match text
        .strip_prefix('<')
        .and_then(|text| text.strip_suffix('>'))
    {
        Some(word) => {
            let mut letters = word.chars();
            let first = letters.next().map(|first| first.to_ascii_uppercase());
            first.into_iter().chain(letters).collect()
        }
        // Some cells hold several lines or end with one.
        None => text.split_whitespace().collect::<Vec<_>>().join(" "),
    }
}

#[cfg(test)]
mod tests {
    use k8s_openapi::serde_json::json;

    use super::*;
    use crate::table;

    #[test]
    fn a_row_knows_its_own_age() {
        let object = json!({ "metadata": {
            "name": "web",
            "namespace": "shop",
            "creationTimestamp": "2026-01-01T00:00:00Z",
        } });
        let row = table::row(
            &[("External-IP", "<none>".into()), ("Data", 3.into())],
            object,
        );
        let row = ResourceRow::new(&row, &ResourceKind::new("", "v1", "things", "Thing", true));
        assert_eq!((&*row.namespace, &*row.name), ("shop", "web"));
        let cells: Vec<_> = row
            .cells
            .iter()
            .map(|cell| cell.text(SystemTime::now()))
            .collect();
        assert_eq!(cells, ["None", "3"]);
        let created = row.created.expect("a time");
        let later = created + Duration::from_secs(3 * 24 * 3600);
        assert_eq!(row.age(later).as_deref(), Some("3d"));
    }

    #[test]
    fn a_moment_moves_away() {
        let column = TableColumn {
            name: "Last Seen".to_owned(),
            is_number: false,
            is_time: true,
            is_extra: false,
        };
        let now = SystemTime::now();
        let cell = Cell::new(&"5m12s".into(), &column, now);
        assert_eq!(cell.text(now), "5m");
        assert_eq!(cell.text(now + Duration::from_secs(120)), "7m");
        let never = Cell::new(&"<none>".into(), &column, now);
        assert_eq!(never.text(now), "None");
    }

    #[test]
    fn durations_have_several_units() {
        assert_eq!(duration("45s"), Some(Duration::from_secs(45)));
        assert_eq!(duration("3d4h"), Some(Duration::from_secs(76 * 3600)));
        for text in ["", "5", "m", "5Mi", "None"] {
            assert_eq!(duration(text), None, "{text}");
        }
    }

    #[test]
    fn cells_are_one_line_of_text() {
        assert_eq!(text(&Value::Null), "");
        assert_eq!(text(&"<unset>".into()), "Unset");
        assert_eq!(text(&"a\nb ".into()), "a b");
        assert_eq!(text(&true.into()), "true");
    }
}
