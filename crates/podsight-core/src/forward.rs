//! Makes a port of a pod available on this computer.

use std::{
    collections::HashSet,
    future::pending,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    pin::pin,
    sync::Arc,
    time::Duration,
};

use futures_util::future::{Either, select};
use k8s_openapi::api::core::v1::Pod;
use kube::{Api, api::Portforwarder};
use tokio::{
    io::{AsyncWriteExt, DuplexStream, copy_bidirectional},
    net::{TcpListener, TcpStream},
    sync::watch::{Receiver, Sender, channel},
    task::{JoinHandle, JoinSet},
    time::{sleep, timeout},
};

use crate::{
    ContainerPort, Error, PodFilter, ResourceRef, Result, ServicePort, Watch, WatchState,
    WatchedList,
};

/// Only this computer can reach it, not others in the same network.
const HERE: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// How long a pod may take to say that nothing listens on a port. After that,
/// it probably works.
const SETTLED: Duration = Duration::from_millis(700);

/// How long to wait for a pod that is ready. During an update, there can be
/// none for a moment.
const PATIENCE: Duration = Duration::from_secs(2);

/// How many pods of a Service to try for one connection.
const ATTEMPTS: usize = 3;

/// A port of a pod or a Service that can be made available on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForwardTarget {
    namespace: String,
    name: String,
    /// The one that belongs to the name.
    port: u16,
    /// Missing for a pod, which has the port itself.
    service: Option<Service>,
    is_secure: bool,
}

/// Kubernetes only forwards to pods. So for a Service, PodSight does what the
/// cluster does otherwise: it finds a pod that is ready, and its port.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Service {
    pods: PodFilter,
    /// The number or the name of the port of the pods.
    target: String,
}

impl ForwardTarget {
    /// `None` if Kubernetes can't forward this one: it only does that for TCP.
    pub fn of_pod(pod: &ResourceRef, port: &ContainerPort) -> Option<Self> {
        port.is_tcp.then(|| Self {
            namespace: pod.namespace.clone(),
            name: pod.name.clone(),
            port: port.number,
            service: None,
            is_secure: is_secure(port.number, &port.text),
        })
    }

    /// `pods` are those of the Service.
    pub fn of_service(service: &ResourceRef, pods: &PodFilter, port: &ServicePort) -> Option<Self> {
        port.is_tcp.then(|| Self {
            namespace: service.namespace.clone(),
            name: service.name.clone(),
            port: port.port,
            service: Some(Service {
                pods: pods.clone(),
                target: port.target.clone(),
            }),
            is_secure: is_secure(port.port, &port.about),
        })
    }

    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    /// Such as `Service web, port 80`.
    pub fn title(&self) -> String {
        let kind = if self.service.is_some() {
            "Service"
        } else {
            "Pod"
        };
        format!("{kind} {}, port {}", self.name, self.port)
    }

    /// What to open in a browser. Whether a program speaks HTTP at all isn't
    /// known, and neither is whether it is encrypted. This is a good guess.
    pub fn url(&self, local_port: u16) -> String {
        let scheme = if self.is_secure { "https" } else { "http" };
        format!("{scheme}://localhost:{local_port}")
    }

    pub(crate) fn pods(&self) -> Option<&PodFilter> {
        self.service.as_ref().map(|service| &service.pods)
    }
}

fn is_secure(port: u16, about: &str) -> bool {
    matches!(port, 443 | 8443) || about.contains("https")
}

/// How a forwarded port is doing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForwardState {
    /// The pod that answers, once that is known.
    pub pod: Option<String>,
    /// Why the last connection didn't work.
    pub problem: Option<String>,
}

/// Forwards a port until it is dropped.
#[must_use = "dropping a Forward stops it"]
pub struct Forward {
    port: u16,
    states: Receiver<ForwardState>,
    task: JoinHandle<()>,
}

impl Forward {
    /// The port on this computer.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Waits for another state.
    ///
    /// Works on any executor, like [`BackendTask`](crate::BackendTask).
    pub async fn next(&mut self) -> Option<ForwardState> {
        self.states.changed().await.ok()?;
        Some(self.states.borrow_and_update().clone())
    }
}

