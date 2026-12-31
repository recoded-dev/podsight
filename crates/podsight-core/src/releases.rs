//! What Helm installed.
//!
//! Helm has nothing that runs in the cluster. It keeps each version of a release
//! in a Secret, and that is what PodSight reads. Those Secrets are large, so it
//! first asks only for their labels, which say what release and version each is.
//!
//! The values and the resources in them often hold passwords. So nothing here
//! may write them to disk or to `tracing`, and they are masked like a Secret.

use std::{
    collections::{BTreeMap, VecDeque},
    fmt,
    io::Read,
    sync::Arc,
    time::SystemTime,
};

use flate2::read::GzDecoder;
use futures_util::{
    Stream, StreamExt,
    future::try_join_all,
    stream::{self, BoxStream},
};
use k8s_openapi::{
    ByteString,
    api::core::v1::Secret,
    serde_json::{self, Value, json},
};
use kube::{Client, Resource, core::Request, runtime::watcher::Event};

use crate::{
    Cell, Content, Error, Link, Manifest, ResourceDetails, ResourceKind, ResourceRow, Result,
    TableColumn,
    resources::time,
    table::{self, Selector, TableRow},
};

/// How many versions the details show. Helm itself keeps 10, unless someone
/// told it to keep more.
pub(crate) const MOST_REVISIONS: usize = 20;
/// How many Secrets to ask for at once.
const AT_ONCE: usize = 8;
/// A Secret is at most 1 MiB, but a small one can unpack to something huge.
const LARGEST: u64 = 64 * 1024 * 1024;

/// What the details of a release show.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    /// The newest first.
    pub revisions: Vec<Revision>,
    /// How many older ones there are.
    pub older: usize,
    /// What the newest revision consists of.
    pub resources: Vec<Link>,
}

/// One version of a release. Every upgrade and every rollback makes one.
#[derive(Clone, Debug, PartialEq)]
pub struct Revision {
    pub number: u64,
    /// A few words, such as `Deployed`.
    pub status: String,
    pub changed: Option<SystemTime>,
    /// With the version: `web 1.2.0`.
    pub chart: String,
    /// What Helm says about it.
    pub description: String,
}

impl Release {
    fn new(found: &Found) -> Self {
        let revisions = found.revisions.iter().map(|(number, stored)| Revision {
            number: *number,
            status: status_text(stored.text("/info/status")).to_owned(),
            changed: time(stored.text("/info/last_deployed")),
            chart: stored.chart(),
            description: stored.description(),
        });
        let objects = found.newest().map(Stored::objects).unwrap_or_default();
        let resources = objects.iter().filter_map(|object| {
            let text = |path: &str| object.pointer(path)?.as_str();
            let namespace = text("/metadata/namespace").unwrap_or(&found.namespace);
            let name = text("/metadata/name")?;
            Some(Link::new(
                text("/apiVersion")?,
                text("/kind")?,
                namespace,
                name,
            ))
        });
        Self {
            revisions: revisions.collect(),
            older: found.older,
            resources: resources.collect(),
        }
    }
}

/// In plain words, for the way Helm writes it.
pub(crate) fn status_text(status: &str) -> &str {
    match status {
        "deployed" => "Deployed",
        "superseded" => "Replaced",
        "failed" => "Failed",
        "uninstalled" => "Uninstalled",
        "uninstalling" => "Uninstalling",
        "pending-install" => "Installing",
        "pending-upgrade" => "Upgrading",
        "pending-rollback" => "Rolling back",
        _ => "Unknown",
    }
}

/// A release with its newest revisions.
pub(crate) struct Found {
    namespace: String,
    name: String,
    /// The newest first. Empty after it was deleted.
    revisions: Vec<(u64, Stored)>,
    older: usize,
}

/// What Helm keeps about one revision.
struct Stored(Value);

/// Leaves out what is in it, which can be passwords.
impl fmt::Debug for Stored {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stored").finish_non_exhaustive()
    }
}

