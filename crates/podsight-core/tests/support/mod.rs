//! Helpers for tests that use the public API.

use std::time::{Duration, Instant};

use podsight_core::{Backend, Cluster, Contexts};

use crate::fake_cluster::FakeCluster;

pub fn connect(server: FakeCluster) -> (FakeCluster, Backend, Cluster) {
    let contexts = Contexts::from_yaml(&format!(
        r#"
apiVersion: v1
kind: Config
clusters: [{{ name: local, cluster: {{ server: "{}" }} }}]
contexts: [{{ name: kind-dev, context: {{ cluster: local, user: dev, namespace: shop }} }}]
users: [{{ name: dev, user: {{}} }}]
"#,
        server.url
    ))
    .expect("valid kubeconfig");
    let backend = Backend::new().expect("backend");
    let cluster = wait(backend.connect(&contexts, "kind-dev")).expect("connected");
    (server, backend, cluster)
}

/// Runs a future without Tokio, like GPUI does.
pub fn wait<T>(future: impl Future<Output = T>) -> T {
    struct Unpark(std::thread::Thread);
    impl std::task::Wake for Unpark {
        fn wake(self: std::sync::Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = std::sync::Arc::new(Unpark(std::thread::current())).into();
    let mut context = std::task::Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    let started = Instant::now();
    loop {
        if let std::task::Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return value;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "nothing happened"
        );
        std::thread::park_timeout(Duration::from_secs(1));
    }
}
