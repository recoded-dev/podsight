use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::SystemTime,
};

use gpui_kit::{
    App, ClickEvent, Context, Div, EventEmitter, InteractiveElement, IntoElement, ParentElement,
    Pixels, Rems, SharedString, Stateful, StatefulInteractiveElement, Styled, Window,
    base::SelectionKey,
    component::{
        ActiveTheme, Sizable, StyledExt,
        menu::PopupMenu,
        table::{Column, ColumnSort, TableDelegate, TableState},
        tag::Tag,
        tooltip::Tooltip,
    },
    div,
    prelude::*,
    px, rems,
};
use podsight_core::{
    Health, ListSettings, PodRow, PodUsage, ResourceKind, ResourceRef, TableColumn, Totals, Usage,
};

use crate::{
    actions::Actions,
    amount,
    item::{Columns, Field, Item, ListColumn, compare_cells},
    status::{STATUS_GAP, STATUS_ICON, status_label},
};

/// The space for the badge of Helm next to a name.
const BADGE: Rems = Rems(3.);

/// The table's own icon that shows the order, with the space around it.
const SORT_ICON: Rems = Rems(1.);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grouping {
    Health,
    Namespace,
    Node,
    None,
}

impl Grouping {
    const ALL: [Self; 4] = [Self::Health, Self::Namespace, Self::Node, Self::None];

    pub fn name(self) -> &'static str {
        match self {
            Self::Health => "Health",
            Self::Namespace => "Namespace",
            Self::Node => "Node",
            Self::None => "None",
        }
    }

    /// The group an item belongs to. Groups are sorted by the first value, so
    /// problems and pods without a node come before everything else.
    fn group(self, shown: &Shown, now: SystemTime) -> (bool, &str) {
        let item = &shown.item;
        match self {
            Self::Health if shown.needs_attention(now) => (false, "Needs attention"),
            Self::Health => (true, "Healthy"),
            Self::Namespace => (true, item.namespace()),
            Self::Node => match item.pod().and_then(|pod| pod.node.as_deref()) {
                Some(node) => (true, node),
                None => (false, "No node yet"),
            },
            Self::None => (true, ""),
        }
    }
}

/// A column to sort by, and the direction.
type Sort = (Field, ColumnSort);

/// A click on a column sorts by it, the next one turns the order around, and
/// the third brings back the usual order.
fn next_sort(current: Option<Sort>, field: Field, first: ColumnSort) -> Option<Sort> {
    match current {
        Some((sorted, direction)) if sorted == field => {
            let other = match first {
                ColumnSort::Ascending => ColumnSort::Descending,
                _ => ColumnSort::Ascending,
            };
            (direction == first).then_some((field, other))
        }
        _ => Some((field, first)),
    }
}

/// Compares what a column stands for, so not the text in it: 9 restarts are
/// fewer than 10, and 2 days are more than 3 hours.
fn compare(a: &Shown, b: &Shown, (field, direction): Sort) -> Ordering {
    let usage = |of: fn(Usage) -> f64| {
        // Pods that are not measured count as less than nothing.
        let of = |shown: &Shown| shown.usage.map_or(-1., of);
        of(a).total_cmp(&of(b))
    };
    let count = |of: fn(Totals) -> usize| a.totals.map(of).cmp(&b.totals.map(of));
    let (pods, problems) = (|it: Totals| it.pods, |it: Totals| it.needs_attention);
    let counts = (count(pods), count(problems));
    let (a, b) = (&a.item, &b.item);
    let (pod_a, pod_b) = (a.pod(), b.pod());
    let ascending = match field {
        Field::Name => a.name().cmp(b.name()),
        Field::Namespace => a.namespace().cmp(b.namespace()),
        Field::Status => a.status().cmp(b.status()),
        Field::Pods => counts.0,
        Field::Problems => counts.1,
        Field::Restarts => pod_a
            .map(|pod| pod.restarts)
            .cmp(&pod_b.map(|pod| pod.restarts)),
        Field::Cpu => usage(|usage| usage.cpu),
        Field::Memory => usage(|usage| usage.memory),
        // The youngest one was created last.
        Field::Age => b.created().cmp(&a.created()),
        Field::Node => pod_a.map(|pod| &pod.node).cmp(&pod_b.map(|pod| &pod.node)),
        Field::Cell(index) => match (a.cell(index), b.cell(index)) {
            (Some(a), Some(b)) => compare_cells(a, b),
            (a, b) => a.is_some().cmp(&b.is_some()),
        },
    };
    match direction {
        ColumnSort::Descending => ascending.reverse(),
        _ => ascending,
    }
}

