//! Lists as ready-made tables, which is what `kubectl get` shows.
//!
//! The server picks the columns, also for custom resources, so PodSight doesn't
//! have to know a kind to show it. It also means that values of Secrets are
//! never sent. kube-rs has no support for this, so the requests are made here.

use std::{collections::VecDeque, io, pin::Pin, sync::Arc};

use futures_util::{AsyncBufReadExt, Stream, StreamExt, stream};
use k8s_openapi::serde_json::{self, Value};
use kube::{
    Client,
    api::{ListParams, WatchParams},
    core::{Request, Status},
    runtime::watcher::Event,
};
use tokio::time::Instant;

use crate::{Error, Result, watch::WATCH_SECONDS};

/// Asks for a table instead of the objects. Not a function, because the type of
/// a request is in a crate that this one doesn't depend on.
macro_rules! as_table {
    ($request:expr, $with_objects:expr) => {{
        let mut request = $request.map_err(kube::Error::BuildRequest)?;
        let object = if $with_objects { "Object" } else { "Metadata" };
        let address = format!("{}&includeObject={object}", request.uri());
        *request.uri_mut() = address.parse().map_err(|_| Error::UnknownAnswer)?;
        let accept = TABLE.parse().map_err(|_| Error::UnknownAnswer)?;
        request.headers_mut().insert("accept", accept);
        request
    }};
}

const TABLE: &str = "application/json;as=Table;v=v1;g=meta.k8s.io";
/// How many rows to ask for at once.
const PAGE: u32 = 500;

/// A column the way the server describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableColumn {
    pub name: String,
    pub is_number: bool,
    /// The server writes how long ago it was.
    pub is_time: bool,
    /// `kubectl` only shows it with `-o wide`.
    pub is_extra: bool,
}

/// One resource. `cells` belong to `columns`.
#[derive(Clone)]
pub(crate) struct TableRow {
    pub columns: Arc<[TableColumn]>,
    pub cells: Vec<Value>,
    /// Its metadata, or all of it if that was asked for.
    pub object: Value,
}

impl TableRow {
    pub fn metadata(&self, field: &str) -> Option<&str> {
        self.object.get("metadata")?.get(field)?.as_str()
    }
}

/// Limits a list to some of the resources.
#[derive(Clone, Default)]
pub(crate) struct Selector {
    fields: Option<String>,
    labels: Option<String>,
}

impl Selector {
    pub fn fields(fields: String) -> Self {
        Self {
            fields: Some(fields),
            labels: None,
        }
    }

    pub fn labels(labels: String) -> Self {
        Self {
            fields: None,
            labels: Some(labels),
        }
    }
}

/// Lists everything and then follows changes, like kube-rs' own `watcher`. Ends
/// with the first error.
pub(crate) fn follow(
    client: Client,
    path: String,
    selector: Selector,
    with_objects: bool,
) -> impl Stream<Item = Result<Event<TableRow>>> + Send + 'static {
    let follower = Follower {
        client,
        request: Request::new(path),
        selector,
        with_objects,
        columns: Arc::default(),
        places: Vec::new(),
        next_page: None,
        version: None,
        news: VecDeque::from([Event::Init]),
        lines: None,
    };
    stream::unfold(follower, |mut follower| async {
        let event = follower.next().await;
        Some((event, follower))
    })
}

struct Follower {
    client: Client,
    request: Request,
    selector: Selector,
    with_objects: bool,
    columns: Arc<[TableColumn]>,
    /// Which of the server's cells belong to `columns`.
    places: Vec<usize>,
    /// Where the list goes on, until it is complete.
    next_page: Option<String>,
    /// What we have seen, once the list is complete.
    version: Option<String>,
    news: VecDeque<Event<TableRow>>,
    lines: Option<Lines>,
}

struct Lines {
    stream: Pin<Box<dyn Stream<Item = io::Result<String>> + Send>>,
    opened: Instant,
    were_there_any: bool,
}

impl Follower {
    async fn next(&mut self) -> Result<Event<TableRow>> {
        loop {
            if let Some(event) = self.news.pop_front() {
                return Ok(event);
            }
            let Some(version) = self.version.clone() else {
                self.list().await?;
                continue;
            };
            let Some(lines) = &mut self.lines else {
                self.lines = Some(self.watch(&version).await?);
                continue;
            };
            match lines.stream.next().await {
                Some(Ok(line)) => {
                    lines.were_there_any = true;
                    self.read(&line)?;
                    continue;
                }
                // The usual end of a watch, seen through some proxies.
                Some(Err(error)) if error.kind() == io::ErrorKind::UnexpectedEof => {}
                Some(Err(error)) => return Err(kube::Error::ReadEvents(error).into()),
                None => {}
            }
            // Otherwise this could turn into an endless row of requests.
            if !lines.were_there_any && lines.opened.elapsed().as_secs() < 1 {
                return Err(Error::WatchFailed);
            }
            self.lines = None;
        }
    }

