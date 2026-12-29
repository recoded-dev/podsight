pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Errors shown to the user. Messages must never contain credentials.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not read kubeconfig: {0}")]
    Kubeconfig(#[from] kube::config::KubeconfigError),
    #[error("Kubernetes request failed: {0}")]
    Kube(#[from] kube::Error),
    #[error("could not start the background runtime: {0}")]
    Runtime(#[from] std::io::Error),
    #[error("a background task stopped unexpectedly")]
    TaskFailed,
}