/// gpui-kit's table has no groups, so a heading is a row of its own.
#[derive(Debug, PartialEq)]
enum Row {
    Heading { title: SharedString, count: usize },
    Item(Shown),
}

#[derive(Clone, Debug, PartialEq)]
struct Shown {
    item: Item,
    /// Missing if the cluster doesn't measure it, or not yet.
    usage: Option<Usage>,
    /// Only for a namespace, once its pods are known.
    totals: Option<Totals>,
}

impl Shown {
    /// A namespace does if one of its pods does.
    fn needs_attention(&self, now: SystemTime) -> bool {
        self.item.needs_attention(now) || self.totals.is_some_and(|it| it.needs_attention > 0)
    }
}

/// What each pod uses, by namespace and then by name.
type Usages = HashMap<String, HashMap<String, Usage>>;

/// What the user wants to see, and in which order.
struct Arrangement<'a> {
    grouping: Grouping,
    sort: Option<Sort>,
    filter: &'a str,
    /// Looks for the filter in every cell, not only in the name.
    filters_cells: bool,
    now: SystemTime,
}

/// Filters items by name and puts them in groups. The order only counts within
/// a group, so problems stay on top. Equal items keep the order they had.
fn arrange(
    items: &[Item],
    usages: &Usages,
    totals: Option<&HashMap<String, Totals>>,
    arrangement: &Arrangement,
) -> Vec<Row> {
    let Arrangement { grouping, now, .. } = *arrangement;
    let filter = arrangement.filter.trim().to_lowercase();
    let matches = |item: &Item| {
        // Kubernetes only allows lowercase names.
        item.name().contains(&filter)
            || arrangement.filters_cells
                && (0..)
                    .map_while(|index| item.cell(index))
                    .any(|cell| cell.text(now).to_lowercase().contains(&filter))
    };
    let mut shown: Vec<_> = items
        .iter()
        .filter(|item| matches(item))
        .map(|item| {
            // One that is left out has no pods.
            let totals = totals.map(|all| all.get(item.name()).copied().unwrap_or_default());
            let usage = usages
                .get(item.namespace())
                .and_then(|usages| usages.get(item.name()));
            Shown {
                item: item.clone(),
                usage: usage.copied().or(totals.and_then(|totals| totals.usage)),
                totals,
            }
        })
        .collect();
    if let Some(sort) = arrangement.sort {
        shown.sort_by(|a, b| compare(a, b, sort));
    }
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for shown in &shown {
        let group = groups.entry(grouping.group(shown, now)).or_default();
        group.push(Row::Item(shown.clone()));
    }
    let mut rows = Vec::with_capacity(items.len() + groups.len());
    for ((_, title), group) in groups {
        if grouping != Grouping::None {
            rows.push(Row::Heading {
                title: SharedString::from(title.to_owned()),
                count: group.len(),
            });
        }
        rows.extend(group);
    }
    rows
}

/// The user sorted the table, so it needs a [`TableState::refresh`].
pub struct Sorted;

impl EventEmitter<Sorted> for TableState<ResourceTable> {}

/// The user clicked an item.
#[derive(Clone)]
pub struct Clicked {
    pub item: Item,
    /// With ⌘ on macOS, or Ctrl elsewhere. As in a browser, the list stays in
    /// front.
    pub in_tab: bool,
}

impl EventEmitter<Clicked> for TableState<ResourceTable> {}

/// The user chose to edit an item in its menu.
pub struct EditRow(pub ResourceRef);

impl EventEmitter<EditRow> for TableState<ResourceTable> {}

