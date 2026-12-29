use std::{collections::BTreeMap, sync::Arc, time::SystemTime};

use gpui_kit::{
    AnyElement, App, Context, Div, InteractiveElement, IntoElement, ParentElement, Pixels, Rems,
    SharedString, Stateful, Styled, Window,
    base::SelectionKey,
    component::{
        ActiveTheme, Icon, IconName, StyledExt,
        table::{Column, TableDelegate, TableState},
    },
    div, px, rems,
};
use podsight_core::{Health, PodRow};

const NAME: usize = 0;
const NAMESPACE: usize = 1;
const STATUS: usize = 2;
const RESTARTS: usize = 3;
const AGE: usize = 4;
const NODE: usize = 5;

const STATUS_ICON: Rems = Rems(0.875);
const STATUS_GAP: Rems = Rems(0.5);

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

/// gpui-kit's table has no groups, so a heading is a row of its own.
#[derive(Debug, PartialEq)]
enum Row {
    Heading { title: SharedString, count: usize },
    Pod(Arc<PodRow>),
}

/// Filters pods by name and puts them in groups. Within a group they keep
/// their order.
fn arrange(pods: &[Arc<PodRow>], grouping: Grouping, filter: &str, now: SystemTime) -> Vec<Row> {
    // Kubernetes only allows lowercase names.
    let filter = filter.trim().to_lowercase();
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for pod in pods.iter().filter(|pod| pod.name.contains(&filter)) {
        let group = groups.entry(grouping.group(pod, now)).or_default();
        group.push(Row::Pod(pod.clone()));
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

/// The rows and columns of the pod table.
pub struct PodTable {
    pods: Vec<Arc<PodRow>>,
    /// The pods as shown: filtered, and grouped under headings.
    rows: Vec<Row>,
    grouping: Grouping,
    filter: SharedString,
    /// The moment that ages and health are shown for.
    now: SystemTime,
    pub is_loading: bool,
    pub empty_message: SharedString,
    /// The width of every column. Until this is set, the name fills the space
    /// that the others leave. Every update asks for the columns again, which
    /// would otherwise undo what the user did.
    pub widths: Option<Vec<Pixels>>,
}

impl PodTable {
    pub fn new() -> Self {
        Self {
            pods: Vec::new(),
            rows: Vec::new(),
            grouping: Grouping::Health,
            filter: SharedString::default(),
            now: SystemTime::now(),
            is_loading: true,
            empty_message: SharedString::default(),
            widths: None,
        }
    }

    // Call [`TableState::refresh`] after each of these setters.

    pub fn set_pods(&mut self, pods: Vec<Arc<PodRow>>) {
        self.pods = pods;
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
        self.rows = arrange(&self.pods, self.grouping, &self.filter, self.now);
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

    fn pod(&self, row: usize) -> Option<&Arc<PodRow>> {
        match self.rows.get(row)? {
            Row::Pod(pod) => Some(pod),
            Row::Heading { .. } => None,
        }
    }

    fn text(&self, pod: &PodRow, column: usize) -> SharedString {
        match column {
            NAME => pod.name.clone().into(),
            NAMESPACE => pod.namespace.clone().into(),
            STATUS => pod.status.clone().into(),
            RESTARTS => pod.restarts.to_string().into(),
            AGE => pod.age(self.now).unwrap_or_default().into(),
            NODE => pod.node.clone().unwrap_or_else(|| "None".into()).into(),
            _ => SharedString::default(),
        }
    }
}

impl TableDelegate for PodTable {
    fn columns_count(&self, _: &App) -> usize {
        6
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, index: usize, _: &App) -> Column {
        let column = match index {
            NAME => Column::new("name", "Name").width(px(200.)),
            NAMESPACE => Column::new("namespace", "Namespace").width(px(140.)),
            STATUS => Column::new("status", "Status").width(px(180.)),
            RESTARTS => Column::new("restarts", "Restarts")
                .width(px(90.))
                .text_right(),
            AGE => Column::new("age", "Age").width(px(70.)).text_right(),
            _ => Column::new("node", "Node").width(px(180.)),
        };
        // While the name fills the space, it needs a width to stop at.
        let least = if index == NAME && self.widths.is_none() {
            px(200.)
        } else {
            px(50.)
        };
        let resized = self.widths.as_ref().and_then(|widths| widths.get(index));
        match resized {
            Some(width) => column.width(*width),
            None => column,
        }
        .min_width(least)
    }

    fn fill_column(&self, index: usize, _: &App) -> bool {
        index == NAME && self.widths.is_none()
    }

    fn fit_column(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Option<Pixels> {
        let title = self.column(index, cx).name;
        let mut texts: Vec<_> = self
            .rows
            .iter()
            .filter_map(|row| match row {
                Row::Pod(pod) => Some(self.text(pod, index)),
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
        Some((widest + icon.to_pixels(rem)).max(text_width(title, window, cx)))
    }

    fn render_th(
        &mut self,
        index: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        // The dark theme's own colour for table heads is too hard to read.
        div()
            .w_full()
            .text_color(cx.theme().muted_foreground)
            .child(self.column(index, cx).name)
    }

    fn render_tr(
        &mut self,
        row: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        let element = div().id(("row", row));
        let Some(Row::Heading { title, count }) = self.rows.get(row) else {
            return element;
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
        let Some(pod) = self.pod(row) else {
            return div().into_any_element();
        };
        let text = self.text(pod, column);
        match column {
            STATUS => status_cell(pod.health(self.now), text, cx),
            NAME => div().truncate().child(text).into_any_element(),
            _ => div()
                .truncate()
                .text_color(cx.theme().muted_foreground)
                .child(text)
                .into_any_element(),
        }
    }

    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        Some(self.text(self.pod(row)?, column))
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
            Row::Pod(pod) => format!("{}/{}", pod.namespace, pod.name),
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

/// The icons differ in shape too, because not everyone can tell the colours
/// apart.
fn status_cell(health: Health, status: SharedString, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (icon, color) = match health {
        Health::NeedsAttention => (IconName::TriangleAlert, theme.red),
        Health::Changing => (IconName::LoaderCircle, theme.muted_foreground),
        Health::Healthy => (IconName::CircleCheck, theme.green),
    };
    div()
        .h_flex()
        .gap(STATUS_GAP)
        .child(
            Icon::new(icon)
                .size(STATUS_ICON)
                .flex_shrink_0()
                .text_color(color),
        )
        .child(div().min_w_0().truncate().child(status))
        .into_any_element()
}