impl Stored {
    fn read(secret: &Secret) -> Option<Self> {
        let encoded = secret.data.as_ref()?.get("release")?;
        // Kubernetes encodes the bytes of a Secret as base64, and Helm had
        // already done that itself.
        let encoded = str::from_utf8(&encoded.0).ok()?;
        let ByteString(bytes) = serde_json::from_value(encoded.into()).ok()?;
        // Very old versions of Helm didn't compress it.
        let release = if bytes.starts_with(&[0x1f, 0x8b]) {
            let mut unpacked = Vec::new();
            let mut reader = GzDecoder::new(&*bytes).take(LARGEST);
            reader.read_to_end(&mut unpacked).ok()?;
            serde_json::from_slice(&unpacked)
        } else {
            serde_json::from_slice(&bytes)
        };
        release.ok().map(Self)
    }

    /// Empty if there is no such text.
    fn text(&self, path: &str) -> &str {
        let text = self.0.pointer(path).and_then(Value::as_str);
        text.unwrap_or_default()
    }

    fn chart(&self) -> String {
        let name = self.text("/chart/metadata/name");
        let version = self.text("/chart/metadata/version");
        format!("{name} {version}").trim().to_owned()
    }

    /// What Helm says about it, on one line.
    fn description(&self) -> String {
        let words: Vec<_> = self.text("/info/description").split_whitespace().collect();
        // A list of one.
        words.join(" ").replace("1 error occurred: * ", "")
    }

    /// The resources that it consists of.
    fn objects(&self) -> Vec<Value> {
        self.try_objects().unwrap_or_default()
    }

    /// `None` if they can't be read.
    fn try_objects(&self) -> Option<Vec<Value>> {
        let documents = serde_saphyr::from_multiple::<Value>(self.text("/manifest"));
        let mut objects = Vec::new();
        for document in documents.ok()? {
            add_objects(document, &mut objects);
        }
        Some(objects)
    }
}

/// A list counts as what is in it. Otherwise a Secret could hide in one.
fn add_objects(mut document: Value, objects: &mut Vec<Value>) {
    let kind = document.get("kind").and_then(Value::as_str);
    let is_list = kind.is_some_and(|kind| kind.ends_with("List"));
    match document.get_mut("items").map(Value::take) {
        Some(Value::Array(items)) if is_list => {
            for item in items {
                add_objects(item, objects);
            }
        }
        items => {
            if let (Some(items), Some(place)) = (items, document.get_mut("items")) {
                *place = items;
            }
            if document.is_object() {
                objects.push(document);
            }
        }
    }
}

impl Found {
    pub fn key(&self) -> (String, String) {
        (self.namespace.clone(), self.name.clone())
    }

    fn newest(&self) -> Option<&Stored> {
        self.revisions.first().map(|(_, stored)| stored)
    }

    /// What a list shows, with the health.
    pub fn row(&self) -> ResourceRow {
        let nothing = Stored(Value::Null);
        let newest = self.newest().unwrap_or(&nothing);
        let number = self.revisions.first().map_or(0, |(number, _)| *number);
        let still_deployed = self.revisions.iter().skip(1).find_map(|(number, stored)| {
            (stored.text("/info/status") == "deployed").then_some(*number)
        });
        // In the form of a resource, because that is what a health is made of.
        let object = json!({
            "metadata": {
                "name": self.name,
                "namespace": self.namespace,
                "creationTimestamp": newest.text("/info/first_deployed"),
            },
            "status": newest.0.pointer("/info/status"),
            "changed": newest.0.pointer("/info/last_deployed"),
            "description": newest.description(),
            "revision": number,
            "deployed": still_deployed,
        });
        let changed = time(newest.text("/info/last_deployed"));
        let row = TableRow {
            columns: Arc::default(),
            cells: Vec::new(),
            object,
        };
        let mut row = ResourceRow::new(&row, &ResourceKind::release());
        row.columns = columns();
        row.cells = vec![
            Cell::Text(newest.chart()),
            Cell::Text(newest.text("/chart/metadata/appVersion").to_owned()),
            Cell::Text(number.to_string()),
            changed.map_or(Cell::Text(String::new()), Cell::Time),
        ];
        row
    }

    pub fn details(&self) -> ResourceDetails {
        ResourceDetails {
            row: self.row(),
            uid: String::new(),
            makers: Vec::new(),
            mentions: Vec::new(),
            labels: Vec::new(),
            annotations: Vec::new(),
            conditions: Vec::new(),
            content: Some(Content::Release(Release::new(self))),
            pods: None,
        }
    }

