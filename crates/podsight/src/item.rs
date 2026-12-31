//! One thing in a list, and the columns that say something about it.

use std::{cmp::Ordering, sync::Arc, time::SystemTime};

use gpui_kit::SharedString;
use podsight_core::{
    Cell, Health, Link, PodRow, ResourceKind, ResourceRef, ResourceRow, TableColumn, duration,
    quantity,
};

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Pod(Arc<PodRow>),
    Other(Arc<ResourceRow>),
}

impl Item {
    pub fn name(&self) -> &str {
        match self {
            Self::Pod(pod) => &pod.name,
            Self::Other(row) => &row.name,
        }
    }

    /// Empty if it is not in one.
    pub fn namespace(&self) -> &str {
        match self {
            Self::Pod(pod) => &pod.namespace,
            Self::Other(row) => &row.namespace,
        }
    }

    pub fn reference(&self, kind: &ResourceKind) -> ResourceRef {
        ResourceRef::new(kind.clone(), self.namespace(), self.name())
    }

    pub fn created(&self) -> Option<SystemTime> {
        match self {
            Self::Pod(pod) => pod.created,
            Self::Other(row) => row.created,
        }
    }

    pub fn age(&self, now: SystemTime) -> Option<String> {
        match self {
            Self::Pod(pod) => pod.age(now),
            Self::Other(row) => row.age(now),
        }
    }

    pub fn health(&self, now: SystemTime) -> Option<Health> {
        match self {
            Self::Pod(pod) => Some(pod.health(now)),
            Self::Other(row) => row.health(now),
        }
    }

    /// In a few words. Empty if its kind has no health.
    pub fn status(&self) -> &str {
        match self {
            Self::Pod(pod) => &pod.status,
            Self::Other(row) => row.status.as_ref().map_or("", |status| &status.text),
        }
    }

    pub fn needs_attention(&self, now: SystemTime) -> bool {
        self.health(now) == Some(Health::NeedsAttention)
    }

    pub fn pod(&self) -> Option<&Arc<PodRow>> {
        match self {
            Self::Pod(pod) => Some(pod),
            Self::Other(_) => None,
        }
    }

    /// The release of Helm that it is part of.
    pub fn release(&self) -> Option<&Link> {
        match self {
            Self::Pod(pod) => pod.release.as_ref(),
            Self::Other(row) => row.release.as_ref(),
        }
    }

    pub fn cell(&self, index: usize) -> Option<&Cell> {
        match self {
            Self::Pod(_) => None,
            Self::Other(row) => row.cells.get(index),
        }
    }
}

