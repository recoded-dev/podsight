use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use tokio::{
    runtime::{Builder, Runtime},
    task::JoinHandle,
};

use crate::{Contexts, Error, Result};

/// Owns the Tokio runtime that kube-rs needs.
///
/// GPUI has its own executor, so Kubernetes futures must never be polled by
/// the UI directly. Methods here run the work on Tokio and return a
/// [`BackendTask`], which any executor can await.
#[derive(Clone)]
pub struct Backend {
    runtime: Arc<Runtime>,
}

impl Backend {
    pub fn new() -> Result<Self> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("podsight-backend")
            .enable_all()
            .build()?;
        Ok(Self {
            runtime: Arc::new(runtime),
        })
    }

    /// Connects to a context and returns the API server's version.
    pub fn server_version(&self, contexts: &Contexts, context: &str) -> BackendTask<String> {
        let contexts = contexts.clone();
        let context = context.to_owned();
        self.spawn(async move {
            let client = contexts.client(&context).await?;
            Ok(client.apiserver_version().await?.git_version)
        })
    }

    fn spawn<T, F>(&self, future: F) -> BackendTask<T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        BackendTask(self.runtime.spawn(future))
    }
}

/// Work running on the backend. Dropping it cancels the work.
#[must_use = "dropping a BackendTask cancels it"]
pub struct BackendTask<T>(JoinHandle<Result<T>>);

impl<T> Future for BackendTask<T> {
    type Output = Result<T>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0).poll(cx).map(|joined| {
            joined.unwrap_or_else(|error| {
                tracing::error!(%error, "backend task failed");
                Err(Error::TaskFailed)
            })
        })
    }
}

impl<T> Drop for BackendTask<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::sync::oneshot;

    use super::*;

    #[test]
    fn dropping_a_task_cancels_its_work() {
        let backend = Backend::new().expect("runtime");
        let (started_tx, started_rx) = oneshot::channel::<()>();
        let (held_tx, held_rx) = oneshot::channel::<()>();

        let task: BackendTask<()> = backend.spawn(async move {
            let _held = held_tx;
            started_tx.send(()).ok();
            std::future::pending().await
        });
        started_rx.blocking_recv().expect("task started");
        drop(task);

        // The sender is dropped only when the future itself is dropped.
        let result = backend
            .runtime
            .block_on(async { tokio::time::timeout(Duration::from_secs(5), held_rx).await });
        assert!(result.expect("cancelled in time").is_err());
    }

    #[test]
    fn a_panicking_task_becomes_an_error() {
        let backend = Backend::new().expect("runtime");
        let task: BackendTask<()> = backend.spawn(async { panic!("expected by this test") });
        assert!(matches!(
            backend.runtime.block_on(task),
            Err(Error::TaskFailed)
        ));
    }
}
