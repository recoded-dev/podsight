use std::{
    fmt,
    future::Future,
    ops::Deref,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use tokio::{
    runtime::{Builder, Runtime},
    task::JoinHandle,
    time::timeout,
};

use kube::{Api, Client};

use crate::{
    Action, Confirmed, Contexts, Edit, Error, Forward, ForwardTarget, FoundKind, LogSource,
    LogStream, Manifest, PodDetails, PodEvent, PodFilter, PodRow, PodUsage, PodWatch,
    ResourceDetails, ResourceKind, ResourceRef, ResourceRow, Result, Review, Subject, Watch,
    change, forward, kinds, shell_path::ShellPath, usage, watch,
};

/// How long each step of a connection may take.
#[derive(Clone, Copy)]
struct Limits {
    /// Creating the client, which runs the kubeconfig's login command if it
    /// has one. That command may open a browser and wait for the user.
    sign_in: Duration,
    /// Getting an answer from the API server.
    server: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            sign_in: Duration::from_secs(120),
            server: Duration::from_secs(15),
        }
    }
}

/// Owns the Tokio runtime that kube-rs needs.
///
/// GPUI has its own executor, so Kubernetes futures must never be polled by
/// the UI directly. Methods here run the work on Tokio and return a
/// [`BackendTask`], which any executor can await.
#[derive(Clone)]
pub struct Backend {
    runtime: Arc<BackendRuntime>,
    limits: Limits,
    /// Missing when login commands can use the app's own `PATH`.
    shell_path: Option<Arc<ShellPath>>,
}

/// Shuts Tokio down without waiting. Tokio's default is to wait for blocking
/// work, so a login command that hangs would keep the app from closing.
struct BackendRuntime(Option<Runtime>);

impl Deref for BackendRuntime {
    type Target = Runtime;

    fn deref(&self) -> &Runtime {
        self.0.as_ref().expect("the runtime is only taken on drop")
    }
}

impl Drop for BackendRuntime {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

impl Backend {
    pub fn new() -> Result<Self> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("podsight-backend")
            .enable_all()
            .build()?;
        Ok(Self {
            runtime: Arc::new(BackendRuntime(Some(runtime))),
            limits: Limits::default(),
            shell_path: None,
        })
    }

    /// Finds login commands the way the user's terminal does, also when the
    /// app was opened from Finder. Starts asking the shell in the background.
    pub fn with_shell_path(mut self) -> Self {
        self.shell_path = ShellPath::detect().map(Arc::new);
        if let Some(shell_path) = self.shell_path.clone() {
            self.runtime.spawn(async move {
                shell_path.get().await;
            });
        }
        self
    }

    /// Signs in to a context and checks that its API server answers. Gives up
    /// when either takes too long.
    pub fn connect(&self, contexts: &Contexts, context: &str) -> BackendTask<Cluster> {
        let contexts = contexts.clone();
        let context = context.to_owned();
        let Limits { sign_in, server } = self.limits;
        let shell_path = self.shell_path.clone();
        self.spawn(async move {
            let client = timeout(sign_in, contexts.client(&context, shell_path.as_deref()))
                .await
                .map_err(|_| Error::SignInTimeout(sign_in))??;
            let version = timeout(server, client.apiserver_version())
                .await
                .map_err(|_| Error::ServerTimeout(server))??;
            Ok(Cluster {
                client,
                version: version.git_version,
                namespace: contexts.namespace(&context),
                has_login_command: contexts.has_login_command(&context),
                may_change: Arc::new(AtomicBool::new(context.starts_with("kind-"))),
                context,
            })
        })
    }

    /// Follows the pods in one namespace, or in all of them. Dropping the
    /// [`PodWatch`] stops it.
    pub fn watch_pods(&self, cluster: &Cluster, namespace: Option<&str>) -> PodWatch {
        let client = cluster.client.clone();
        watch::pods(&self.runtime, client, namespace, self.list_limit(cluster))
    }

    /// Follows the pods that another resource is about.
    pub fn watch_pods_of(&self, cluster: &Cluster, filter: &PodFilter) -> PodWatch {
        let (client, limit) = (cluster.client.clone(), self.list_limit(cluster));
        watch::pods_of(&self.runtime, client, filter, limit, PodRow::new)
    }

    /// The same, with everything that the details of a pod show.
    pub fn watch_details_of(&self, cluster: &Cluster, filter: &PodFilter) -> Watch<PodDetails> {
        let (client, limit) = (cluster.client.clone(), self.list_limit(cluster));
        watch::pods_of(&self.runtime, client, filter, limit, PodDetails::new)
    }

