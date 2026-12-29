//! What PodSight writes to the terminal while something goes wrong. In a file
//! of its own, because all tests of a file share one log.

mod support;

use std::{
    io::{self, Write},
    sync::{Arc, Mutex, PoisonError},
};

use gpui_kit::TestAppContext;
use support::{
    click, contexts,
    fake_cluster::{FakeCluster, RUNNING},
    open, wait_for_label,
};

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Log {
    fn text(&self) -> String {
        let bytes = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut log = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        log.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[gpui_kit::test]
async fn an_answer_that_cannot_be_read_stays_out_of_the_log(cx: &mut TestAppContext) {
    let log = Log::default();
    let writer = log.clone();
    tracing_subscriber::fmt()
        .with_env_filter(podsight::log_filter(Some("debug")))
        .with_writer(move || writer.clone())
        .init();

    let server = FakeCluster::start();
    // Kubernetes has numbers there, so nothing in the whole list can be used.
    let spec = r#""priority":"high","containers":[{"name":"app","env":[{"name":"PASSWORD","value":"hunter2"}]}]"#;
    server.put_pod_with_spec("shop", "web", spec, RUNNING);
    let window = open(cx, contexts(&server.url)).await;
    click(cx, window, "context-kind-dev");
    wait_for_label(cx, window, "status", "Reconnecting");

    let log = log.text();
    assert!(log.contains("a watch broke"), "{log}");
    assert!(!log.contains("hunter2"), "{log}");
}
