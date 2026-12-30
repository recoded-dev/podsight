//! How much CPU and memory pods use.
//!
//! The numbers come from Kubernetes' metrics API. It is optional: most
//! clusters get it from an add-on called metrics-server. It can't be watched,
//! so this is the one thing that PodSight asks for again and again.

use std::{sync::Arc, time::Duration};

use kube::{
    Api, Client, ResourceExt,
    api::ListParams,
    core::{ApiResource, DynamicObject},
};
use tokio::{
    runtime::Runtime,
    sync::watch::{Sender, channel},
    time::{sleep, timeout},
};

use crate::{
    Error, Result, Watch, WatchState, WatchedList,
    watch::{REFUSALS, RETRY_SECONDS},
};

/// metrics-server measures every 15 seconds, so asking more often is useless.
const PACE: Duration = Duration::from_secs(15);
/// How often to look whether a cluster has started to measure.
const SLOW_PACE: Duration = Duration::from_secs(60);

/// What something uses at the moment.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    /// In cores: 0.5 is half of the time of one.
    pub cpu: f64,
    /// In bytes.
    pub memory: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PodUsage {
    pub namespace: String,
    pub name: String,
    /// By the name of the container. Only has those that run.
    containers: Vec<(String, Usage)>,
}

impl PodUsage {
    pub(crate) fn new(object: &DynamicObject) -> Self {
        let containers = object.data["containers"].as_array().into_iter().flatten();
        let containers = containers.filter_map(|container| {
            let amount = |of: &str| quantity(container["usage"][of].as_str()?);
            let usage = Usage {
                cpu: amount("cpu")?,
                memory: amount("memory")?,
            };
            Some((container["name"].as_str()?.to_owned(), usage))
        });
        Self {
            namespace: object.namespace().unwrap_or_default(),
            name: object.name_any(),
            containers: containers.collect(),
        }
    }

    /// Of all containers together. Missing if none of them is measured.
    pub fn total(&self) -> Option<Usage> {
        let usages = self.containers.iter().map(|(_, usage)| *usage);
        usages.reduce(|a, b| Usage {
            cpu: a.cpu + b.cpu,
            memory: a.memory + b.memory,
        })
    }

    pub fn container(&self, name: &str) -> Option<Usage> {
        let mut containers = self.containers.iter();
        containers
            .find(|(of, _)| of == name)
            .map(|(_, usage)| *usage)
    }
}

/// Reads an amount the way Kubernetes writes it: `250m` is a quarter, `64Mi`
/// is 64 times 1024².
pub fn quantity(text: &str) -> Option<f64> {
    let is_unit = |letter: char| letter.is_ascii_alphabetic();
    // Such as `1e3`. A single `E` is a unit.
    if let Ok(number) = text.parse::<f64>() {
        return number.is_finite().then_some(number);
    }
    let (number, unit) = text.split_at(text.find(is_unit)?);
    let factor = match unit {
        "n" => 1e-9,
        "u" => 1e-6,
        "m" => 1e-3,
        "k" => 1e3,
        "M" => 1e6,
        "G" => 1e9,
        "T" => 1e12,
        "P" => 1e15,
        "E" => 1e18,
        "Ki" => 1024_f64,
        "Mi" => 1024_f64.powi(2),
        "Gi" => 1024_f64.powi(3),
        "Ti" => 1024_f64.powi(4),
        "Pi" => 1024_f64.powi(5),
        "Ei" => 1024_f64.powi(6),
        _ => return None,
    };
    Some(number.parse::<f64>().ok()? * factor)
}

/// Follows what the pods in a namespace use, or in all of them. With `pod`,
/// only asks for that one.
///
/// While the cluster doesn't measure, the state is `Reconnecting` with an
/// explanation, because that can change at any time.
pub(crate) fn follow(
    runtime: &Runtime,
    client: Client,
    namespace: Option<&str>,
    pod: Option<&str>,
    limit: Duration,
) -> Watch<PodUsage> {
    let kind = ApiResource {
        group: "metrics.k8s.io".to_owned(),
        version: "v1beta1".to_owned(),
        api_version: "metrics.k8s.io/v1beta1".to_owned(),
        kind: "PodMetrics".to_owned(),
        plural: "pods".to_owned(),
    };
    let api = match namespace {
        Some(namespace) => Api::namespaced_with(client, namespace, &kind),
        None => Api::all_with(client, &kind),
    };
    let (sender, lists) = channel(WatchedList {
        items: Vec::new(),
        state: WatchState::Loading,
    });
    let pod = pod.map(str::to_owned);
    Watch {
        lists,
        task: runtime.spawn(run(api, pod, limit, sender)),
    }
}

