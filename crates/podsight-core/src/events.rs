use std::{cmp::Reverse, sync::Arc, time::SystemTime};

use k8s_openapi::api::core::v1::Event;

use crate::pods::{age, system_time};

/// Something that Kubernetes did or noticed. It counts the same thing
/// happening again instead of reporting it twice.
#[derive(Clone, Debug, PartialEq)]
pub struct PodEvent {
    pub is_warning: bool,
    /// One word, such as `FailedScheduling`.
    pub reason: String,
    pub message: String,
    /// The container it is about, if it isn't about the whole pod.
    pub container: Option<String>,
    pub count: u32,
    /// The last time it happened.
    pub at: Option<SystemTime>,
}

impl PodEvent {
    pub(crate) fn new(event: &Event) -> Self {
        // Newer programs count in a series and leave the older fields empty.
        let series = event.series.as_ref();
        let count = series.and_then(|series| series.count).or(event.count);
        let precise = series
            .and_then(|series| series.last_observed_time.as_ref())
            .or(event.event_time.as_ref())
            .map(|time| time.0.into());
        let at = event.last_timestamp.as_ref().map(system_time).or(precise);
        let created = event.metadata.creation_timestamp.as_ref();
        Self {
            is_warning: event.type_.as_deref() == Some("Warning"),
            reason: event.reason.clone().unwrap_or_default(),
            message: event.message.clone().unwrap_or_default(),
            container: container_name(event),
            count: u32::try_from(count.unwrap_or(1)).unwrap_or(1).max(1),
            at: at.or_else(|| created.map(system_time)),
        }
    }

    /// Such as `5m`.
    pub fn age(&self, now: SystemTime) -> Option<String> {
        Some(age(self.at?, now))
    }
}

/// Out of a path such as `spec.initContainers{migrate}`.
fn container_name(event: &Event) -> Option<String> {
    let path = event.involved_object.field_path.as_deref()?;
    let (_, name) = path.split_once("ontainers{")?;
    Some(name.strip_suffix('}')?.to_owned())
}

/// The newest event first. Kubernetes lists them by name, which says nothing.
pub fn newest_first(mut events: Vec<Arc<PodEvent>>) -> Vec<Arc<PodEvent>> {
    events.sort_by_key(|event| Reverse(event.at));
    events
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use k8s_openapi::serde_json::{self, Value, json};

    use super::*;

    fn event(fields: Value) -> PodEvent {
        let mut event = json!({ "metadata": {}, "involvedObject": {} });
        for (key, value) in fields.as_object().expect("an object") {
            event[key] = value.clone();
        }
        PodEvent::new(&serde_json::from_value(event).expect("a valid event"))
    }

    #[test]
    fn both_ways_to_count_are_understood() {
        let old = event(json!({
            "type": "Warning", "reason": "BackOff", "message": "Back-off", "count": 4,
            "firstTimestamp": "2026-01-01T12:00:00Z", "lastTimestamp": "2026-01-01T12:10:00Z",
        }));
        let new = event(json!({
            "type": "Warning", "reason": "BackOff", "message": "Back-off",
            "eventTime": "2026-01-01T12:00:00.000000Z", "lastTimestamp": null,
            "series": { "count": 4, "lastObservedTime": "2026-01-01T12:10:00.000000Z" },
        }));
        assert_eq!(old, new);
        assert_eq!(old.count, 4);
        let later = old.at.expect("a time") + Duration::from_secs(120);
        assert_eq!(old.age(later).as_deref(), Some("2m"));
    }

    #[test]
    fn an_event_without_a_count_happened_once() {
        let event = event(json!({ "eventTime": "2026-01-01T12:00:00.000000Z", "count": 0 }));
        assert_eq!(event.count, 1);
        assert!(event.at.is_some());
        assert!(!event.is_warning);
    }

    #[test]
    fn the_newest_event_comes_first() {
        let at = |time: &str, reason: &str| {
            Arc::new(event(json!({ "lastTimestamp": time, "reason": reason })))
        };
        let events = newest_first(vec![
            at("2026-01-01T12:00:00Z", "Scheduled"),
            at("2026-01-01T12:00:05Z", "BackOff"),
            at("2026-01-01T12:00:02Z", "Started"),
        ]);
        let reasons: Vec<_> = events.iter().map(|event| event.reason.as_str()).collect();
        assert_eq!(reasons, ["BackOff", "Started", "Scheduled"]);
    }
}