/// What a column shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Name,
    Namespace,
    Status,
    /// How many pods a namespace has.
    Pods,
    /// How many of those need attention.
    Problems,
    Restarts,
    Cpu,
    Memory,
    Age,
    Node,
    /// The place in [`ResourceRow::cells`].
    Cell(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListColumn {
    pub field: Field,
    pub title: SharedString,
    pub width: f32,
    pub is_right: bool,
}

impl ListColumn {
    fn new(field: Field, title: impl Into<SharedString>, width: f32) -> Self {
        let is_right = matches!(
            field,
            Field::Pods | Field::Restarts | Field::Cpu | Field::Memory | Field::Age
        );
        Self {
            field,
            title: title.into(),
            width,
            is_right,
        }
    }
}

/// The columns of a list, in the order they are shown.
pub struct Columns {
    pub all: Vec<ListColumn>,
    /// Those that are left next to the details of an item.
    pub compact: Vec<Field>,
    /// Takes the space that the others leave.
    pub fill: Field,
    /// How the list is sorted until the user chooses something else. `None`
    /// keeps the order by namespace and name.
    pub order: Option<Field>,
}

impl Columns {
    pub fn of_pods() -> Self {
        Self {
            all: vec![
                ListColumn::new(Field::Name, "Name", 180.),
                ListColumn::new(Field::Namespace, "Namespace", 120.),
                ListColumn::new(Field::Status, "Status", 160.),
                ListColumn::new(Field::Restarts, "Restarts", 90.),
                ListColumn::new(Field::Cpu, "CPU", 75.),
                ListColumn::new(Field::Memory, "Memory", 90.),
                ListColumn::new(Field::Age, "Age", 65.),
                ListColumn::new(Field::Node, "Node", 150.),
            ],
            compact: vec![Field::Name, Field::Status],
            fill: Field::Name,
            order: None,
        }
    }

    /// The server's columns, between those that every kind has. `rows` are to
    /// see how much space they need.
    pub fn of(kind: &ResourceKind, columns: &[TableColumn], rows: &[Item]) -> Self {
        let now = SystemTime::now();
        let mut cells: Vec<_> = columns
            .iter()
            .enumerate()
            .filter(|(_, column)| !column.is_extra)
            // Ours says more.
            .filter(|(_, column)| !(kind.has_health() && column.name == "Status"))
            .map(|(index, column)| {
                // Looking at a few is enough for a first guess.
                let longest = rows.iter().take(200).filter_map(|row| row.cell(index));
                let longest = longest.map(|cell| cell.text(now).chars().count()).max();
                let width = letters_width(longest.unwrap_or(0)) + 20.;
                // Next to the title is the icon for the order.
                let title = letters_width(column.name.chars().count()) + 40.;
                let width = width.max(title).clamp(70., 240.);
                let title = SharedString::from(column.name.clone());
                ListColumn {
                    is_right: column.is_number || column.is_time,
                    ..ListColumn::new(Field::Cell(index), title, width)
                }
            })
            .collect();
        let namespace = ListColumn::new(Field::Namespace, "Namespace", 120.);
        let find = |cells: &[ListColumn], title: &str| {
            let column = cells.iter().find(|column| column.title == title);
            column.map(|column| column.field)
        };
        // The name of an event says nothing. What it is about does.
        if kind.key() == "events"
            && let (Some(message), Some(reason), Some(object), Some(seen)) = (
                find(&cells, "Message"),
                find(&cells, "Reason"),
                find(&cells, "Object"),
                find(&cells, "Last Seen"),
            )
        {
            cells.sort_by_key(|column| column.field == seen);
            for column in &mut cells {
                // The message needs the space more.
                column.width = column.width.min(180.);
            }
            cells.insert(cells.len() - 1, namespace);
            return Self {
                all: cells,
                compact: vec![reason, object],
                fill: message,
                order: Some(seen),
            };
        }
        let mut all = vec![ListColumn::new(Field::Name, "Name", 180.)];
        all.extend(kind.is_namespaced.then_some(namespace));
        let mut compact = vec![Field::Name];
        if kind.has_health() {
            all.push(ListColumn::new(Field::Status, "Status", 180.));
            compact.push(Field::Status);
        }
        if *kind == ResourceKind::namespace() {
            all.extend([
                ListColumn::new(Field::Problems, "Need attention", 140.),
                ListColumn::new(Field::Pods, "Pods", 75.),
                ListColumn::new(Field::Cpu, "CPU", 75.),
                ListColumn::new(Field::Memory, "Memory", 90.),
            ]);
        }
        all.extend(cells);
        all.push(ListColumn::new(Field::Age, "Age", 65.));
        Self {
            all,
            compact,
            fill: Field::Name,
            order: None,
        }
    }

    pub fn get(&self, field: Field) -> Option<&ListColumn> {
        self.all.iter().find(|column| column.field == field)
    }
}

/// Roughly, because it is only a first guess.
fn letters_width(count: usize) -> f32 {
    f32::from(u16::try_from(count).unwrap_or(u16::MAX)) * 7.5
}

/// Compares what cells stand for, not the text in them: 9 is less than 10, and
/// 2 days are more than 3 hours.
pub fn compare_cells(a: &Cell, b: &Cell) -> Ordering {
    match (a, b) {
        // The last one was seen the shortest time ago.
        (Cell::Time(a), Cell::Time(b)) => b.cmp(a),
        (Cell::Text(a), Cell::Text(b)) => compare_texts(a, b),
        // What never happened comes last.
        (Cell::Time(_), Cell::Text(_)) => Ordering::Less,
        (Cell::Text(_), Cell::Time(_)) => Ordering::Greater,
    }
}

fn compare_texts(a: &str, b: &str) -> Ordering {
    if let (Some(a), Some(b)) = (duration(a), duration(b)) {
        return a.cmp(&b);
    }
    if let (Some(a), Some(b)) = (quantity(a), quantity(b)) {
        return a.total_cmp(&b);
    }
    // Such as `2/10`, `v1.9.0` or an address.
    let (mut a, mut b) = (parts(a), parts(b));
    loop {
        let order = match (a.next(), b.next()) {
            (None, None) => return Ordering::Equal,
            (a, b) if a.is_none() || b.is_none() => return a.is_some().cmp(&b.is_some()),
            (Some(a), Some(b)) => match (a.parse::<u64>(), b.parse::<u64>()) {
                (Ok(a), Ok(b)) => a.cmp(&b),
                _ => a.cmp(b),
            },
            _ => return Ordering::Equal,
        };
        if order.is_ne() {
            return order;
        }
    }
}

/// Splits a text into numbers and what is between them.
fn parts(mut text: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        let is_number = text.chars().next()?.is_ascii_digit();
        let end = text.find(|it: char| it.is_ascii_digit() != is_number);
        let (part, rest) = text.split_at(end.unwrap_or(text.len()));
        text = rest;
        Some(part)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_are_sorted_by_what_they_mean() {
        for sorted in [
            ["9", "10", "200"],
            ["45s", "5m12s", "2d"],
            ["500Mi", "2Gi", "10Gi"],
            ["1/3", "2/3", "2/10"],
            ["v1.9.0", "v1.10.0", "v1.10.1"],
            ["", "ClusterIP", "None"],
        ] {
            for pair in sorted.windows(2) {
                assert_eq!(compare_texts(pair[0], pair[1]), Ordering::Less, "{pair:?}");
            }
        }
    }

    #[test]
    fn events_show_what_they_are_about() {
        let column = |name: &str, is_extra| TableColumn {
            name: name.to_owned(),
            is_number: false,
            is_time: false,
            is_extra,
        };
        let columns = [
            column("Last Seen", false),
            column("Type", false),
            column("Reason", false),
            column("Object", false),
            column("Source", true),
            column("Message", false),
        ];
        let titles = |kind: &ResourceKind| {
            let columns = Columns::of(kind, &columns, &[]).all.into_iter();
            columns.map(|it| it.title.to_string()).collect::<Vec<_>>()
        };
        let events = ResourceKind::new("", "v1", "events", "Event", true);
        assert_eq!(
            titles(&events),
            [
                "Type",
                "Reason",
                "Object",
                "Message",
                "Namespace",
                "Last Seen"
            ]
        );
        let other = ResourceKind::new("example.com", "v1", "widgets", "Widget", false);
        assert_eq!(
            titles(&other),
            [
                "Name",
                "Last Seen",
                "Type",
                "Reason",
                "Object",
                "Message",
                "Age"
            ]
        );
    }
}
