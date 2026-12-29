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
use podsight_core::{PodRow, PodUsage, Usage};

use crate::{
    amount,
    status::{STATUS_GAP, STATUS_ICON, status_label},
};

const NAME: usize = 0;
const NAMESPACE: usize = 1;
const STATUS: usize = 2;
const RESTARTS: usize = 3;
const CPU: usize = 4;
const MEMORY: usize = 5;
const AGE: usize = 6;
const NODE: usize = 7;
const COLUMNS: usize = 8;

const COMPACT: [usize; 2] = [NAME, STATUS];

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
    pub const ALL: [Self; 4] = [Self::Health, Self::Namespace, Self::Node, Self::None];

    pub fn name(self) -> &'static str {
        match self {
            Self::Health => "Health",
            Self::Namespace => "Namespace",
            Self::Node => "Node",
            Self::None => "None",
        }
    }

    /// The group a pod belongs to. Groups are sorted by the first value, so
    /// problems and pods without a node come before everything else.
    fn group(self, pod: &PodRow, now: SystemTime) -> (bool, &str) {
        match self {
            Self::Health if pod.needs_attention(now) => (false, "Needs attention"),
            Self::Health => (true, "Healthy"),
            Self::Namespace => (true, &pod.namespace),
            Self::Node => match &pod.node {
                Some(node) => (true, node),
                None => (false, "No node yet"),
            },
            Self::None => (true, ""),
        }
    }
}

/// A column to sort by, and the direction.
type Sort = (usize, ColumnSort);

/// The order when a column is sorted for the first time.
fn first_direction(column: usize) -> ColumnSort {
    match column {
        // The highest numbers are what someone looks for.
        RESTARTS | CPU | MEMORY => ColumnSort::Descending,
        _ => ColumnSort::Ascending,
    }
}

/// A click on a column sorts by it, the next one turns the order around, and
/// the third brings back the usual order.
fn next_sort(current: Option<Sort>, column: usize) -> Option<Sort> {
    let first = first_direction(column);
    match current {
        Some((sorted, direction)) if sorted == column => {
            let other = match first {
                ColumnSort::Ascending => ColumnSort::Descending,
                _ => ColumnSort::Ascending,
            };
            (direction == first).then_some((column, other))
        }
        _ => Some((column, first)),
    }
}