    /// Follows one pod. The list is empty when the pod doesn't exist.
    pub fn watch_pod(&self, cluster: &Cluster, namespace: &str, name: &str) -> Watch<PodDetails> {
        let client = cluster.client.clone();
        watch::pod(
            &self.runtime,
            client,
            namespace,
            name,
            self.list_limit(cluster),
        )
    }

    /// Finds every kind of resource that the cluster can list.
    pub fn discover(&self, cluster: &Cluster) -> BackendTask<Vec<FoundKind>> {
        let (client, limit) = (cluster.client.clone(), self.list_limit(cluster));
        self.spawn(async move {
            let kinds = timeout(limit, kinds::discover(client)).await;
            kinds.unwrap_or(Err(Error::ServerTimeout(limit)))
        })
    }

    /// Follows the resources of a kind, in one namespace or in all of them.
    pub fn watch_resources(
        &self,
        cluster: &Cluster,
        kind: &ResourceKind,
        namespace: Option<&str>,
    ) -> Watch<ResourceRow> {
        let (client, limit) = (cluster.client.clone(), self.list_limit(cluster));
        watch::resources(&self.runtime, client, kind, namespace, limit)
    }

    /// Follows one resource of any kind. The list is empty when it doesn't
    /// exist.
    pub fn watch_resource(&self, cluster: &Cluster, about: &ResourceRef) -> Watch<ResourceDetails> {
        let (client, limit) = (cluster.client.clone(), self.list_limit(cluster));
        watch::resource(&self.runtime, client, about, limit)
    }

    /// Follows how Kubernetes stores one resource. The list is empty when it
    /// doesn't exist.
    pub fn watch_manifest(&self, cluster: &Cluster, about: &ResourceRef) -> Watch<Manifest> {
        let (client, limit) = (cluster.client.clone(), self.list_limit(cluster));
        watch::manifest(&self.runtime, client, about, limit)
    }

    /// Follows the values that someone gave to Helm for a release. The list is
    /// empty when it doesn't exist.
    pub fn watch_values(&self, cluster: &Cluster, about: &ResourceRef) -> Watch<Manifest> {
        let (client, limit) = (cluster.client.clone(), self.list_limit(cluster));
        watch::release_values(&self.runtime, client, about, limit)
    }

    /// Follows the events of one resource. `uid` tells it apart from an earlier
    /// one with the same name.
    pub fn watch_events(
        &self,
        cluster: &Cluster,
        about: &ResourceRef,
        uid: &str,
    ) -> Watch<PodEvent> {
        let (client, limit) = (cluster.client.clone(), self.list_limit(cluster));
        watch::events(&self.runtime, client, about, uid, limit)
    }

    /// Follows how much CPU and memory the pods in one namespace use, or in all
    /// of them. Not every cluster measures that.
    pub fn watch_usage(&self, cluster: &Cluster, namespace: Option<&str>) -> Watch<PodUsage> {
        let (client, limit) = (cluster.client.clone(), self.list_limit(cluster));
        usage::follow(&self.runtime, client, namespace, None, limit)
    }

    /// Follows how much CPU and memory one pod uses. The list is empty while it
    /// is not known.
    pub fn watch_pod_usage(
        &self,
        cluster: &Cluster,
        namespace: &str,
        name: &str,
    ) -> Watch<PodUsage> {
        let (client, limit) = (cluster.client.clone(), self.list_limit(cluster));
        usage::follow(&self.runtime, client, Some(namespace), Some(name), limit)
    }

    /// Follows what containers write, starting with the newest lines. With
    /// `is_previous`, it reads what they wrote before they were last started
    /// again.
    pub fn follow_logs(
        &self,
        cluster: &Cluster,
        namespace: &str,
        sources: Vec<LogSource>,
        is_previous: bool,
    ) -> LogStream {
        let stream = LogStream::new(
            self.runtime.handle().clone(),
            Api::namespaced(cluster.client.clone(), namespace),
            is_previous,
            self.list_limit(cluster),
        );
        stream.set_sources(sources);
        stream
    }

    /// Makes a port in the cluster available on this computer, until the
    /// [`Forward`] is dropped. This changes nothing in the cluster.
    pub fn forward(&self, cluster: &Cluster, target: &ForwardTarget) -> BackendTask<Forward> {
        let (client, limit) = (cluster.client.clone(), self.list_limit(cluster));
        let api = Api::namespaced(client.clone(), target.namespace());
        let pods = target.pods();
        let pods = pods.map(|pods| {
            watch::pods_of(&self.runtime, client, pods, limit, forward::Candidate::new)
        });
        self.spawn(forward::start(api, target.clone(), pods, limit))
    }