impl Drop for Forward {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// `pods` follows those of a Service. `limit` is how long the cluster may take
/// to answer.
pub(crate) async fn start(
    api: Api<Pod>,
    target: ForwardTarget,
    pods: Option<Watch<Candidate>>,
    limit: Duration,
) -> Result<Forward> {
    let listener = listen(target.port).await.map_err(Error::LocalPort)?;
    let port = listener.local_addr().map_err(Error::LocalPort)?.port();
    let (state, states) = channel(ForwardState::default());
    let forwarder = Forwarder {
        api,
        target,
        pods,
        limit,
        state,
    };
    Ok(Forward {
        port,
        states,
        task: tokio::spawn(run(Arc::new(forwarder), listener)),
    })
}

/// Takes the same number as in the cluster if it is free, because that is what
/// people expect and what programs are often set up for.
async fn listen(port: u16) -> std::io::Result<TcpListener> {
    let port = preferred(port);
    if !is_taken(port).await
        && let Ok(listener) = TcpListener::bind((HERE, port)).await
    {
        return Ok(listener);
    }
    // Any free one.
    TcpListener::bind((HERE, 0)).await
}

/// Systems keep the ports below 1024 for themselves. So 80 becomes 8080, and
/// 443 becomes 8443.
fn preferred(port: u16) -> u16 {
    if port < 1024 { port + 8000 } else { port }
}

/// Whether another program answers there. macOS lets two programs have the same
/// port if one of them listens on all addresses, and `localhost` can mean IPv6
/// too. Then it would be a matter of luck which of them gets a connection.
async fn is_taken(port: u16) -> bool {
    for address in [HERE, IpAddr::V6(Ipv6Addr::LOCALHOST)] {
        let connection = TcpStream::connect(SocketAddr::new(address, port));
        // Windows takes seconds to say that nobody is there.
        if let Ok(Ok(_)) = timeout(Duration::from_millis(300), connection).await {
            return true;
        }
    }
    false
}

async fn run(forwarder: Arc<Forwarder>, listener: TcpListener) {
    // Dropping this ends all connections.
    let mut connections = JoinSet::new();
    let first = forwarder.clone();
    // Says right away if it can't work, not only when something uses it.
    connections.spawn(async move { first.serve(None).await });
    loop {
        match listener.accept().await {
            Ok((socket, _)) => {
                let forwarder = forwarder.clone();
                connections.spawn(async move { forwarder.serve(Some(socket)).await });
            }
            // Too many open files, for example. That can pass.
            Err(error) => {
                tracing::warn!(%error, "could not accept a connection to a forwarded port");
                sleep(Duration::from_millis(200)).await;
            }
        }
        while connections.try_join_next().is_some() {}
    }
}

/// What has to be known about a pod to forward to it.
#[derive(Debug, PartialEq)]
pub(crate) struct Candidate {
    name: String,
    is_ready: bool,
    ports: Vec<(String, u16)>,
}

impl Candidate {
    pub fn new(pod: &Pod) -> Self {
        let conditions = pod.status.iter().flat_map(|it| &it.conditions).flatten();
        let mut ready = conditions.filter(|it| it.type_ == "Ready");
        let spec = pod.spec.iter();
        let containers = spec.flat_map(|spec| {
            let sidecars = spec.init_containers.iter().flatten();
            spec.containers.iter().chain(sidecars)
        });
        let ports = containers.flat_map(|container| container.ports.iter().flatten());
        let ports = ports.filter_map(|port| {
            let number = u16::try_from(port.container_port).ok()?;
            Some((port.name.clone()?, number))
        });
        Self {
            name: pod.metadata.name.clone().unwrap_or_default(),
            is_ready: pod.metadata.deletion_timestamp.is_none()
                && ready.any(|it| it.status == "True"),
            ports: ports.collect(),
        }
    }

    fn port(&self, target: &str) -> Option<u16> {
        target.parse().ok().or_else(|| {
            let mut ports = self.ports.iter();
            ports.find_map(|(name, port)| (name == target).then_some(*port))
        })
    }
}

struct Forwarder {
    api: Api<Pod>,
    target: ForwardTarget,
    pods: Option<Watch<Candidate>>,
    limit: Duration,
    state: Sender<ForwardState>,
}

/// A way to one port of a pod.
struct Tunnel {
    pod: String,
    port: u16,
    forwarder: Portforwarder,
    stream: DuplexStream,
}

/// Otherwise, its connection to the cluster would stay.
impl Drop for Tunnel {
    fn drop(&mut self) {
        self.forwarder.abort();
    }
}

impl Forwarder {
    /// Connects a program on this computer with a pod. Without a `socket`, it
    /// only finds out whether that works.
    async fn serve(&self, socket: Option<TcpStream>) {
        let result = match self.open().await {
            Ok(tunnel) => {
                self.state.send_if_modified(|state| {
                    let pod = Some(tunnel.pod.clone());
                    std::mem::replace(&mut state.pod, pod.clone()) != pod
                });
                self.carry(tunnel, socket).await
            }
            Err(error) => Err(error),
        };
        // One that worked has already said so.
        if let Err(error) = result {
            self.report(Some(error));
        }
    }

    fn report(&self, error: Option<Error>) {
        if let Some(error) = &error {
            tracing::warn!(%error, "a forwarded port did not work");
        }
        let problem = error.map(|error| error.to_string());
        self.state.send_if_modified(|state| {
            std::mem::replace(&mut state.problem, problem.clone()) != problem
        });
    }

