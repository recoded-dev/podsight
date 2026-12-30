//! What is in each namespace, all together.

use std::{collections::HashMap, sync::Arc, time::SystemTime};

use crate::{PodRow, PodUsage, Usage};

/// Of the pods in one namespace.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Totals {
    pub pods: usize,
    pub needs_attention: usize,
    /// Of those that are measured. Missing if there are none.
    pub usage: Option<Usage>,
}

/// By namespace. Those without pods are left out.
pub fn totals(
    pods: &[Arc<PodRow>],
    usages: &[Arc<PodUsage>],
    now: SystemTime,
) -> HashMap<String, Totals> {
    let mut all = HashMap::<_, Totals>::new();
    for pod in pods {
        let totals = all.entry(pod.namespace.clone()).or_default();
        totals.pods += 1;
        totals.needs_attention += usize::from(pod.needs_attention(now));
    }
    for pod in usages {
        // A pod can be gone from one list before the other.
        if let (Some(totals), Some(usage)) = (all.get_mut(&pod.namespace), pod.total()) {
            let sum = totals.usage.get_or_insert_default();
            sum.cpu += usage.cpu;
            sum.memory += usage.memory;
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use k8s_openapi::{
        api::core::v1::Pod,
        serde_json::{self, json},
    };

    use super::*;

    #[test]
    fn pods_are_counted_by_namespace() {
        let pod = |namespace: &str, name: &str, reason: &str| {
            let pod = json!({
                "metadata": { "namespace": namespace, "name": name },
                "status": { "phase": "Running", "containerStatuses": [{
                    "name": "app", "image": "", "imageID": "", "ready": false, "restartCount": 0,
                    "state": { "waiting": { "reason": reason } },
                }] },
            });
            let pod: Pod = serde_json::from_value(pod).expect("a pod");
            Arc::new(PodRow::new(&pod))
        };
        let usage = |namespace: &str, name: &str| {
            let object = json!({
                "apiVersion": "metrics.k8s.io/v1beta1", "kind": "PodMetrics",
                "metadata": { "namespace": namespace, "name": name },
                "containers": [{ "name": "app", "usage": { "cpu": "250m", "memory": "1Ki" } }],
            });
            let object = serde_json::from_value(object).expect("an object");
            Arc::new(PodUsage::new(&object))
        };
        let pods = [
            pod("shop", "web", "CrashLoopBackOff"),
            pod("shop", "api", "CrashLoopBackOff"),
            pod("blog", "web", "CrashLoopBackOff"),
        ];
        let usages = [
            usage("shop", "web"),
            usage("shop", "api"),
            usage("gone", "web"),
        ];
        let all = totals(&pods, &usages, SystemTime::now());
        assert_eq!(all.len(), 2);
        let expected = Usage {
            cpu: 0.5,
            memory: 2048.,
        };
        assert_eq!(all["shop"].usage, Some(expected));
        assert_eq!((all["shop"].pods, all["shop"].needs_attention), (2, 2));
        assert_eq!((all["blog"].pods, all["blog"].usage), (1, None));
    }
}