    /// Follows the names of all namespaces. Many users are not allowed to list
    /// them, which ends the watch.
    pub fn watch_namespaces(&self, cluster: &Cluster) -> Watch<String> {
        let client = cluster.client.clone();
        watch::namespaces(&self.runtime, client, self.list_limit(cluster))
    }

    /// Asks for one resource as it is now, before the user decides to change it.
    pub fn look_up(
        &self,
        cluster: &Cluster,
        about: &ResourceRef,
        action: Action,
    ) -> BackendTask<Subject> {
        let (cluster, about, limit) = (cluster.clone(), about.clone(), self.list_limit(cluster));
        self.spawn(async move {
            let subject = timeout(limit, change::look_up(&cluster, &about, action)).await;
            subject.unwrap_or(Err(Error::ServerTimeout(limit)))
        })
    }

    /// Finds out what a cluster would make of an edit, without storing it.
    pub fn try_out(&self, edit: &Edit) -> BackendTask<Review> {
        let (edit, limit) = (edit.clone(), self.list_limit(edit.subject().cluster()));
        self.spawn(async move {
            let review = timeout(limit, edit.try_out()).await;
            review.unwrap_or(Err(Error::ServerTimeout(limit)))
        })
    }

    /// Changes something in the cluster. This is the only method that does.
    ///
    /// Wait for the answer: dropping the task can't take back what was sent.
    pub fn change(&self, change: Confirmed) -> BackendTask<()> {
        let limit = self.list_limit(change.cluster());
        self.spawn(async move {
            let result = timeout(limit, change.send()).await;
            result.unwrap_or(Err(Error::MaybeChanged))
        })
    }

    fn list_limit(&self, cluster: &Cluster) -> Duration {
        // A request can also renew an expired login, which may need the user.
        if cluster.has_login_command {
            self.limits.sign_in
        } else {
            self.limits.server
        }
    }

    fn spawn<T, F>(&self, future: F) -> BackendTask<T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        BackendTask(self.runtime.spawn(future))
    }
}

/// A connection to one cluster, signed in once and shared by all requests.
#[derive(Clone)]
pub struct Cluster {
    client: Client,
    context: String,
    version: String,
    namespace: Option<String>,
    has_login_command: bool,
    /// Shared by all copies of this connection.
    may_change: Arc<AtomicBool>,
}

/// Leaves out the client, which holds credentials.
impl fmt::Debug for Cluster {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Cluster")
            .field("context", &self.context)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

impl Cluster {
    /// The name of the kubeconfig context.
    pub fn context(&self) -> &str {
        &self.context
    }

    /// The Kubernetes version, such as `v1.37.0`.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// The namespace that the user's kubeconfig sets for this context.
    pub fn namespace(&self) -> Option<&str> {
        self.namespace.as_deref()
    }

    /// Whether PodSight refuses to change anything here. That is how it starts,
    /// except for clusters that kind made, which are for trying things out.
    pub fn is_read_only(&self) -> bool {
        !self.may_change.load(Ordering::Relaxed)
    }

    /// Also counts for all other copies of this connection, but not for another
    /// connection to the same cluster.
    pub fn set_read_only(&self, is_read_only: bool) {
        self.may_change.store(!is_read_only, Ordering::Relaxed);
    }

