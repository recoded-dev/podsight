use std::{process::ExitStatus, time::Duration};

use kube::{client::AuthError, config::KubeconfigError};

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Errors shown to the user. Messages must never contain credentials.
///
/// kube-rs doesn't promise that about its own messages: some quote a login
/// command's output or lines of the kubeconfig. So errors about either get a
/// message of our own here, without the original text.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not read kubeconfig: {0}")]
    Kubeconfig(#[source] KubeconfigError),
    #[error("your kubeconfig is not valid{}", at_line(*.line))]
    InvalidKubeconfig { line: Option<u64> },
    #[error("Kubernetes request failed: {0}")]
    Kube(#[source] kube::Error),
    #[error(
        "the login command \"{command}\" failed ({status}). To see why, connect to \
         this cluster with kubectl in a terminal."
    )]
    LoginCommandFailed { command: String, status: ExitStatus },
    #[error(
        "the login command \"{0}\" was not found. Check that it is installed and that \
         it runs in a terminal."
    )]
    LoginCommandMissing(String),
    #[error(
        "signing in failed. To see why, connect to this cluster with kubectl in a \
         terminal."
    )]
    SignInFailed,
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

fn at_line(line: Option<u64>) -> String {
    line.map(|line| format!(": check line {line}"))
        .unwrap_or_default()
}

impl From<KubeconfigError> for Error {
    fn from(error: KubeconfigError) -> Self {
        match error {
            KubeconfigError::Parse(error) => Self::InvalidKubeconfig {
                line: error.location().map(|location| location.line()),
            },
            error => Self::Kubeconfig(error),
        }
    }
}

impl From<kube::Error> for Error {
    fn from(error: kube::Error) -> Self {
        // Refreshing a login happens inside a request, which wraps the error.
        let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(&error);
        while let Some(current) = cause {
            if let Some(auth) = current.downcast_ref::<AuthError>() {
                return Self::from_login(auth);
            }
            cause = current.source();
        }
        Self::Kube(error)
    }
}

impl Error {
    fn from_login(error: &AuthError) -> Self {
        match error {
            AuthError::AuthExecRun { cmd, out } => Self::LoginCommandFailed {
                command: cmd.clone(),
                status: out.status,
            },
            _ => Self::SignInFailed,
        }
    }
}
