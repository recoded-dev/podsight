//! Opens the real window and reads it in tests.
#![allow(dead_code, reason = "not every test file uses everything")]

#[path = "../../../podsight-core/tests/fake_cluster/mod.rs"]
pub mod fake_cluster;

use std::time::{Duration, Instant};

use gpui_kit::{
    AnyWindowHandle, App, AppContext, ElementId, TestAppContext, Window, WindowOptions,
    test::TestWindowExt,
};
use podsight::Workspaces;
use podsight_core::{Backend, Contexts, Result};

/// A kubeconfig with one context, `kind-dev`.
pub fn contexts(server: &str) -> Contexts {
    named_contexts(&[("kind-dev", server)])
}

/// A kubeconfig with a context for each name and server. The first is current.
pub fn named_contexts(servers: &[(&str, &str)]) -> Contexts {
    let list = |item: fn(&str, &str) -> String| {
        let items: Vec<_> = servers.iter().map(|(name, url)| item(name, url)).collect();
        items.join(", ")
    };
    let current = servers[0].0;
    let clusters =
        list(|name, url| format!(r#"{{ name: {name}, cluster: {{ server: "{url}" }} }}"#));
    let contexts =
        list(|name, _| format!("{{ name: {name}, context: {{ cluster: {name}, user: dev }} }}"));
    Contexts::from_yaml(&format!(
        r#"
apiVersion: v1
kind: Config
current-context: {current}
clusters: [{clusters}]
contexts: [{contexts}]
users: [{{ name: dev, user: {{}} }}]
"#
    ))
    .expect("valid kubeconfig")
}

pub async fn open(cx: &mut TestAppContext, contexts: Contexts) -> AnyWindowHandle {
    open_with(cx, contexts, |_| {}).await
}

/// Does something with the app right before its window opens.
pub async fn open_with(
    cx: &mut TestAppContext,
    contexts: Contexts,
    prepare: impl FnOnce(&mut App),
) -> AnyWindowHandle {
    open_reading(cx, move || Ok(contexts.clone()), prepare).await
}

/// Calls `read` where the app would read the kubeconfig.
pub async fn open_reading(
    cx: &mut TestAppContext,
    read: impl Fn() -> Result<Contexts> + Send + Sync + 'static,
    prepare: impl FnOnce(&mut App),
) -> AnyWindowHandle {
    // The backend's Tokio threads are outside GPUI's deterministic executor.
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    cx.update(podsight::init);
    cx.update(prepare);
    let backend = Backend::new().expect("backend");
    let (window, _) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Workspaces::new(backend, read, window, cx))
            })
        })
        .await
        .expect("open window");
    window
}

/// Draws the window and then does something with it.
pub fn with_window<T>(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    act: impl FnOnce(&mut Window, &mut App) -> T,
) -> T {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        act(window, cx)
    })
    .expect("window")
}

pub fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) {
    let id = id.into();
    with_window(cx, window, |window, cx| window.click(id, cx));
}

pub fn press(cx: &mut TestAppContext, window: AnyWindowHandle, keys: &[&str]) {
    for key in keys {
        with_window(cx, window, |window, cx| window.press(key, cx));
        cx.run_until_parked();
    }
}

pub fn label(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) -> String {
    let id = id.into();
    with_window(cx, window, |window, _| {
        let element = window.try_find(id);
        element.and_then(|element| element.label().map(str::to_owned))
    })
    .unwrap_or_default()
}

/// Waits in real time: gpui-kit's own `wait_for` advances a simulated clock,
/// which Tokio and the network do not follow.
pub fn wait_for_label(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    id: impl Into<ElementId>,
    prefix: &str,
) {
    let id = id.into();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        let label = label(cx, window, id.clone());
        if label.starts_with(prefix) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{id:?} is still {label:?}, not {prefix:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The sidebar has no ids of its own, so this goes by what it says.
pub fn click_label(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        let is_done = with_window(cx, window, |window, cx| {
            let mut sidebar = window.within("sidebar");
            let found = sidebar
                .elements()
                .into_iter()
                .find(|it| it.label() == Some(text));
            if let Some(found) = &found {
                let id = found.path().last().expect("an id").clone();
                let parent = found.path()[found.path().len() - 2].clone();
                sidebar.within(parent).click(id, cx);
            }
            found.is_some()
        });
        if is_done {
            cx.run_until_parked();
            return;
        }
        assert!(Instant::now() < deadline, "no {text:?} in the sidebar");
        std::thread::sleep(Duration::from_millis(20));
    }
}
