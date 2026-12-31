//! What the details show about the kinds that are more than their columns.

use std::{
    collections::BTreeMap,
    fmt,
    sync::Arc,
    time::{Duration, SystemTime},
};

use k8s_openapi::{ByteString, serde_json::Value};

use crate::{Explanation, Health, PodRow, Release, ResourceKind, ResourceRef, ResourceRow};

/// How long a cloud may take to make a load balancer.
const LOAD_BALANCER: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Service(Service),
    Ingress(Ingress),
    /// Of a ConfigMap or a Secret.
    Entries(Vec<Entry>),
    Release(Release),
}

impl Content {
    pub(crate) fn of(kind: &ResourceKind, object: &Value) -> Option<Self> {
        Some(match &*kind.key() {
            "services" => Self::Service(Service::new(object)),
            "ingresses.networking.k8s.io" => Self::Ingress(Ingress::new(object)),
            "configmaps" => Self::Entries(entries(object, false)),
            "secrets" => Self::Entries(entries(object, true)),
            _ => return None,
        })
    }
}

/// Which pods a resource is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PodFilter {
    /// `None` for all of them.
    pub(crate) namespace: Option<String>,
    /// The way Kubernetes wants it, such as `app=web,tier in (a,b)`.
    pub(crate) labels: Option<String>,
    pub(crate) node: Option<String>,
}

impl PodFilter {
    pub(crate) fn of(kind: &ResourceKind, object: &Value) -> Option<Self> {
        let metadata = |field: &str| {
            let value = object.get("metadata")?.get(field)?.as_str()?;
            Some(value.to_owned())
        };
        let selector = object.pointer("/spec/selector");
        let labels = match &*kind.key() {
            "nodes" => {
                return Some(Self {
                    namespace: None,
                    labels: None,
                    node: Some(metadata("name")?),
                });
            }
            "services" => pairs(selector),
            _ if kind.is_workload() => {
                let selector = selector?;
                let mut labels = pairs(selector.get("matchLabels"));
                let rules = selector.get("matchExpressions").and_then(Value::as_array);
                labels.extend(rules.into_iter().flatten().filter_map(rule));
                labels
            }
            _ => return None,
        };
        // Without any, this would be about all pods.
        (!labels.is_empty()).then_some(Self {
            namespace: Some(metadata("namespace")?),
            labels: Some(labels.join(",")),
            node: None,
        })
    }
}

fn pairs(labels: Option<&Value>) -> Vec<String> {
    let labels = labels.and_then(Value::as_object).into_iter().flatten();
    // The order of an object in JSON has no meaning.
    let labels: BTreeMap<_, _> = labels
        .filter_map(|(name, value)| Some((name, value.as_str()?)))
        .collect();
    let labels = labels.into_iter();
    labels
        .map(|(name, value)| format!("{name}={value}"))
        .collect()
}