/// The rows and columns of a list.
pub struct ResourceTable {
    /// For the menu of a row.
    pub actions: Option<Actions>,
    kind: ResourceKind,
    items: Vec<Item>,
    columns: Columns,
    /// What the server said about the columns, to see when that changes.
    described: Arc<[TableColumn]>,
    usages: Usages,
    /// What is in each namespace, if the list is about those.
    totals: Option<HashMap<String, Totals>>,
    /// Why the pods in them are not known, if there is a reason.
    pub pods_problem: Option<SharedString>,
    /// Why there is no usage, if there is a reason.
    pub usage_problem: Option<SharedString>,
    /// The items as shown: filtered, and grouped under headings.
    rows: Vec<Row>,
    /// What the user chose, also before.
    settings: ListSettings,
    /// The one in the settings, if the list has that column.
    sort: Option<Sort>,
    /// In one namespace, a heading would only repeat its name.
    pub has_many_namespaces: bool,
    filter: SharedString,
    /// The moment that ages and health are shown for.
    now: SystemTime,
    pub is_loading: bool,
    pub empty_message: SharedString,
    /// The width of every column that is shown. Until this is set, one column
    /// fills the space that the others leave.
    held: Option<Vec<Pixels>>,
    /// Only shows what matters most, next to the details of an item.
    pub is_compact: bool,
}

impl ResourceTable {
    pub fn new(kind: ResourceKind, settings: ListSettings) -> Self {
        let mut this = Self {
            actions: None,
            items: Vec::new(),
            columns: if kind == ResourceKind::pod() {
                Columns::of_pods()
            } else {
                Columns::of(&kind, &[], &[])
            },
            described: Arc::default(),
            kind,
            usages: Usages::new(),
            totals: None,
            pods_problem: None,
            usage_problem: None,
            rows: Vec::new(),
            settings,
            sort: None,
            has_many_namespaces: true,
            filter: SharedString::default(),
            now: SystemTime::now(),
            is_loading: true,
            empty_message: SharedString::default(),
            held: None,
            is_compact: false,
        };
        this.sort = this.remembered_sort();
        this
    }

    pub fn settings(&self) -> &ListSettings {
        &self.settings
    }

    fn remembered_sort(&self) -> Option<Sort> {
        let (title, is_descending) = self.settings.sort.as_ref()?;
        let mut columns = self.columns.all.iter();
        let column = columns.find(|column| *column.title == **title)?;
        let direction = if *is_descending {
            ColumnSort::Descending
        } else {
            ColumnSort::Ascending
        };
        Some((column.field, direction))
    }

    // Call [`TableState::refresh`] after each of these setters.

    pub fn set_items(&mut self, items: Vec<Item>) {
        // An empty list says nothing about its columns, so the last ones stay.
        if let Some(Item::Other(row)) = items.first()
            && row.columns != self.described
        {
            self.described = row.columns.clone();
            self.columns = Columns::of(&self.kind, &row.columns, &items);
            self.held = None;
            self.sort = self.remembered_sort();
        }
        self.items = items;
        self.arrange();
    }

    pub fn set_usage(&mut self, usages: &[Arc<PodUsage>]) {
        self.usages.clear();
        for pod in usages {
            if let Some(total) = pod.total() {
                let namespace = self.usages.entry(pod.namespace.clone()).or_default();
                namespace.insert(pod.name.clone(), total);
            }
        }
        self.arrange();
    }

    pub fn set_totals(&mut self, totals: HashMap<String, Totals>) {
        self.totals = Some(totals);
        self.arrange();
    }

    pub fn set_grouping(&mut self, grouping: Grouping) {
        self.settings.group_by = Some(grouping.name().to_owned());
        self.arrange();
    }

    /// The columns that the user can hide, and whether they are shown. Without
    /// the first one, nobody would know what a row is about.
    pub fn choices(&self) -> Vec<(SharedString, bool)> {
        let columns = self.columns.all.iter();
        let columns = columns.filter(|column| !self.is_needed(column));
        let choices = columns.map(|column| (column.title.clone(), !self.is_hidden(column)));
        let mut choices: Vec<_> = choices.collect();
        choices.dedup();
        choices
    }

    pub fn show_column(&mut self, title: &str, is_shown: bool) {
        if is_shown {
            self.settings.hidden.remove(title);
        } else {
            self.settings.hidden.insert(title.to_owned());
            // Nobody could see why the list is in that order.
            let sorted = self.settings.sort.take();
            self.settings.sort = sorted.filter(|(column, _)| column != title);
            self.sort = self.remembered_sort();
        }
        self.held = None;
        self.arrange();
    }