    pub(crate) fn client(&self) -> &Client {
        &self.client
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
    use std::{net::TcpListener, time::Instant};

    use tokio::sync::oneshot;

    use super::*;
    #[cfg(unix)]
    use crate::shell_path::tests::fake_shell;

    fn backend(sign_in: Duration, server: Duration) -> Backend {
        Backend {
            limits: Limits { sign_in, server },
            ..Backend::new().expect("runtime")
        }
    }

    fn contexts(server: &str, user: &str) -> Contexts {
        Contexts::from_yaml(&format!(
            r#"
apiVersion: v1
kind: Config
clusters: [{{ name: local, cluster: {{ server: "{server}" }} }}]
contexts: [{{ name: kind-dev, context: {{ cluster: local, user: dev }} }}]
users: [{{ name: dev, user: {user} }}]
"#
        ))
        .expect("valid kubeconfig")
    }

    /// A context whose login command does not finish for five seconds, far
    /// longer than any limit in these tests.
    #[cfg(unix)]
    fn stuck_login() -> Contexts {
        contexts(
            "http://127.0.0.1:1",
            r#"{ exec: { apiVersion: client.authentication.k8s.io/v1, command: sleep, args: ["5"], interactiveMode: Never } }"#,
        )
    }

    #[test]
    fn a_server_that_never_answers_times_out() {
        // The system accepts connections for a listener, but nobody replies.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address");
        let backend = backend(Duration::from_secs(20), Duration::from_millis(200));

        let task = backend.connect(&contexts(&format!("http://{address}"), "{}"), "kind-dev");
        let result = backend
            .runtime
            .block_on(async { tokio::time::timeout(Duration::from_secs(10), task).await });

        assert!(matches!(
            result.expect("gave up in time"),
            Err(Error::ServerTimeout(_))
        ));
    }

    #[cfg(unix)]
    fn login_error(script: &str) -> Error {
        let user = format!(
            r#"{{ exec: {{ apiVersion: client.authentication.k8s.io/v1, command: sh, args: ["-c", "{script}"], interactiveMode: Never }} }}"#
        );
        let backend = backend(Duration::from_secs(20), Duration::from_secs(20));
        backend
            .runtime
            .block_on(backend.connect(&contexts("http://127.0.0.1:1", &user), "kind-dev"))
            .expect_err("the login fails")
    }

    #[cfg(unix)]
    #[test]
    fn a_failing_login_command_never_shows_its_output() {
        let error = login_error("echo fake-token; echo fake-secret >&2; exit 3");

        let message = error.to_string();
        assert!(!message.contains("fake"), "{message}");
        assert!(message.contains("\"sh\" failed"), "{message}");
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_login_output_is_never_shown() {
        let error = login_error("echo fake-token: [");

        let message = error.to_string();
        assert!(!message.contains("fake"), "{message}");
        assert!(message.starts_with("signing in failed"), "{message}");
    }

    /// Signs in with a command that only a `PATH` with our own folder finds.
    #[cfg(unix)]
    fn login_through(name: &str, shell_path: impl FnOnce(&str) -> Option<ShellPath>) -> Error {
        let folder = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("folder");
        std::os::unix::fs::symlink("/bin/sh", folder.join(name)).expect("command");
        let user = format!(
            r#"{{ exec: {{ apiVersion: client.authentication.k8s.io/v1, command: {name}, args: ["-c", "echo '{{ kind: ExecCredential, status: {{ token: fake }} }}'"], interactiveMode: Never }} }}"#
        );
        let backend = Backend {
            shell_path: shell_path(&folder.display().to_string()).map(Arc::new),
            ..backend(Duration::from_secs(20), Duration::from_secs(20))
        };

        // Nothing listens on the port, so a login that works still ends in an
        // error, but in one about the connection.
        let result = backend
            .runtime
            .block_on(backend.connect(&contexts("http://127.0.0.1:1", &user), "kind-dev"));
        std::fs::remove_dir_all(&folder).expect("clean up");
        result.expect_err("nothing listens")
    }

    #[cfg(unix)]
    #[test]
    fn a_login_command_is_found_through_the_shells_path() {
        let error = login_through("podsight-test-found", |folder| {
            let setup = format!("PATH='{folder}'");
            Some(fake_shell(&setup, Duration::from_secs(20)))
        });

        assert!(matches!(error, Error::Unreachable), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_login_command_is_named() {
        let error = login_through("podsight-test-missing", |_| None);

        assert!(
            matches!(&error, Error::LoginCommandMissing(command) if command == "podsight-test-missing"),
            "{error}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_stuck_login_command_times_out() {
        let backend = backend(Duration::from_millis(200), Duration::from_secs(20));

        let result = backend
            .runtime
            .block_on(backend.connect(&stuck_login(), "kind-dev"));

        assert!(matches!(result, Err(Error::SignInTimeout(_))));
    }

    #[cfg(unix)]
    #[test]
    fn stuck_login_commands_do_not_block_other_work() {
        let backend = backend(Duration::from_secs(20), Duration::from_secs(20));
        let contexts = stuck_login();
        // More than the runtime has workers.
        let _stuck: Vec<_> = (0..4)
            .map(|_| backend.connect(&contexts, "kind-dev"))
            .collect();
        std::thread::sleep(Duration::from_millis(300));

        // Tokio's timers run on the same workers, so measure with the clock.
        let waiting = Instant::now();
        let other = backend.spawn(async { Ok(()) });
        backend.runtime.block_on(other).expect("other work");

        assert!(waiting.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn closing_does_not_wait_for_a_stuck_login_command() {
        let backend = backend(Duration::from_secs(20), Duration::from_secs(20));
        let task = backend.connect(&stuck_login(), "kind-dev");
        std::thread::sleep(Duration::from_millis(300));

        let closing = Instant::now();
        drop(task);
        drop(backend);

        assert!(closing.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_server_name_that_does_not_exist_is_explained() {
        let backend = backend(Duration::from_secs(20), Duration::from_secs(20));
        // Names that end in .invalid never exist.
        let contexts = contexts("http://cluster.invalid", "{}");
        let result = backend
            .runtime
            .block_on(backend.connect(&contexts, "kind-dev"));
        assert!(matches!(result, Err(Error::Unreachable)), "{result:?}");
    }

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