    /// Everything that it made, as YAML.
    pub fn manifest(&self) -> Manifest {
        match self.newest().and_then(Stored::try_objects) {
            Some(objects) => Manifest::of_all(objects),
            // Not the text itself, because nobody knows what to hide in it.
            None => Manifest::note("PodSight could not read what this release made."),
        }
    }

    /// The values that someone gave to Helm, as YAML.
    pub fn values(&self) -> Manifest {
        let values = self.newest().and_then(|stored| stored.0.get("config"));
        match values.and_then(Value::as_object) {
            Some(values) if !values.is_empty() => Manifest::of_values(values.clone().into()),
            _ => Manifest::note("No values were given to Helm. The chart uses its own."),
        }
    }
}

fn columns() -> Arc<[TableColumn]> {
    let column = |name: &str| TableColumn {
        name: name.to_owned(),
        is_number: name == "Revision",
        is_time: name == "Updated",
        is_extra: false,
    };
    ["Chart", "App version", "Revision", "Updated"]
        .map(column)
        .into()
}

/// Lists the releases in a namespace, or in all of them, and then follows
/// changes. With `name`, only that one. Each comes with at most `most` revisions.
pub(crate) fn follow(
    client: Client,
    namespace: Option<&str>,
    name: Option<&str>,
    most: usize,
) -> impl Stream<Item = Result<Event<Found>>> + Send + 'static {
    let labels = match name {
        Some(name) => format!("owner=helm,name={name}"),
        None => "owner=helm".to_owned(),
    };
    let path = Secret::url_path(&(), namespace);
    let secrets = table::follow(client.clone(), path, Selector::labels(labels), false);
    let follower = Follower {
        reader: Reader { client, most },
        secrets: secrets.boxed(),
        releases: BTreeMap::new(),
        is_listing: true,
        waiting: VecDeque::new(),
        news: VecDeque::new(),
    };
    stream::unfold(follower, |mut follower| async {
        let event = follower.next().await?;
        Some((event, follower))
    })
}

/// A namespace and a name.
type Key = (String, String);
/// The name of the Secret of each revision.
type Revisions = BTreeMap<u64, String>;

/// Asks for the Secrets themselves.
struct Reader {
    client: Client,
    most: usize,
}

struct Follower {
    reader: Reader,
    secrets: BoxStream<'static, Result<Event<TableRow>>>,
    releases: BTreeMap<Key, Revisions>,
    is_listing: bool,
    /// Those of the first list that still have to be read.
    waiting: VecDeque<Key>,
    news: VecDeque<Event<Found>>,
}

impl Follower {
    async fn next(&mut self) -> Option<Result<Event<Found>>> {
        loop {
            if let Some(event) = self.news.pop_front() {
                return Some(Ok(event));
            }
            let result = if self.waiting.is_empty() {
                let event = match self.secrets.next().await? {
                    Ok(event) => event,
                    Err(error) => return Some(Err(error)),
                };
                self.receive(event).await
            } else {
                self.read_waiting().await
            };
            if let Err(error) = result {
                return Some(Err(error));
            }
        }
    }

    /// A few at a time, so that whoever waits sees that there is progress.
    async fn read_waiting(&mut self) -> Result<()> {
        let count = self.waiting.len().min(AT_ONCE);
        let keys: Vec<_> = self.waiting.drain(..count).collect();
        let found = keys.iter().filter_map(|key| {
            let revisions = self.releases.get(key)?;
            Some(self.reader.read(key, revisions))
        });
        let found = try_join_all(found).await?.into_iter().flatten();
        self.news.extend(found.map(Event::InitApply));
        if self.waiting.is_empty() {
            self.news.push_back(Event::InitDone);
        }
        Ok(())
    }