    /// Whether there is something for [`Self::reset_columns`] to do.
    pub fn has_changed_columns(&self) -> bool {
        !self.settings.hidden.is_empty() || !self.settings.widths.is_empty()
    }

    pub fn reset_columns(&mut self) {
        self.settings.hidden.clear();
        self.settings.widths.clear();
        self.held = None;
    }

    /// From now on, no column fills the space that the others leave.
    pub fn hold_widths(&mut self, widths: Vec<Pixels>) {
        self.held = Some(widths);
    }

    pub fn is_held(&self) -> bool {
        self.held.is_some()
    }

    /// Only what the user made wider or narrower stays as it is.
    pub fn release_widths(&mut self) {
        self.held = None;
    }

    /// The user dragged or double-clicked a divider.
    pub fn resize(&mut self, widths: &[Pixels]) {
        let held = self.held.replace(widths.to_vec()).unwrap_or_default();
        let columns = self.shown_columns().zip(held.iter().zip(widths));
        let changed = columns.filter(|(_, (old, new))| (**new - **old).abs() >= px(0.5));
        let changed = changed.map(|(column, (_, new))| (column.title.to_string(), f32::from(*new)));
        let changed: Vec<_> = changed.collect();
        self.settings.widths.extend(changed);
    }

    fn is_needed(&self, column: &ListColumn) -> bool {
        self.columns.compact.first() == Some(&column.field)
    }

    fn is_hidden(&self, column: &ListColumn) -> bool {
        self.settings.hidden.contains(&*column.title) && !self.is_needed(column)
    }

    fn shown_columns(&self) -> impl Iterator<Item = &ListColumn> {
        self.columns.all.iter().filter(|column| {
            let has_space = !self.is_compact || self.columns.compact.contains(&column.field);
            has_space && !self.is_hidden(column)
        })
    }

    /// Whether this column takes the space that the others leave. If the usual
    /// one is hidden, that is the first one.
    fn fills(&self, column: &ListColumn) -> bool {
        let usual = self.columns.get(self.columns.fill);
        let is_it = match usual {
            Some(usual) if !self.is_hidden(usual) => usual.field == column.field,
            _ => self.is_needed(column),
        };
        is_it && self.held.is_none() && !self.settings.widths.contains_key(&*column.title)
    }

    pub fn set_filter(&mut self, filter: SharedString) {
        self.filter = filter;
        self.arrange();
    }

    /// Sorts the items into groups again, for the current time.
    pub fn arrange(&mut self) {
        self.now = SystemTime::now();
        // Without the pods, nothing is known about the health of a namespace.
        let is_unknown = self.columns.get(Field::Problems).is_some() && self.totals.is_none();
        let grouping = match self.grouping() {
            Grouping::Health if is_unknown => Grouping::None,
            grouping => grouping,
        };
        let usual = self
            .columns
            .order
            .map(|field| (field, ColumnSort::Ascending));
        self.rows = arrange(
            &self.items,
            &self.usages,
            self.totals.as_ref(),
            &Arrangement {
                grouping,
                sort: self.sort.or(usual),
                filter: &self.filter,
                filters_cells: self.columns.fill != Field::Name,
                now: self.now,
            },
        );
    }

    /// How this list can be grouped.
    pub fn groupings(&self) -> Vec<Grouping> {
        let has = |field| self.columns.get(field).is_some();
        let mut groupings = Vec::new();
        if has(Field::Status) || has(Field::Problems) {
            groupings.push(Grouping::Health);
        }
        if has(Field::Namespace) && self.has_many_namespaces {
            groupings.push(Grouping::Namespace);
        }
        if has(Field::Node) {
            groupings.push(Grouping::Node);
        }
        groupings.push(Grouping::None);
        groupings
    }

    /// What the user chose, if that is possible now.
    pub fn grouping(&self) -> Grouping {
        let options = self.groupings();
        let wanted = self.settings.group_by.as_deref();
        let wanted = Grouping::ALL
            .into_iter()
            .find(|option| wanted == Some(option.name()))
            .unwrap_or(Grouping::Health);
        if options.contains(&wanted) {
            wanted
        } else if options.contains(&Grouping::Health) {
            Grouping::Health
        } else {
            Grouping::None
        }
    }

    /// How many items need attention, whether or not they match the filter.
    pub fn needs_attention(&self) -> usize {
        let items = self.items.iter();
        items.filter(|item| item.needs_attention(self.now)).count()
    }