fn rule(rule: &Value) -> Option<String> {
    let name = rule.get("key")?.as_str()?;
    let values = rule.get("values").and_then(Value::as_array);
    let values: Vec<_> = values
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let values = values.join(",");
    Some(match rule.get("operator")?.as_str()? {
        "In" => format!("{name} in ({values})"),
        "NotIn" => format!("{name} notin ({values})"),
        "Exists" => name.to_owned(),
        "DoesNotExist" => format!("!{name}"),
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    /// From where it can be used, in sentences.
    pub reach: Vec<String>,
    pub ports: Vec<ServicePort>,
    /// The labels of its pods. Empty if something else says where it leads.
    labels: Vec<String>,
    waits_for_address: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ServicePort {
    pub port: u16,
    pub is_tcp: bool,
    /// The port of the pods, by number or by name.
    pub target: String,
    /// Such as `http, TCP`.
    pub about: String,
}

impl Service {
    fn new(object: &Value) -> Self {
        let text = |path: &str| object.pointer(path).and_then(Value::as_str);
        let list = |path: &str| {
            let list = object.pointer(path).and_then(Value::as_array);
            list.into_iter().flatten()
        };
        let name = text("/metadata/name").unwrap_or_default();
        let namespace = text("/metadata/namespace").unwrap_or_default();
        let kind = text("/spec/type").unwrap_or("ClusterIP");
        let mut reach = vec![match text("/spec/externalName") {
            Some(other) if kind == "ExternalName" => format!("It is another name for {other}."),
            _ if text("/spec/clusterIP") == Some("None") => {
                format!("Inside the cluster, {name}.{namespace} leads straight to its pods.")
            }
            _ => format!(
                "Inside the cluster, at {name}.{namespace}. Pods in the same namespace can use \
                just {name}."
            ),
        }];
        let node_ports = list("/spec/ports").filter_map(|port| port.get("nodePort")?.as_u64());
        for port in node_ports.filter(|port| *port > 0) {
            reach.push(format!("On port {port} of every node."));
        }
        let addresses: Vec<_> = list("/status/loadBalancer/ingress")
            .filter_map(|it| it.get("hostname").or_else(|| it.get("ip"))?.as_str())
            .collect();
        for address in &addresses {
            reach.push(format!("From outside, at {address}."));
        }
        Self {
            reach,
            ports: list("/spec/ports").filter_map(ServicePort::new).collect(),
            labels: pairs(object.pointer("/spec/selector")),
            waits_for_address: kind == "LoadBalancer" && addresses.is_empty(),
        }
    }

    pub(crate) fn explain(
        &self,
        created: Option<SystemTime>,
        pods: Option<&[Arc<PodRow>]>,
        now: SystemTime,
    ) -> Option<Explanation> {
        let explain = |title: &str, cause: String, next_step: &str| {
            Some(Explanation {
                title: title.to_owned(),
                cause,
                next_step: next_step.to_owned(),
                logs: None,
            })
        };
        if let Some(pods) = pods.filter(|_| !self.labels.is_empty()) {
            if pods.is_empty() {
                let labels = self.labels.join(" and ");
                return explain(
                    "No pods belong to this Service",
                    format!(
                        "It sends traffic to pods with the label {labels}, and no pod in this \
                        namespace has that. So nothing answers."
                    ),
                    "Compare that with the labels of the pods it is meant for. They have to be \
                    exactly the same.",
                );
            }
            let health = || pods.iter().map(|pod| pod.health(now));
            let is_any_ready = health().any(|health| health == Health::Healthy);
            if !is_any_ready && health().any(|health| health == Health::NeedsAttention) {
                return explain(
                    "None of its pods is ready",
                    "Kubernetes only sends traffic to pods that are ready. So nothing answers."
                        .to_owned(),
                    "Look at its pods. Their details say what is wrong.",
                );
            }
        }
        let is_late = created.is_some_and(|created| {
            let age = now.duration_since(created).unwrap_or_default();
            age > LOAD_BALANCER
        });
        if self.waits_for_address && is_late {
            return explain(
                "It has no address outside the cluster",
                "This Service asks for a load balancer, and nothing has made one. Clouds do that. \
                A cluster on your own computer usually has nothing that does."
                    .to_owned(),
                "In a cloud, look at the events of this Service. Elsewhere, install something that \
                makes load balancers, or use the type NodePort.",
            );
        }
        None
    }
}

impl ServicePort {
    fn new(port: &Value) -> Option<Self> {
        let number = u16::try_from(port.get("port")?.as_u64()?).ok()?;
        let protocol = port.get("protocol").and_then(Value::as_str);
        let about = ["name", "protocol"].into_iter();
        let about = about.filter_map(|field| port.get(field)?.as_str());
        Some(Self {
            port: number,
            is_tcp: protocol.is_none_or(|protocol| protocol == "TCP"),
            target: port.get("targetPort").map_or(number.to_string(), plain),
            about: about.collect::<Vec<_>>().join(", "),
        })
    }
}

/// A port is a number or a name.
fn plain(value: &Value) -> String {
    let text = value.as_str().map(str::to_owned);
    text.unwrap_or_else(|| value.to_string())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ingress {
    pub routes: Vec<Route>,
}

/// Where an Ingress sends requests.
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    /// Such as `https://shop.example.com/cart`.
    pub address: String,
    pub is_exact: bool,
    pub service: Option<ResourceRef>,
    /// The port of the Service, or the name of something else.
    pub target: String,
}

impl Ingress {
    fn new(object: &Value) -> Self {
        let list = |value: &Value, path: &str| {
            let list = value.pointer(path).and_then(Value::as_array);
            list.cloned().unwrap_or_default()
        };
        let namespace = object.pointer("/metadata/namespace");
        let namespace = namespace.and_then(Value::as_str).unwrap_or_default();
        let encrypted = list(object, "/spec/tls");
        let encrypted: Vec<_> = encrypted.iter().flat_map(|it| list(it, "/hosts")).collect();
        let mut routes = Vec::new();
        for rule in list(object, "/spec/rules") {
            let host = rule.get("host").and_then(Value::as_str);
            let scheme = match host {
                Some(host) if encrypted.iter().any(|it| it == host) => "https",
                _ => "http",
            };
            let host = host.map_or("any host".to_owned(), |host| format!("{scheme}://{host}"));
            for path in list(&rule, "/http/paths") {
                let (service, target) = backend(path.get("backend"), namespace);
                let place = path.get("path").and_then(Value::as_str).unwrap_or("/");
                routes.push(Route {
                    address: format!("{host}{place}"),
                    is_exact: path.get("pathType").and_then(Value::as_str) == Some("Exact"),
                    service,
                    target,
                });
            }
        }
        if let Some(other) = object.pointer("/spec/defaultBackend") {
            let (service, target) = backend(Some(other), namespace);
            routes.push(Route {
                address: "Everything else".to_owned(),
                is_exact: false,
                service,
                target,
            });
        }
        Self { routes }
    }

    /// Whether the Service that a request is sent to is not there.
    pub fn is_missing(route: &Route, services: &[Arc<ResourceRow>]) -> bool {
        let service = route.service.as_ref();
        service.is_some_and(|service| services.iter().all(|other| other.name != service.name))
    }

    pub(crate) fn explain(&self, services: &[Arc<ResourceRow>]) -> Option<Explanation> {
        let mut routes = self.routes.iter();
        let route = routes.find(|route| Self::is_missing(route, services))?;
        let name = &route.service.as_ref()?.name;
        Some(Explanation {
            title: format!("The Service “{name}” does not exist"),
            cause: format!(
                "Requests for {} are sent to it, so they fail.",
                lower_first(&route.address)
            ),
            next_step: "Create that Service in this namespace, or change the Ingress to the name \
                of another one."
                .to_owned(),
            logs: None,
        })
    }
}

fn lower_first(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().map(|first| first.to_ascii_lowercase());
    first.into_iter().chain(letters).collect()
}

/// The Service, if it is one, and what else there is to say.
fn backend(backend: Option<&Value>, namespace: &str) -> (Option<ResourceRef>, String) {
    let text = |path: &str| {
        let value = backend?.pointer(path)?;
        Some(plain(value))
    };
    if let Some(name) = text("/service/name") {
        let port = text("/service/port/number").or_else(|| text("/service/port/name"));
        let service = ResourceRef::new(ResourceKind::service(), namespace, &name);
        let target = port.map_or(String::new(), |port| format!("port {port}"));
        return (Some(service), target);
    }
    let other = [text("/resource/kind"), text("/resource/name")];
    let other: Vec<_> = other.into_iter().flatten().collect();
    (None, other.join(" "))
}

/// One value of a ConfigMap or a Secret.
#[derive(Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// Only show it when the user asks for this one.
    pub is_secret: bool,
    bytes: Arc<[u8]>,
}

/// Leaves out the value.
impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl Entry {
    /// In bytes.
    pub fn size(&self) -> usize {
        self.bytes.len()
    }

    /// The value, if it is something that can be read.
    pub fn text(&self) -> Option<&str> {
        let text = str::from_utf8(&self.bytes).ok()?;
        let is_strange = |it: char| it.is_control() && !matches!(it, '\n' | '\r' | '\t');
        (!text.contains(is_strange)).then_some(text)
    }
}

fn entries(object: &Value, is_secret: bool) -> Vec<Entry> {
    let fields = |field: &str| {
        let fields = object.get(field).and_then(Value::as_object);
        fields.into_iter().flatten()
    };
    let encoded = if is_secret { "data" } else { "binaryData" };
    let decode = |value: &Value| {
        let bytes = k8s_openapi::serde_json::from_value::<ByteString>(value.clone());
        // It is always valid, because Kubernetes checks it.
        bytes.map(|bytes| bytes.0).unwrap_or_default()
    };
    let mut entries: Vec<_> = fields(encoded)
        .map(|(name, value)| (name, decode(value)))
        .collect();
    if !is_secret {
        let plain = fields("data").map(|(name, value)| {
            let text = value.as_str().unwrap_or_default();
            (name, text.as_bytes().to_vec())
        });
        entries.extend(plain);
    }
    entries.sort();
    let entries = entries.into_iter().map(|(name, bytes)| Entry {
        name: name.clone(),
        is_secret,
        bytes: bytes.into(),
    });
    entries.collect()
}

#[cfg(test)]
mod tests {
    use k8s_openapi::{api::core::v1::Pod, serde_json::json};

    use super::*;
    use crate::table;

    fn kind(plural: &str, group: &str) -> ResourceKind {
        ResourceKind::new(group, "v1", plural, "", true)
    }

    fn service(spec: Value, status: Value) -> Service {
        Service::new(&json!({
            "metadata": { "name": "web", "namespace": "shop" }, "spec": spec, "status": status,
        }))
    }

    fn pod(phase: &str) -> Arc<PodRow> {
        let is_ready = if phase == "Running" { "True" } else { "False" };
        let pod = json!({ "status": {
            "phase": phase, "conditions": [{ "type": "Ready", "status": is_ready }],
        } });
        let pod: Pod = k8s_openapi::serde_json::from_value(pod).expect("a pod");
        Arc::new(PodRow::new(&pod))
    }

    #[test]
    fn filters_are_written_like_kubernetes_wants_them() {
        let filter = |plural: &str, group: &str, selector: Value| {
            let object = json!({
                "metadata": { "name": "web", "namespace": "shop" }, "spec": { "selector": selector },
            });
            PodFilter::of(&kind(plural, group), &object)
        };
        let labels = |filter: Option<PodFilter>| filter.and_then(|filter| filter.labels);
        assert_eq!(
            labels(filter("services", "", json!({ "b": "2", "a": "1" }))).as_deref(),
            Some("a=1,b=2")
        );
        let rules = json!({ "matchLabels": { "app": "web" }, "matchExpressions": [
            { "key": "tier", "operator": "In", "values": ["a", "b"] },
            { "key": "old", "operator": "DoesNotExist" },
        ] });
        assert_eq!(
            labels(filter("deployments", "apps", rules)).as_deref(),
            Some("app=web,tier in (a,b),!old")
        );
        // It would stand for every pod there is.
        assert_eq!(filter("services", "", json!(null)), None);
        let node = filter("nodes", "", json!(null)).expect("a filter");
        assert_eq!(node.node.as_deref(), Some("web"));
        assert_eq!(node.namespace, None);
    }

    #[test]
    fn a_service_says_from_where_it_can_be_used() {
        let ports =
            json!([{ "port": 80, "targetPort": "http", "nodePort": 30080, "protocol": "TCP" }]);
        let address = json!({ "loadBalancer": { "ingress": [{ "ip": "203.0.113.7" }] } });
        let public = service(json!({ "type": "LoadBalancer", "ports": ports }), address);
        assert_eq!(
            public.reach[1..],
            [
                "On port 30080 of every node.",
                "From outside, at 203.0.113.7."
            ]
        );
        assert_eq!(public.ports[0].target, "http");
        let alias = json!({ "type": "ExternalName", "externalName": "db.example.com" });
        let alias = service(alias, json!({}));
        assert_eq!(alias.reach, ["It is another name for db.example.com."]);
    }

    #[test]
    fn a_service_needs_a_pod_that_is_ready() {
        let now = SystemTime::now();
        let web = service(json!({ "selector": { "app": "web" } }), json!({}));
        let title = |pods: Option<&[Arc<PodRow>]>| {
            let explanation = web.explain(None, pods, now);
            explanation.map(|explanation| explanation.title)
        };
        assert_eq!(title(None), None, "not known yet");
        assert_eq!(
            title(Some(&[])).as_deref(),
            Some("No pods belong to this Service")
        );
        assert_eq!(title(Some(&[pod("Failed"), pod("Running")])), None);
        assert_eq!(
            title(Some(&[pod("Failed")])).as_deref(),
            Some("None of its pods is ready")
        );
        // Someone else decides where this one leads.
        let manual = service(json!({}), json!({}));
        assert_eq!(manual.explain(None, Some(&[]), now), None);
    }

    #[test]
    fn a_load_balancer_may_take_a_while() {
        let now = SystemTime::now();
        let public = service(json!({ "type": "LoadBalancer" }), json!({}));
        let after = |minutes: u64| {
            let created = now - Duration::from_secs(minutes * 60);
            public.explain(Some(created), None, now)
        };
        assert_eq!(after(2), None);
        assert!(after(10).is_some());
    }

    #[test]
    fn an_ingress_names_the_service_that_is_missing() {
        let to = |name: &str| json!({ "service": { "name": name, "port": { "number": 80 } } });
        let ingress = Ingress::new(&json!({ "spec": {
            "tls": [{ "hosts": ["shop.example.com"] }],
            "rules": [{ "host": "shop.example.com", "http": { "paths": [
                { "path": "/", "pathType": "Prefix", "backend": to("web") },
                { "path": "/old", "pathType": "Exact", "backend": to("gone") },
            ] } }],
            "defaultBackend": to("web"),
        } }));
        let routes = &ingress.routes;
        let shown: Vec<_> = routes
            .iter()
            .map(|it| {
                let service = it.service.as_ref().expect("a Service");
                (&*it.address, &*service.name)
            })
            .collect();
        assert_eq!(routes[0].target, "port 80");
        assert_eq!(
            shown,
            [
                ("https://shop.example.com/", "web"),
                ("https://shop.example.com/old", "gone"),
                ("Everything else", "web"),
            ]
        );
        let object = json!({ "metadata": { "name": "web" } });
        let web = ResourceRow::new(&table::row(&[], object), &kind("services", ""));
        let explanation = ingress.explain(&[Arc::new(web)]).expect("a problem");
        assert_eq!(explanation.title, "The Service “gone” does not exist");
        assert!(explanation.cause.contains("https://shop.example.com/old"));
    }

    #[test]
    fn values_can_be_read_but_are_never_printed() {
        let secret = json!({ "data": { "password": "aHVudGVyMg==", "key": "AAE=" } });
        let secret = entries(&secret, true);
        assert_eq!(secret[0].name, "key");
        assert_eq!((secret[0].size(), secret[0].text()), (2, None));
        assert_eq!(secret[1].text(), Some("hunter2"));
        let printed = format!("{:?}", Content::Entries(secret));
        assert!(printed.contains("password"), "{printed}");
        assert!(!printed.contains("hunter2") && !printed.contains("aHVu"));

        let config = json!({ "data": { "b": "1\n2" }, "binaryData": { "a": "AAE=" } });
        let config = entries(&config, false);
        assert_eq!(config[0].text(), None);
        assert_eq!(config[1].text(), Some("1\n2"));
    }
}