    async fn receive(&mut self, event: Event<TableRow>) -> Result<()> {
        match event {
            Event::Init => {
                self.is_listing = true;
                self.releases.clear();
            }
            Event::InitApply(row) | Event::Apply(row) => {
                let Some((key, number, secret)) = place_of(&row) else {
                    return Ok(());
                };
                let revisions = self.releases.entry(key.clone()).or_default();
                revisions.insert(number, secret);
                let newer = revisions.range(number + 1..).count();
                // An upgrade also marks the one before it as replaced.
                if !self.is_listing && newer < self.reader.most {
                    let found = self.reader.read(&key, revisions).await?;
                    self.news.extend(found.map(Event::Apply));
                }
            }
            Event::InitDone => {
                self.is_listing = false;
                self.news.push_back(Event::Init);
                self.waiting = self.releases.keys().cloned().collect();
                if self.waiting.is_empty() {
                    self.news.push_back(Event::InitDone);
                }
            }
            Event::Delete(row) => {
                let Some((key, number, _)) = place_of(&row) else {
                    return Ok(());
                };
                let Some(revisions) = self.releases.get_mut(&key) else {
                    return Ok(());
                };
                revisions.remove(&number);
                if revisions.is_empty() {
                    self.releases.remove(&key);
                    let (namespace, name) = key;
                    self.news.push_back(Event::Delete(Found {
                        namespace,
                        name,
                        revisions: Vec::new(),
                        older: 0,
                    }));
                } else {
                    let found = self.reader.read(&key, revisions).await?;
                    self.news.extend(found.map(Event::Apply));
                }
            }
        }
        Ok(())
    }
}

impl Reader {
    /// `None` if it was deleted in the meantime. Then an event will say so.
    async fn read(&self, key: &Key, revisions: &Revisions) -> Result<Option<Found>> {
        let (namespace, name) = key;
        let newest = revisions.iter().rev().take(self.most);
        let stored = newest.map(async |(number, secret)| {
            let stored = self.get(namespace, secret).await?;
            Ok::<_, Error>(stored.map(|stored| (*number, stored)))
        });
        let stored = try_join_all(stored).await?;
        let stored: Vec<_> = stored.into_iter().flatten().collect();
        Ok((!stored.is_empty()).then(|| Found {
            namespace: namespace.clone(),
            name: name.clone(),
            revisions: stored,
            older: revisions.len().saturating_sub(self.most),
        }))
    }

    async fn get(&self, namespace: &str, name: &str) -> Result<Option<Stored>> {
        let request = Request::new(Secret::url_path(&(), Some(namespace)));
        let request = request.get(name, &Default::default());
        let request = request.map_err(kube::Error::BuildRequest)?;
        // `Client::request` would log an answer that it can't read.
        let text = match self.client.request_text(request).await.map_err(Error::from) {
            Ok(text) => text,
            Err(error) if error.is_status(404) => return Ok(None),
            Err(error) => return Err(error),
        };
        let secret = serde_json::from_str(&text).map_err(|_| Error::UnknownAnswer)?;
        // One that can't be read should not hide the others.
        Ok(Some(Stored::read(&secret).unwrap_or(Stored(Value::Null))))
    }
}

