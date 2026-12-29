use std::time::Duration;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Errors shown to the user. Messages must never contain credentials.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not read kubeconfig: {0}")]
    Kubeconfig(#[from] kube::config::KubeconfigError),
    #[error("Kubernetes request failed: {0}")]
    Kube(#[from] kube::Error),
    #[error(
        "signing in took longer than {} seconds. If your cluster uses a login command, \
         check that it works in a terminal, then try again.",
        .0.as_secs()
    )]
    SignInTimeout(Duration),
    #[error(
        "the cluster did not answer within {} seconds. Check that it is running \
         and that you are on the right network or VPN.",
        .0.as_secs()
    )]
    ServerTimeout(Duration),
    #[error("could not start the background runtime: {0}")]
    Runtime(#[from] std::io::Error),
    #[error("a background task stopped unexpectedly")]
    TaskFailed,
}
