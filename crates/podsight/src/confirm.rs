//! The dialogs that ask before anything in a cluster changes. Only this file
//! may confirm a change.

use std::rc::Rc;

use gpui_kit::{App, Styled, Window, component::WindowExt, px};
use podsight_core::Cluster;

/// Asks whether PodSight may change anything in a cluster.
pub fn allow_changes(
    cluster: &Cluster,
    when_allowed: impl Fn(&mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let cluster = cluster.clone();
    let when_allowed = Rc::new(when_allowed);
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (cluster, when_allowed) = (cluster.clone(), when_allowed.clone());
        dialog
            .w(px(460.))
            .title(format!("Allow changes to {}?", cluster.context()))
            .description(
                "This is for this workspace, until you switch to another cluster or quit \
                 PodSight. It still asks before each change.",
            )
            .confirm()
            .ok_text("Allow changes")
            .on_ok(move |_, _, cx| {
                cluster.set_read_only(false);
                when_allowed(cx);
                true
            })
    });
}