/// Which revision of what release a Secret is, and its own name.
fn place_of(row: &TableRow) -> Option<(Key, u64, String)> {
    let labels = row.object.pointer("/metadata/labels")?;
    let label = |name: &str| labels.get(name)?.as_str();
    let secret = row.metadata("name")?;
    // Anyone can add the same labels to something else.
    let is_release = secret.starts_with("sh.helm.release.");
    let key = (
        row.metadata("namespace")?.to_owned(),
        label("name")?.to_owned(),
    );
    let number = label("version")?.parse().ok()?;
    is_release.then(|| (key, number, secret.to_owned()))
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::{Compression, write::GzEncoder};

    use super::*;

    const MANIFEST: &str = r#"---
# Source: web/templates/secret.yaml
apiVersion: v1
kind: Secret
metadata:
  name: login
stringData:
  password: from-the-chart
---
apiVersion: v1
kind: List
items:
  - apiVersion: v1
    kind: Secret
    metadata: { name: hidden-in-a-list, namespace: other }
    data: { key: aW4tYS1saXN0 }
---
apiVersion: apps/v1
kind: Deployment
metadata: { name: web }
spec: { template: { spec: { containers: [{ name: app, env: [{ name: TOKEN, value: in-the-env }] }] } } }
"#;

    fn stored(status: &str) -> Value {
        json!({
            "name": "web",
            "info": {
                "status": status,
                "first_deployed": "2026-01-01T10:00:00.5+01:00",
                "last_deployed": "2026-01-02T10:00:00.5+01:00",
                "description": "Upgrade complete",
            },
            "chart": { "metadata": { "name": "web", "version": "1.2.0", "appVersion": "3.4" } },
            "config": { "login": { "password": "given-to-helm" }, "ports": [80] },
            "manifest": MANIFEST,
        })
    }

    fn found(statuses: &[&str]) -> Found {
        let count = statuses.len() as u64;
        let revisions = statuses.iter().zip(0..);
        Found {
            namespace: "shop".to_owned(),
            name: "web".to_owned(),
            revisions: revisions
                .map(|(status, place)| (count - place, Stored(stored(status))))
                .collect(),
            older: 0,
        }
    }

    /// The way Helm stores it, and then Kubernetes.
    fn secret(bytes: &[u8]) -> Secret {
        let once = serde_json::to_value(ByteString(bytes.to_vec())).expect("base64");
        let once = once.as_str().expect("text").as_bytes().to_vec();
        let twice = json!({ "data": { "release": ByteString(once) } });
        serde_json::from_value(twice).expect("a Secret")
    }

    #[test]
    fn reads_what_helm_stores() {
        let text = stored("deployed").to_string();
        let mut packed = GzEncoder::new(Vec::new(), Compression::default());
        packed.write_all(text.as_bytes()).expect("packed");
        for bytes in [packed.finish().expect("packed"), text.into_bytes()] {
            let stored = Stored::read(&secret(&bytes)).expect("a release");
            assert_eq!(stored.chart(), "web 1.2.0");
        }
        for broken in [&b"\x1f\x8bnot really"[..], b"{", b""] {
            assert!(Stored::read(&secret(broken)).is_none());
        }
    }

    #[test]
    fn a_row_says_what_is_installed() {
        let row = found(&["deployed", "superseded"]).row();
        assert_eq!((&*row.namespace, &*row.name), ("shop", "web"));
        let now = time("2026-01-04T09:00:01Z").expect("a time");
        let cells: Vec<_> = row.cells.iter().map(|cell| cell.text(now)).collect();
        assert_eq!(cells, ["web 1.2.0", "3.4", "2", "2d"]);
        assert_eq!(row.age(now).as_deref(), Some("3d"));
        assert_eq!(row.status.expect("a status").text, "Deployed");
    }

    #[test]
    fn details_link_to_what_it_made() {
        let release = Release::new(&found(&["failed", "deployed"]));
        let revisions: Vec<_> = release
            .revisions
            .iter()
            .map(|it| (it.number, &*it.status))
            .collect();
        assert_eq!(revisions, [(2, "Failed"), (1, "Deployed")]);
        let expected = [
            Link::new("v1", "Secret", "shop", "login"),
            Link::new("v1", "Secret", "other", "hidden-in-a-list"),
            Link::new("apps/v1", "Deployment", "shop", "web"),
        ];
        assert_eq!(release.resources, expected);
    }

    #[test]
    fn a_failure_is_one_sentence() {
        let mut found = found(&["failed"]);
        let description = "Release \"web\" failed: 1 error occurred:\n\t* it is invalid\n\n";
        found.revisions[0].1.0["info"]["description"] = description.into();
        let release = Release::new(&found);
        let expected = "Release \"web\" failed: it is invalid";
        assert_eq!(release.revisions[0].description, expected);
    }

    #[test]
    fn passwords_are_hidden() {
        let found = found(&["deployed"]);
        let passwords = ["from-the-chart", "aW4tYS1saXN0", "in-the-env"];
        let manifest = found.manifest();
        for password in passwords {
            assert!(!manifest.yaml(false).contains(password), "{password}");
            assert!(manifest.yaml(true).contains(password), "{password}");
        }
        let values = found.values();
        assert!(values.has_hidden_values());
        let hidden = "login:\n  password: ••••••••\nports:\n- ••••••••\n";
        assert_eq!(values.yaml(false), hidden);
        assert!(values.yaml(true).contains("given-to-helm"));
        let printed = format!("{:?} {:?}", found.details(), found.revisions);
        for password in passwords.iter().chain(&["given-to-helm"]) {
            assert!(!printed.contains(password), "{password}");
        }
    }

    #[test]
    fn what_cannot_be_read_is_not_shown() {
        let mut found = found(&["deployed"]);
        found.revisions[0].1.0["manifest"] = "a: [secret-text".into();
        found.revisions[0].1.0["config"] = Value::Null;
        assert!(!found.manifest().yaml(true).contains("secret-text"));
        assert!(!found.manifest().has_hidden_values());
        assert!(found.values().yaml(false).starts_with("# No values"));
    }
}