    /// How many items match the filter.
    pub fn shown(&self) -> usize {
        let is_item = |row: &&Row| matches!(row, Row::Item(_));
        self.rows.iter().filter(is_item).count()
    }

    pub fn is_heading(&self, row: usize) -> bool {
        matches!(self.rows.get(row), Some(Row::Heading { .. }))
    }

    /// Which column is shown at this place.
    fn column_at(&self, place: usize) -> &ListColumn {
        let column = self.shown_columns().nth(place);
        column.unwrap_or(&self.columns.all[0])
    }

    /// All of them, whether or not they match the filter.
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// Missing if the filter hides it.
    pub fn row_of(&self, about: &ResourceRef) -> Option<usize> {
        self.rows.iter().position(|row| match row {
            Row::Item(Shown { item, .. }) => {
                item.name() == about.name && item.namespace() == about.namespace
            }
            Row::Heading { .. } => false,
        })
    }

    pub fn item(&self, row: usize) -> Option<&Item> {
        self.shown_at(row).map(|shown| &shown.item)
    }

    fn shown_at(&self, row: usize) -> Option<&Shown> {
        match self.rows.get(row)? {
            Row::Item(shown) => Some(shown),
            Row::Heading { .. } => None,
        }
    }

    fn sort_by(&mut self, field: Field, cx: &mut Context<TableState<Self>>) {
        // The highest numbers are what someone looks for.
        let is_number = match field {
            Field::Pods | Field::Problems | Field::Restarts | Field::Cpu | Field::Memory => true,
            Field::Cell(index) => self.described.get(index).is_some_and(|it| it.is_number),
            _ => false,
        };
        let first = if is_number {
            ColumnSort::Descending
        } else {
            ColumnSort::Ascending
        };
        self.sort = next_sort(self.sort, field, first);
        self.settings.sort = self.sort.and_then(|(field, direction)| {
            let title = self.columns.get(field)?.title.to_string();
            Some((title, direction == ColumnSort::Descending))
        });
        self.arrange();
        cx.emit(Sorted);
    }

    /// What a column means, for those with a title that doesn't say it all.
    fn explain(&self, field: Field) -> Option<SharedString> {
        let (explanation, problem) = match field {
            Field::Cpu => (
                "CPU cores in use: 0.500 is half of one core.",
                &self.usage_problem,
            ),
            Field::Memory => ("Memory in use.", &self.usage_problem),
            Field::Problems => ("Pods that need attention.", &self.pods_problem),
            Field::Pods => (
                "All pods, also those that are finished.",
                &self.pods_problem,
            ),
            _ => return None,
        };
        let problem = problem.clone();
        Some(problem.unwrap_or_else(|| explanation.into()))
    }

    fn text(&self, shown: &Shown, field: Field) -> SharedString {
        let item = &shown.item;
        let usage = |text: fn(Usage) -> String| match shown.usage {
            Some(usage) => text(usage),
            None => "–".to_owned(),
        };
        let count = |of: fn(Totals) -> usize| match shown.totals {
            Some(totals) => of(totals).to_string(),
            None => "–".to_owned(),
        };
        let of_pod = |text: fn(&PodRow) -> String| item.pod().map(|pod| text(pod));
        match field {
            Field::Name => item.name().to_owned(),
            Field::Namespace => item.namespace().to_owned(),
            Field::Status => item.status().to_owned(),
            Field::Pods => count(|totals| totals.pods),
            Field::Problems => count(|totals| totals.needs_attention),
            Field::Restarts => of_pod(|pod| pod.restarts.to_string()).unwrap_or_default(),
            Field::Cpu => usage(|usage| amount::cores(usage.cpu)),
            Field::Memory => usage(|usage| amount::memory(usage.memory)),
            Field::Age => item.age(self.now).unwrap_or_default(),
            Field::Node => {
                let node = of_pod(|pod| pod.node.clone().unwrap_or_else(|| "None".to_owned()));
                node.unwrap_or_default()
            }
            Field::Cell(index) => {
                let cell = item.cell(index).map(|cell| cell.text(self.now));
                cell.unwrap_or_default()
            }
        }
        .into()
    }
}

