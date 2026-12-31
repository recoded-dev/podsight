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
    #[error(
        "the cluster cannot be reached. Check that it is running and that you are \
         on the right network or VPN."
    )]
    Unreachable,
    #[error("the cluster did not accept your login. Sign in again, then reconnect.")]
    Unauthorized,
    #[error("you are not allowed to {0}")]
    Forbidden(String),
    #[error("this cluster is read-only in PodSight")]
    ReadOnly,
    #[error("it does not exist anymore")]
    Gone,
    #[error(
        "someone else changed it a moment ago, so nothing was done. Look at the lines \
         again: they can be different now"
    )]
    ChangedMeanwhile,
    #[error("this is not valid YAML{}", at_line(*.line))]
    InvalidYaml { line: Option<u64> },
    #[error("the {0} can't be changed. To Kubernetes, that would be another resource.")]
    Fixed(&'static str),
    #[error(
        "PodSight can't tell which hidden value belongs to {0}. Choose \"Show values\" and \
         check it."
    )]
    HiddenValue(String),
    #[error("it was deleted, and another one with the same name took its place")]
    Replaced,
    /// In Kubernetes' own words.
    #[error("Kubernetes refused it: {0}")]
    Refused(String),
    #[error(
        "Kubernetes did not answer, so PodSight does not know whether the change was \
         made. Look at the resource before you try again."
    )]
    MaybeChanged,
    #[error(
        "this cluster does not measure CPU and memory. It needs an add-on for that, \
         usually metrics-server."
    )]
    NotMeasured,
    #[error("no port on this computer could be used: {0}")]
    LocalPort(#[source] std::io::Error),
    #[error("nothing in pod {pod} listens on port {port}. Check the port of the program.")]
    NothingListens { pod: String, port: u16 },
    #[error("none of its pods is ready")]
    NoReadyPod,
    #[error("its pods could not be found: {0}")]
    NoPods(String),
    #[error("its pods have no port with the name {0}")]
    NoSuchPort(String),
    #[error("the cluster sent an answer that PodSight does not understand")]
    UnknownAnswer,
    #[error("the cluster stopped sending updates")]
    WatchFailed,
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
            if is_unreachable(current) {
                tracing::debug!(%error, "the cluster cannot be reached");
                return Self::Unreachable;
            }
            cause = current.source();
        }
        match &error {
            kube::Error::Api(status) if status.code == 401 => Self::Unauthorized,
            _ => Self::Kube(error),
        }
    }
}

/// Whether a request failed before anything could have been done with it.
fn never_arrived(error: &kube::Error) -> bool {
    use std::io::ErrorKind;

    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(current) = cause {
        let kind = current.downcast_ref().map(std::io::Error::kind);
        let is_refused = matches!(
            kind,
            Some(
                ErrorKind::ConnectionRefused
                    | ErrorKind::HostUnreachable
                    | ErrorKind::NetworkUnreachable
                    | ErrorKind::NetworkDown
            )
        );
        if is_refused || current.to_string() == "dns error" {
            return true;
        }
        cause = current.source();
    }
    matches!(error, kube::Error::BuildRequest(_))
}

/// kube-rs only says "client error (Connect)", also for problems with a
/// certificate, so look at the cause below it.
fn is_unreachable(cause: &(dyn std::error::Error + 'static)) -> bool {
    use std::io::ErrorKind;

    let kind = cause.downcast_ref().map(std::io::Error::kind);
    matches!(
        kind,
        Some(
            ErrorKind::ConnectionRefused
                | ErrorKind::ConnectionReset
                | ErrorKind::ConnectionAborted
                | ErrorKind::HostUnreachable
                | ErrorKind::NetworkUnreachable
                | ErrorKind::NetworkDown
                | ErrorKind::TimedOut
        ) // The type behind this one is private.
    ) || cause.to_string() == "dns error"
}

impl Error {
    /// Whether trying again could run the user's login command again, which
    /// may open a browser each time.
    pub(crate) fn is_login(&self) -> bool {
        matches!(
            self,
            Self::LoginCommandFailed { .. }
                | Self::LoginCommandMissing(_)
                | Self::SignInFailed
                | Self::SignInTimeout(_)
        )
    }

    pub(crate) fn is_status(&self, code: u16) -> bool {
        matches!(self, Self::Kube(kube::Error::Api(status)) if status.code == code)
    }

    /// The server's own words, if it answered with one of these codes.
    pub(crate) fn message_of(&self, codes: &[u16]) -> Option<String> {
        match self {
            Self::Kube(kube::Error::Api(status)) if codes.contains(&status.code) => {
                Some(status.message.clone())
            }
            _ => None,
        }
    }

    /// Why a change failed. `to_do` is what needs permission.
    pub(crate) fn of_change(error: kube::Error, to_do: impl FnOnce() -> String) -> Self {
        let was_sent = !never_arrived(&error);
        match Self::from(error) {
            Self::Kube(kube::Error::Api(status)) => match status.code {
                404 => Self::Gone,
                409 if status.message.contains("UID") => Self::Replaced,
                // This is how it refuses a patch for another one.
                422 if status.message.contains("metadata.uid") => Self::Replaced,
                // Others refuse things with this code too, for their own reasons.
                403 if status.message.contains(" cannot ") => Self::Forbidden(to_do()),
                // Something between us and Kubernetes gave up waiting.
                502 | 504 => Self::MaybeChanged,
                _ => Self::Refused(status.message.clone()),
            },
            Self::Unreachable | Self::Kube(_) if was_sent => Self::MaybeChanged,
            error => error,
        }
    }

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
