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
        ActiveTheme, StyledExt,
        table::{Column, ColumnSort, TableDelegate, TableState},
        tooltip::Tooltip,
    },
    div,
    prelude::*,
    px, rems,
};
use podsight_core::{
    Health, PodRow, PodUsage, ResourceKind, ResourceRef, TableColumn, Totals, Usage,
};

use crate::{
    amount,
    item::{Columns, Field, Item, ListColumn, compare_cells},
    status::{STATUS_GAP, STATUS_ICON, status_label},
};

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

/// The rows and columns of a list.
pub struct ResourceTable {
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
    grouping: Grouping,
    sort: Option<Sort>,
    filter: SharedString,
    /// The moment that ages and health are shown for.
    now: SystemTime,
    pub is_loading: bool,
    pub empty_message: SharedString,
    /// The width of every column. Until this is set, the name fills the space
    /// that the others leave. Every update asks for the columns again, which
    /// would otherwise undo what the user did.
    pub widths: Option<Vec<Pixels>>,
    /// Only shows what matters most, next to the details of an item.
    pub is_compact: bool,
}

impl ResourceTable {
    pub fn new(kind: ResourceKind) -> Self {
        let has_health = kind.has_health() || kind == ResourceKind::namespace();
        Self {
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
            grouping: if has_health {
                Grouping::Health
            } else {
                Grouping::None
            },
            sort: None,
            filter: SharedString::default(),
            now: SystemTime::now(),
            is_loading: true,
            empty_message: SharedString::default(),
            widths: None,
            is_compact: false,
        }
    }

    // Call [`TableState::refresh`] after each of these setters.

    pub fn set_items(&mut self, items: Vec<Item>) {
        // An empty list says nothing about its columns, so the last ones stay.
        if let Some(Item::Other(row)) = items.first()
            && row.columns != self.described
        {
            self.described = row.columns.clone();
            self.columns = Columns::of(&self.kind, &row.columns, &items);
            self.widths = None;
            self.sort = self
                .sort
                .filter(|(field, _)| !matches!(field, Field::Cell(_)));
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
        self.grouping = grouping;
        self.arrange();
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
        let grouping = match self.grouping {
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

    /// How this list can be grouped. In one namespace, a heading would only
    /// repeat its name.
    pub fn groupings(&self, has_many_namespaces: bool) -> Vec<Grouping> {
        let has = |field| self.columns.get(field).is_some();
        let mut groupings = Vec::new();
        if has(Field::Status) || has(Field::Problems) {
            groupings.push(Grouping::Health);
        }
        if has(Field::Namespace) && has_many_namespaces {
            groupings.push(Grouping::Namespace);
        }
        if has(Field::Node) {
            groupings.push(Grouping::Node);
        }
        groupings.push(Grouping::None);
        groupings
    }

    pub fn grouping(&self) -> Grouping {
        self.grouping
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
        let compact = self.columns.compact.get(place).filter(|_| self.is_compact);
        let compact = compact.and_then(|field| self.columns.get(*field));
        compact.unwrap_or(&self.columns.all[place])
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
        if self.is_compact {
            self.columns.compact.len()
        } else {
            self.columns.all.len()
        }
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, place: usize, _: &App) -> Column {
        let shown = self.column_at(place);
        let is_fill = shown.field == self.columns.fill;
        // A column that fills the space needs a width to stop at.
        let least = match shown.field {
            _ if self.is_compact => px(100.),
            _ if is_fill && self.widths.is_none() => px(180.),
            _ => px(50.),
        };
        let widths = self.widths.as_ref().filter(|_| !self.is_compact);
        let resized = widths.and_then(|widths| widths.get(place)).copied();
        let usual = if self.is_compact {
            least
        } else {
            px(shown.width)
        };
        let key = match shown.field {
            // Two columns can have the same title.
            Field::Cell(index) => format!("{index} {}", shown.title),
            _ => shown.title.to_string(),
        };
        let column = Column::new(key, shown.title.clone())
            .width(resized.unwrap_or(usual))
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
        self.is_compact || self.widths.is_none() && self.column_at(place).field == self.columns.fill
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
        let mut texts: Vec<_> = self
            .rows
            .iter()
            .filter_map(|row| match row {
                Row::Item(shown) => Some(self.text(shown, field)),
                Row::Heading { .. } => None,
            })
            .collect();
        // Measuring thousands of texts takes long. The widest one is among the
        // longest.
        texts.sort_unstable_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        texts.dedup();
        texts.truncate(200);

        let rem = window.rem_size();
        let widths = texts.into_iter().map(|text| text_width(text, window, cx));
        let widest = widths.max().unwrap_or_default();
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
            _ => div()
                .truncate()
                .when(field != self.columns.fill, |cell| {
                    cell.text_color(cx.theme().muted_foreground)
                })
                .child(text)
                .into_any_element(),
        }
    }

    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        Some(self.text(self.shown_at(row)?, self.column_at(column).field))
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