impl TableDelegate for ResourceTable {
    fn columns_count(&self, _: &App) -> usize {
        self.shown_columns().count()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, place: usize, _: &App) -> Column {
        let shown = self.column_at(place);
        // A column that fills the space needs a width to stop at.
        let least = match shown.field {
            _ if self.is_compact => px(100.),
            _ if self.fills(shown) => px(180.),
            _ => px(50.),
        };
        let held = self.held.as_ref().and_then(|widths| widths.get(place));
        let resized = self.settings.widths.get(&*shown.title);
        let width = match (held, resized) {
            _ if self.is_compact => least,
            (Some(held), _) => *held,
            (None, Some(resized)) => px(*resized),
            (None, None) => px(shown.width),
        };
        let key = match shown.field {
            // Two columns can have the same title.
            Field::Cell(index) => format!("{index} {}", shown.title),
            _ => shown.title.to_string(),
        };
        let column = Column::new(key, shown.title.clone())
            .width(width)
            .min_width(least)
            // The panel next to it already has a divider to drag.
            .resizable(!self.is_compact)
            .sort(match self.sort {
                Some((sorted, direction)) if sorted == shown.field => direction,
                _ => ColumnSort::Default,
            });
        if shown.is_right {
            column.text_right()
        } else {
            column
        }
    }

    fn fill_column(&self, place: usize, _: &App) -> bool {
        self.is_compact || self.fills(self.column_at(place))
    }

    /// Called for a click on the icon. The table suggests a direction, but
    /// always starts with the last name or the oldest pod.
    fn perform_sort(
        &mut self,
        index: usize,
        _: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.sort_by(self.column_at(index).field, cx);
    }