    /// Gets the next page of the list.
    async fn list(&mut self) -> Result<()> {
        let params = ListParams {
            field_selector: self.selector.fields.clone(),
            label_selector: self.selector.labels.clone(),
            limit: Some(PAGE),
            continue_token: self.next_page.take(),
            ..ListParams::default()
        };
        let request = as_table!(self.request.list(&params), self.with_objects);
        // `Client::request` would log an answer that it can't read, and that
        // can contain passwords.
        let text = self.client.request_text(request).await?;
        let table = serde_json::from_str(&text).map_err(|_| Error::UnknownAnswer)?;
        drop(text);
        let metadata = |field: &str| {
            let value = Value::as_str(table_metadata(&table)?.get(field)?)?;
            (!value.is_empty()).then(|| value.to_owned())
        };
        self.next_page = metadata("continue");
        let version = metadata("resourceVersion");
        let rows = self.rows(table)?;
        self.news.extend(rows.into_iter().map(Event::InitApply));
        if self.next_page.is_none() {
            self.version = Some(version.ok_or(Error::UnknownAnswer)?);
            self.news.push_back(Event::InitDone);
        }
        Ok(())
    }

    async fn watch(&mut self, version: &str) -> Result<Lines> {
        let mut params = WatchParams::default().timeout(WATCH_SECONDS);
        params.field_selector.clone_from(&self.selector.fields);
        params.label_selector.clone_from(&self.selector.labels);
        let mut request = as_table!(self.request.watch(&params, version), self.with_objects);
        // From version 1.37 on, Kubernetes compresses every event by itself,
        // and the client can only read the first one of those.
        let plain = "identity".parse().map_err(|_| Error::UnknownAnswer)?;
        request.headers_mut().insert("accept-encoding", plain);
        let stream = self.client.request_stream(request).await?;
        Ok(Lines {
            stream: Box::pin(Box::pin(stream).lines()),
            opened: Instant::now(),
            were_there_any: false,
        })
    }

    fn read(&mut self, line: &str) -> Result<()> {
        // A connection that breaks can leave half a line.
        let Ok(mut event) = serde_json::from_str::<Value>(line) else {
            return Ok(());
        };
        let object = event.get_mut("object").map(Value::take);
        let object = object.unwrap_or_default();
        let kind = event.get("type").and_then(Value::as_str);
        if kind == Some("ERROR") {
            let status = serde_json::from_value::<Status>(object);
            let status = status.map_err(|_| Error::WatchFailed)?;
            return Err(kube::Error::Api(status.boxed()).into());
        }
        let version = table_metadata(&object).and_then(|it| it.get("resourceVersion"));
        let mut version = version.and_then(Value::as_str).map(str::to_owned);
        let rows = self.rows(object)?;
        for row in rows {
            version = row
                .metadata("resourceVersion")
                .map(str::to_owned)
                .or(version);
            match kind {
                Some("ADDED" | "MODIFIED") => self.news.push_back(Event::Apply(row)),
                Some("DELETED") => self.news.push_back(Event::Delete(row)),
                // A bookmark only says how far we are.
                _ => {}
            }
        }
        if let Some(version) = version.filter(|version| !version.is_empty()) {
            self.version = Some(version);
        }
        Ok(())
    }

    fn rows(&mut self, mut table: Value) -> Result<Vec<TableRow>> {
        if table.get("kind").and_then(Value::as_str) != Some("Table") {
            return Err(Error::UnknownAnswer);
        }
        // Only the first answer of a request describes the columns.
        if let Some(columns) = table.get("columnDefinitions").and_then(Value::as_array) {
            // Name and age are the same for every kind, and an age in words is
            // only right for a minute. So those come from the metadata.
            let columns = columns.iter().map(column).enumerate();
            let (places, columns): (_, Vec<_>) = columns
                .filter(|(_, it)| !matches!(&*it.name, "Name" | "Namespace" | "Age"))
                .unzip();
            self.places = places;
            if *self.columns != *columns {
                self.columns = columns.into();
            }
        }
        let rows = table.get_mut("rows").map(Value::take);
        let Some(Value::Array(rows)) = rows else {
            return Ok(Vec::new());
        };
        let rows = rows.into_iter().map(|mut row| {
            let mut take = |field: &str| row.get_mut(field).map(Value::take).unwrap_or_default();
            TableRow {
                columns: self.columns.clone(),
                cells: match take("cells") {
                    Value::Array(mut cells) => {
                        let take = |place: &usize| cells.get_mut(*place).map(Value::take);
                        let cells = self.places.iter().map(take);
                        cells.map(Option::unwrap_or_default).collect()
                    }
                    _ => Vec::new(),
                },
                object: take("object"),
            }
        });
        Ok(rows.collect())
    }
}

#[cfg(test)]
pub(crate) fn row(columns: &[(&str, Value)], object: Value) -> TableRow {
    let columns = columns.iter().cloned();
    let (columns, cells): (Vec<_>, _) = columns
        .map(|(name, cell)| {
            let column = TableColumn {
                name: name.to_owned(),
                is_number: cell.is_number(),
                is_time: false,
                is_extra: false,
            };
            (column, cell)
        })
        .unzip();
    TableRow {
        columns: columns.into(),
        cells,
        object,
    }
}

fn table_metadata(table: &Value) -> Option<&Value> {
    table.get("metadata")
}

fn column(column: &Value) -> TableColumn {
    let text = |field: &str| {
        column
            .get(field)
            .and_then(Value::as_str)
            .unwrap_or_default()
    };
    let name = text("name");
    TableColumn {
        name: name.to_owned(),
        // Kubernetes calls its own ones text.
        is_time: text("type") == "date"
            || matches!(name, "Last Seen" | "First Seen" | "Last Schedule"),
        is_number: matches!(text("type"), "integer" | "number"),
        is_extra: column
            .get("priority")
            .and_then(Value::as_i64)
            .is_some_and(|priority| priority > 0),
    }
}
