use std::{sync::Arc, time::SystemTime};

use gpui_kit::{
    AnyElement, App, Context, IntoElement, ParentElement, Pixels, SharedString, Styled, Window,
    base::SelectionKey,
    component::{
        ActiveTheme, Icon, IconName, Sizable, StyledExt,
        table::{Column, TableDelegate, TableState},
    },
    div, px,
};
use podsight_core::{Health, PodRow};

const NAME: usize = 0;
const NAMESPACE: usize = 1;
const STATUS: usize = 2;
const RESTARTS: usize = 3;
const AGE: usize = 4;
const NODE: usize = 5;

/// The rows and columns of the pod table.
pub struct PodTable {
    pods: Vec<Arc<PodRow>>,
    /// The moment that ages and health are shown for.
    now: SystemTime,
    pub is_loading: bool,
    pub empty_message: SharedString,
    /// Set once the user has resized a column. Every update asks for the
    /// columns again, which would undo that.
    pub widths: Option<Vec<Pixels>>,
}

impl PodTable {
    pub fn new() -> Self {
        Self {
            pods: Vec::new(),
            now: SystemTime::now(),
            is_loading: true,
            empty_message: SharedString::default(),
            widths: None,
        }
    }

    /// Call [`TableState::refresh`] afterwards.
    pub fn set_pods(&mut self, pods: Vec<Arc<PodRow>>, now: SystemTime) {
        self.pods = pods;
        self.now = now;
    }

    pub fn set_now(&mut self, now: SystemTime) {
        self.now = now;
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
        self.pods.len()
    }

    fn column(&self, index: usize, _: &App) -> Column {
        let column = match index {
            // The name gets the space that the others leave.
            NAME => Column::new("name", "Name")
                .min_width(px(200.))
                .resizable(false),
            NAMESPACE => Column::new("namespace", "Namespace").width(px(140.)),
            STATUS => Column::new("status", "Status").width(px(180.)),
            RESTARTS => Column::new("restarts", "Restarts")
                .width(px(90.))
                .text_right(),
            AGE => Column::new("age", "Age").width(px(70.)).text_right(),
            _ => Column::new("node", "Node").width(px(180.)),
        };
        let resized = self.widths.as_ref().and_then(|widths| widths.get(index));
        match resized {
            Some(width) if index != NAME => column.width(*width),
            _ => column,
        }
    }

    fn fill_column(&self, index: usize, _: &App) -> bool {
        index == NAME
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

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(pod) = self.pods.get(row) else {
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
        Some(self.text(self.pods.get(row)?, column))
    }

    fn row_key(&self, row: usize, _: &App) -> Option<SelectionKey> {
        let pod = self.pods.get(row)?;
        let key = SharedString::from(format!("{}/{}", pod.namespace, pod.name));
        Some(key.into())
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
            .child(self.empty_message.clone())
    }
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
        .gap_2()
        .child(Icon::new(icon).small().text_color(color))
        .child(div().min_w_0().truncate().child(status))
        .into_any_element()
}