    async fn carry(&self, mut tunnel: Tunnel, socket: Option<TcpStream>) -> Result<()> {
        let failure = tunnel.forwarder.take_error(tunnel.port);
        let failure = pin!(async {
            match failure {
                Some(failure) => match failure.await {
                    Some(message) => message,
                    // The connection has ended, and that is no failure.
                    None => pending().await,
                },
                None => pending().await,
            }
        });
        let stream = &mut tunnel.stream;
        let has_socket = socket.is_some();
        let work = pin!(async {
            let copy = pin!(async {
                let Some(mut socket) = socket else {
                    return pending().await;
                };
                // Programs hang up in the middle all the time.
                let copied = copy_bidirectional(&mut socket, stream).await;
                socket.shutdown().await.ok();
                // One that hangs up right away has found out nothing.
                if copied.is_ok_and(|(_, answer)| answer > 0) {
                    self.report(None);
                }
            });
            let settled = pin!(sleep(SETTLED));
            if let Either::Right((_, copy)) = select(copy, settled).await {
                self.report(None);
                if has_socket {
                    copy.await;
                }
            }
        });
        // If both are done, the failure counts.
        match select(failure, work).await {
            Either::Left((message, _)) => Err(self.explain(&message, &tunnel.pod, tunnel.port)),
            Either::Right(_) => Ok(()),
        }
    }

    fn explain(&self, message: &str, pod: &str, port: u16) -> Error {
        if message.to_lowercase().contains("connection refused") {
            Error::NothingListens {
                pod: pod.to_owned(),
                port,
            }
        } else {
            Error::Refused(message.trim().to_owned())
        }
    }

    async fn open(&self) -> Result<Tunnel> {
        // The cluster may not have told us yet that a pod is gone.
        let mut failed = HashSet::new();
        loop {
            let (pod, port) = self.choose(&failed).await?;
            let forwarder = timeout(self.limit, self.api.portforward(&pod, &[port])).await;
            let forwarder = forwarder
                .map_err(|_| Error::ServerTimeout(self.limit))
                .and_then(|forwarder| Ok(forwarder?));
            let error = match forwarder {
                Ok(mut forwarder) => {
                    let stream = forwarder.take_stream(port).ok_or(Error::UnknownAnswer)?;
                    return Ok(Tunnel {
                        pod,
                        port,
                        forwarder,
                        stream,
                    });
                }
                Err(error) => error,
            };
            if error.is_status(403) {
                let namespace = &self.target.namespace;
                let action = format!("forward ports in namespace {namespace}");
                return Err(Error::Forbidden(action));
            }
            failed.insert(pod);
            let is_final = matches!(error, Error::Unauthorized) || error.is_login();
            if is_final || self.pods.is_none() || failed.len() == ATTEMPTS {
                return Err(match error {
                    error if error.is_status(404) => Error::Gone,
                    error => error,
                });
            }
        }
    }

    /// The pod to use, and its port. Stays with the same one while that is
    /// possible, because some programs remember who they talk to.
    async fn choose(&self, failed: &HashSet<String>) -> Result<(String, u16)> {
        let (Some(pods), Some(service)) = (&self.pods, &self.target.service) else {
            return Ok((self.target.name.clone(), self.target.port));
        };
        let mut lists = pods.lists.clone();
        let is_known = |list: &WatchedList<Candidate>| list.state != WatchState::Loading;
        let known = timeout(self.limit, lists.wait_for(is_known)).await;
        known
            .map_err(|_| Error::ServerTimeout(self.limit))?
            .map_err(|_| Error::WatchFailed)?;
        let is_right = |pod: &&Arc<Candidate>| pod.is_ready && !failed.contains(&pod.name);
        let has_pod = |list: &WatchedList<Candidate>| list.items.iter().any(|pod| is_right(&pod));
        timeout(PATIENCE, lists.wait_for(has_pod)).await.ok();
        let list = lists.borrow();
        let last = self.state.borrow().pod.clone();
        let mut ready = list.items.iter().filter(is_right);
        let same = ready.clone().find(|pod| Some(&pod.name) == last.as_ref());
        let Some(pod) = same.or_else(|| ready.next()) else {
            return Err(match &list.state {
                WatchState::Reconnecting { message } | WatchState::Stopped { message } => {
                    Error::NoPods(message.clone())
                }
                _ => Error::NoReadyPod,
            });
        };
        let port = pod.port(&service.target);
        let port = port.ok_or_else(|| Error::NoSuchPort(service.target.clone()))?;
        Ok((pod.name.clone(), port))
    }
}

#[cfg(test)]
mod tests {
    use k8s_openapi::serde_json;

    use super::*;

    #[test]
    fn a_port_keeps_its_number_if_that_is_allowed() {
        assert_eq!(preferred(80), 8080);
        assert_eq!(preferred(443), 8443);
        assert_eq!(preferred(5432), 5432);
        assert_eq!(preferred(1024), 1024);
    }

    #[test]
    fn a_port_can_have_a_name() {
        let pod = serde_json::from_value(serde_json::json!({
            "metadata": { "name": "web-1" },
            "spec": { "containers": [
                { "name": "app", "ports": [{ "containerPort": 3000, "name": "web" }, { "containerPort": 9000 }] },
            ] },
            "status": { "conditions": [{ "type": "Ready", "status": "True" }] },
        }));
        let pod: Pod = pod.expect("a pod");
        let candidate = Candidate::new(&pod);
        assert!(candidate.is_ready);
        assert_eq!(candidate.port("web"), Some(3000));
        assert_eq!(candidate.port("8080"), Some(8080));
        assert_eq!(candidate.port("other"), None);
    }
}