/// Compares what a column stands for, so not the text in it: 9 restarts are
/// fewer than 10, and 2 days are more than 3 hours.
fn compare(a: &Shown, b: &Shown, (column, direction): Sort) -> Ordering {
    let usage = |of: fn(Usage) -> f64| {
        // Pods that are not measured count as less than nothing.
        let of = |shown: &Shown| shown.usage.map_or(-1., of);
        of(a).total_cmp(&of(b))
    };
    let (a, b) = (&a.pod, &b.pod);
    let ascending = match column {
        NAME => a.name.cmp(&b.name),
        NAMESPACE => a.namespace.cmp(&b.namespace),
        STATUS => a.status.cmp(&b.status),
        RESTARTS => a.restarts.cmp(&b.restarts),
        CPU => usage(|usage| usage.cpu),
        MEMORY => usage(|usage| usage.memory),
        // The youngest pod was created last.
        AGE => b.created.cmp(&a.created),
        _ => a.node.cmp(&b.node),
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
    Pod(Shown),
}

#[derive(Clone, Debug, PartialEq)]
struct Shown {
    pod: Arc<PodRow>,
    /// Missing if the cluster doesn't measure it, or not yet.
    usage: Option<Usage>,
}

/// What each pod uses, by namespace and then by name.
type Usages = HashMap<String, HashMap<String, Usage>>;

/// Filters pods by name and puts them in groups. The order only counts within
/// a group, so problems stay on top. Equal pods keep the order they had.
fn arrange(
    pods: &[Arc<PodRow>],
    usages: &Usages,
    grouping: Grouping,
    sort: Option<Sort>,
    filter: &str,
    now: SystemTime,
) -> Vec<Row> {
    // Kubernetes only allows lowercase names.
    let filter = filter.trim().to_lowercase();
    let mut shown: Vec<_> = pods
        .iter()
        .filter(|pod| pod.name.contains(&filter))
        .map(|pod| Shown {
            pod: pod.clone(),
            usage: usages
                .get(&pod.namespace)
                .and_then(|usages| usages.get(&pod.name))
                .copied(),
        })
        .collect();
    if let Some(sort) = sort {
        shown.sort_by(|a, b| compare(a, b, sort));
    }
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for shown in &shown {
        let group = groups.entry(grouping.group(&shown.pod, now)).or_default();
        group.push(Row::Pod(shown.clone()));
    }
    let mut rows = Vec::with_capacity(pods.len() + groups.len());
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

/// The user clicked a pod.
#[derive(Clone)]
pub struct Clicked {
    pub pod: Arc<PodRow>,
    /// With ⌘ on macOS, or Ctrl elsewhere. As in a browser, the list stays in
    /// front.
    pub in_tab: bool,
}

impl EventEmitter<Clicked> for TableState<ResourceTable> {}

/// The rows and columns of the pod table.
pub struct ResourceTable {
    pods: Vec<Arc<PodRow>>,
    usages: Usages,
    /// Why there is no usage, if there is a reason.
    pub usage_problem: Option<SharedString>,
    /// The pods as shown: filtered, and grouped under headings.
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
    /// Only shows the name and the status, next to the details of a pod.
    pub is_compact: bool,
}

impl ResourceTable {
    pub fn new() -> Self {
        Self {
            pods: Vec::new(),
            usages: Usages::new(),
            usage_problem: None,
            rows: Vec::new(),
            grouping: Grouping::Health,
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

    pub fn set_pods(&mut self, pods: Vec<Arc<PodRow>>) {
        self.pods = pods;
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

    pub fn set_grouping(&mut self, grouping: Grouping) {
        self.grouping = grouping;
        self.arrange();
    }

    pub fn set_filter(&mut self, filter: SharedString) {
        self.filter = filter;
        self.arrange();
    }

    /// Sorts the pods into groups again, for the current time.
    pub fn arrange(&mut self) {
        self.now = SystemTime::now();
        self.rows = arrange(
            &self.pods,
            &self.usages,
            self.grouping,
            self.sort,
            &self.filter,
            self.now,
        );
    }

    pub fn grouping(&self) -> Grouping {
        self.grouping
    }

    /// How many pods need attention, whether or not they match the filter.
    pub fn needs_attention(&self) -> usize {
        let pods = self.pods.iter();
        pods.filter(|pod| pod.needs_attention(self.now)).count()
    }

    /// How many pods match the filter.
    pub fn shown(&self) -> usize {
        let is_pod = |row: &&Row| matches!(row, Row::Pod(_));
        self.rows.iter().filter(is_pod).count()
    }

    pub fn is_heading(&self, row: usize) -> bool {
        matches!(self.rows.get(row), Some(Row::Heading { .. }))
    }

    /// Which column is shown at this place.
    fn column_at(&self, place: usize) -> usize {
        if self.is_compact {
            COMPACT[place]
        } else {
            place
        }
    }

    pub fn pod(&self, row: usize) -> Option<&Arc<PodRow>> {
        self.shown_at(row).map(|shown| &shown.pod)
    }

    fn shown_at(&self, row: usize) -> Option<&Shown> {
        match self.rows.get(row)? {
            Row::Pod(shown) => Some(shown),
            Row::Heading { .. } => None,
        }
    }

    fn sort_by(&mut self, column: usize, cx: &mut Context<TableState<Self>>) {
        self.sort = next_sort(self.sort, column);
        self.arrange();
        cx.emit(Sorted);
    }

    /// What a column means, for those with a title that doesn't say it all.
    fn explain(&self, column: usize) -> Option<SharedString> {
        let explanation = match column {
            CPU => "CPU cores in use: 0.500 is half of one core.",
            MEMORY => "Memory in use.",
            _ => return None,
        };
        let problem = self.usage_problem.clone();
        Some(problem.unwrap_or_else(|| explanation.into()))
    }

    fn text(&self, shown: &Shown, column: usize) -> SharedString {
        let pod = &shown.pod;
        let usage = |text: fn(Usage) -> String| match shown.usage {
            Some(usage) => text(usage).into(),
            None => "–".into(),
        };
        match column {
            NAME => pod.name.clone().into(),
            NAMESPACE => pod.namespace.clone().into(),
            STATUS => pod.status.clone().into(),
            RESTARTS => pod.restarts.to_string().into(),
            CPU => usage(|usage| amount::cores(usage.cpu)),
            MEMORY => usage(|usage| amount::memory(usage.memory)),
            AGE => pod.age(self.now).unwrap_or_default().into(),
            NODE => pod.node.clone().unwrap_or_else(|| "None".into()).into(),
            _ => SharedString::default(),
        }
    }
}

impl TableDelegate for ResourceTable {
    fn columns_count(&self, _: &App) -> usize {
        if self.is_compact {
            COMPACT.len()
        } else {
            COLUMNS
        }
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, place: usize, _: &App) -> Column {
        let index = self.column_at(place);
        // A column that fills the space needs a width to stop at.
        let least = match index {
            _ if self.is_compact => px(100.),
            NAME if self.widths.is_none() => px(180.),
            _ => px(50.),
        };
        let column = match index {
            NAME => Column::new("name", "Name").width(px(180.)),
            NAMESPACE => Column::new("namespace", "Namespace").width(px(120.)),
            STATUS => Column::new("status", "Status").width(px(160.)),
            RESTARTS => Column::new("restarts", "Restarts")
                .width(px(90.))
                .text_right(),
            CPU => Column::new("cpu", "CPU").width(px(75.)).text_right(),
            MEMORY => Column::new("memory", "Memory").width(px(90.)).text_right(),
            AGE => Column::new("age", "Age").width(px(65.)).text_right(),
            _ => Column::new("node", "Node").width(px(150.)),
        };
        let widths = self.widths.as_ref().filter(|_| !self.is_compact);
        let resized = widths.and_then(|widths| widths.get(index));
        match resized {
            Some(width) => column.width(*width),
            None if self.is_compact => column.width(least),
            None => column,
        }
        .min_width(least)
        // The panel next to it already has a divider to drag.
        .resizable(!self.is_compact)
        .sort(match self.sort {
            Some((sorted, direction)) if sorted == index => direction,
            _ => ColumnSort::Default,
        })
    }

    fn fill_column(&self, index: usize, _: &App) -> bool {
        self.is_compact || index == NAME && self.widths.is_none()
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
        self.sort_by(self.column_at(index), cx);
    }

    fn fit_column(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Option<Pixels> {
        let title = self.column(index, cx).name;
        let index = self.column_at(index);
        let mut texts: Vec<_> = self
            .rows
            .iter()
            .filter_map(|row| match row {
                Row::Pod(shown) => Some(self.text(shown, index)),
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
        let icon = if index == STATUS {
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
        let index = self.column_at(index);
        let explanation = self.explain(index);
        // The dark theme's own colour for table heads is too hard to read.
        div()
            .id(("sort", index))
            .w_full()
            .truncate()
            .text_color(cx.theme().muted_foreground)
            // The icon is small, so the title works too.
            .on_click(cx.listener(move |table, _, _, cx| {
                table.delegate_mut().sort_by(index, cx);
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
            Some(Row::Pod(shown)) => {
                let pod = shown.pod.clone();
                return element.on_click(cx.listener(move |_, click: &ClickEvent, _, cx| {
                    cx.emit(Clicked {
                        pod: pod.clone(),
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
        let column = self.column_at(column);
        let text = self.text(shown, column);
        match column {
            STATUS => status_label(shown.pod.health(self.now), text, cx).into_any_element(),
            NAME => div().truncate().child(text).into_any_element(),
            _ => div()
                .truncate()
                .text_color(cx.theme().muted_foreground)
                .child(text)
                .into_any_element(),
        }
    }

    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        Some(self.text(self.shown_at(row)?, self.column_at(column)))
    }

    fn row_label(&self, row: usize, cx: &App) -> Option<SharedString> {
        match self.rows.get(row)? {
            Row::Heading { title, count } => Some(format!("{title}, {count}").into()),
            Row::Pod(_) => {
                let cells = (0..self.columns_count(cx)).filter_map(|c| self.cell_label(row, c, cx));
                Some(cells.collect::<Vec<_>>().join(", ").into())
            }
        }
    }

    fn row_key(&self, row: usize, _: &App) -> Option<SelectionKey> {
        let key = match self.rows.get(row)? {
            Row::Heading { title, .. } => format!("group {title}"),
            Row::Pod(shown) => format!("{}/{}", shown.pod.namespace, shown.pod.name),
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
            .child(if self.pods.is_empty() {
                self.empty_message.clone()
            } else {
                format!("No pod names contain “{}”.", self.filter.trim()).into()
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