    fn fit_column(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Option<Pixels> {
        let title = self.column(index, cx).name;
        let field = self.column_at(index).field;
        let rem = window.rem_size();
        // Those with and without a badge, because that takes space too.
        let [plain, with_badge] = [false, true].map(|has_badge| {
            let mut texts: Vec<_> = self
                .rows
                .iter()
                .filter_map(|row| match row {
                    Row::Item(shown) if has_badge == shows_badge(shown, field) => {
                        Some(self.text(shown, field))
                    }
                    _ => None,
                })
                .collect();
            // Measuring thousands of texts takes long. The widest one is among
            // the longest.
            texts.sort_unstable_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
            texts.dedup();
            texts.truncate(200);
            let widths = texts.into_iter().map(|text| text_width(text, window, cx));
            let badge = if has_badge { BADGE } else { rems(0.) };
            widths.max().map(|widest| widest + badge.to_pixels(rem))
        });
        let widest = plain.max(with_badge).unwrap_or_default();
        let icon = if matches!(field, Field::Status | Field::Problems) {
            STATUS_ICON + STATUS_GAP
        } else {
            rems(0.)
        };
        let title = text_width(title, window, cx) + SORT_ICON.to_pixels(rem);
        Some((widest + icon.to_pixels(rem)).max(title))
    }

    fn render_th(
        &mut self,
        index: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let title = self.column(index, cx).name;
        let field = self.column_at(index).field;
        let explanation = self.explain(field);
        // The dark theme's own colour for table heads is too hard to read.
        div()
            .id(("sort", index))
            .w_full()
            .truncate()
            .text_color(cx.theme().muted_foreground)
            // The icon is small, so the title works too.
            .on_click(cx.listener(move |table, _, _, cx| {
                table.delegate_mut().sort_by(field, cx);
            }))
            .when_some(explanation, |title, explanation| {
                title.tooltip(move |window, cx| Tooltip::new(explanation.clone()).build(window, cx))
            })
            .child(title)
    }

    fn render_tr(
        &mut self,
        row: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        let element = div().id(("row", row));
        let (title, count) = match self.rows.get(row) {
            Some(Row::Heading { title, count }) => (title, count),
            Some(Row::Item(shown)) => {
                let item = shown.item.clone();
                return element.on_click(cx.listener(move |_, click: &ClickEvent, _, cx| {
                    // The first click may have opened another list here.
                    if click.click_count() > 1 {
                        return;
                    }
                    cx.emit(Clicked {
                        item: item.clone(),
                        in_tab: click.modifiers().secondary(cx),
                    });
                }));
            }
            None => return element,
        };
        // Drawn over the row's cells, which stay empty.
        element.bg(cx.theme().muted).child(
            div()
                .absolute()
                .inset_0()
                .h_flex()
                .px_2()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_semibold()
                        .child(title.clone()),
                )
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(count.to_string()),
                ),
        )
    }

    fn context_menu(
        &mut self,
        row: usize,
        menu: PopupMenu,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        match (&self.actions, self.item(row)) {
            (Some(actions), Some(item)) => {
                let about = item.reference(&self.kind);
                let (table, edited) = (cx.weak_entity(), about.clone());
                let edit = move |_: &mut Window, cx: &mut App| {
                    let edit = EditRow(edited.clone());
                    table.update(cx, |_, cx| cx.emit(edit)).ok();
                };
                actions.menu(&about, edit, menu, cx)
            }
            _ => menu,
        }
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(shown) = self.shown_at(row) else {
            return div().into_any_element();
        };
        let field = self.column_at(column).field;
        let text = self.text(shown, field);
        let health = shown.item.health(self.now);
        match (field, health) {
            (Field::Status, Some(health)) => status_label(health, text, cx).into_any_element(),
            (Field::Problems, _) if shown.needs_attention(self.now) => {
                status_label(Health::NeedsAttention, text, cx).into_any_element()
            }
            _ => {
                let release = shown.item.release().filter(|_| shows_badge(shown, field));
                let text = div()
                    .truncate()
                    .when(field != self.columns.fill, |cell| {
                        cell.text_color(cx.theme().muted_foreground)
                    })
                    .child(text);
                match release {
                    Some(release) => {
                        let about = part_of(&release.name);
                        let badge = div()
                            .id(("helm", row))
                            .flex_shrink_0()
                            .child(Tag::secondary().outline().small().child("Helm"))
                            .tooltip(move |window, cx| {
                                Tooltip::new(about.clone()).build(window, cx)
                            });
                        let cell = div().h_flex().gap_2().min_w_0();
                        cell.child(text.min_w_0()).child(badge).into_any_element()
                    }
                    None => text.into_any_element(),
                }
            }
        }
    }

    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        let (shown, field) = (self.shown_at(row)?, self.column_at(column).field);
        let text = self.text(shown, field);
        let release = shown.item.release().filter(|_| shows_badge(shown, field));
        Some(match release {
            Some(release) => format!("{text}, {}", part_of(&release.name)).into(),
            None => text,
        })
    }

    fn row_label(&self, row: usize, cx: &App) -> Option<SharedString> {
        match self.rows.get(row)? {
            Row::Heading { title, count } => Some(format!("{title}, {count}").into()),
            Row::Item(_) => {
                let cells = (0..self.columns_count(cx)).filter_map(|c| self.cell_label(row, c, cx));
                Some(cells.collect::<Vec<_>>().join(", ").into())
            }
        }
    }

    fn row_key(&self, row: usize, _: &App) -> Option<SelectionKey> {
        let key = match self.rows.get(row)? {
            Row::Heading { title, .. } => format!("group {title}"),
            Row::Item(Shown { item, .. }) => format!("{}/{}", item.namespace(), item.name()),
        };
        Some(SharedString::from(key).into())
    }

    fn loading(&self, _: &App) -> bool {
        self.is_loading
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .items_center()
            .pt_12()
            .text_color(cx.theme().muted_foreground)
            .child(if self.items.is_empty() {
                self.empty_message.clone()
            } else {
                let (one, filter) = (self.kind.singular(), self.filter.trim());
                format!("No {one} names contain “{filter}”.").into()
            })
    }
}

/// Whether this column says that Helm made the item.
fn shows_badge(shown: &Shown, field: Field) -> bool {
    field == Field::Name && shown.item.release().is_some()
}

/// What the badge of Helm stands for.
pub fn part_of(release: &str) -> SharedString {
    format!("Part of the Helm release {release}").into()
}

/// How wide a text is in a cell or a heading of the table.
fn text_width(text: SharedString, window: &Window, cx: &App) -> Pixels {
    let mut style = window.text_style();
    style.font_family = cx.theme().font_family.clone();
    let run = style.to_run(text.len());
    // The size that the table uses for its text.
    let size = rems(0.875).to_pixels(window.rem_size());
    window
        .text_system()
        .shape_line(text, size, &[run], None)
        .width
}