async fn run(
    api: Api<DynamicObject>,
    pod: Option<String>,
    limit: Duration,
    sender: Sender<WatchedList<PodUsage>>,
) {
    let mut was_live = false;
    let mut failures = 0;
    loop {
        let answer = timeout(limit, ask(&api, pod.as_deref())).await;
        let answer = answer.unwrap_or(Err(Error::ServerTimeout(limit)));
        let error = match answer {
            Ok(items) => {
                was_live = true;
                failures = 0;
                let state = WatchState::Live;
                sender.send_replace(WatchedList { items, state });
                sleep(PACE).await;
                continue;
            }
            Err(error) => error,
        };
        failures += 1;
        let refused = matches!(error, Error::Forbidden(_) | Error::Unauthorized);
        let is_final = error.is_login() || refused && (!was_live || failures >= REFUSALS);
        // Many clusters don't measure, so that is nothing to warn about.
        tracing::debug!(%error, failures, is_final, "could not read usage");
        // Old numbers look like new ones, so they don't stay.
        let message = error.to_string();
        sender.send_replace(WatchedList {
            items: Vec::new(),
            state: if is_final {
                WatchState::Stopped { message }
            } else {
                WatchState::Reconnecting { message }
            },
        });
        if is_final {
            return;
        }
        sleep(if matches!(error, Error::NotMeasured) {
            SLOW_PACE
        } else {
            Duration::from_secs(RETRY_SECONDS[(failures - 1).min(RETRY_SECONDS.len() - 1)])
        })
        .await;
    }
}

async fn ask(api: &Api<DynamicObject>, pod: Option<&str>) -> Result<Vec<Arc<PodUsage>>> {
    let answer = match pod {
        Some(name) => api.get(name).await.map(|object| vec![object]),
        None => {
            let list = api.list(&ListParams::default()).await;
            list.map(|list| list.items)
        }
    };
    let error = match answer {
        Ok(objects) => {
            let usages = objects.iter().map(|object| Arc::new(PodUsage::new(object)));
            return Ok(usages.collect());
        }
        Err(error) => error,
    };
    match &error {
        // The API exists, but knows nothing about this pod yet.
        kube::Error::Api(status) if status.code == 404 && status.reason == "NotFound" => {
            Ok(Vec::new())
        }
        // There is no such API, or what should answer isn't running.
        kube::Error::Api(status) if matches!(status.code, 404 | 503) => Err(Error::NotMeasured),
        kube::Error::Api(status) if status.code == 403 => Err(Error::Forbidden(
            "see how much CPU and memory pods use".to_owned(),
        )),
        _ => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use k8s_openapi::serde_json::{from_value, json};

    use super::*;

    #[test]
    fn amounts_are_read_the_way_kubernetes_writes_them() {
        assert_eq!(quantity("0"), Some(0.));
        assert_eq!(quantity("2"), Some(2.));
        assert_eq!(quantity("0.5"), Some(0.5));
        assert_eq!(quantity("250m"), Some(0.25));
        assert_eq!(quantity("1500000000n"), Some(1.5));
        assert_eq!(quantity("64Mi"), Some(67_108_864.));
        assert_eq!(quantity("1.5Gi"), Some(1_610_612_736.));
        assert_eq!(quantity("1G"), Some(1e9));
        assert_eq!(quantity("1e3"), Some(1e3));
        assert_eq!(quantity("1E"), Some(1e18));
        for wrong in ["", "Mi", "12Xi", "inf", "NaN", "m5"] {
            assert_eq!(quantity(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_pod_uses_what_its_containers_use() {
        let object = from_value::<DynamicObject>(json!({
            "metadata": { "name": "web", "namespace": "shop" },
            "containers": [
                { "name": "app", "usage": { "cpu": "250m", "memory": "64Mi" } },
                { "name": "proxy", "usage": { "cpu": "500m", "memory": "32Mi" } },
                { "name": "odd", "usage": {} },
            ],
        }));
        let usage = PodUsage::new(&object.expect("valid"));
        let mebibytes = |count: f64| count * 1024. * 1024.;
        let total = usage.total().expect("measured");
        assert_eq!((total.cpu, total.memory), (0.75, mebibytes(96.)));
        let proxy = usage.container("proxy").expect("measured");
        assert_eq!((proxy.cpu, proxy.memory), (0.5, mebibytes(32.)));
        assert_eq!(usage.container("odd"), None);

        let nothing = from_value::<DynamicObject>(json!({ "metadata": { "name": "web" } }));
        assert_eq!(PodUsage::new(&nothing.expect("valid")).total(), None);
    }
}
