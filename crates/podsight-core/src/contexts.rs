use std::io::ErrorKind;

use kube::{
    Client, Config,
    client::AuthError,
    config::{KubeConfigOptions, Kubeconfig},
};

use crate::{
    Error, Result,
    shell_path::{ShellPath, set_path},
};

/// One entry from the user's kubeconfig.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClusterContext {
    pub name: String,
    pub cluster: String,
    /// Whether this is kubectl's `current-context`.
    pub is_current: bool,
}

/// The contexts in the user's kubeconfig. Never writes to the file.
#[derive(Clone, Debug)]
pub struct Contexts {
    kubeconfig: Kubeconfig,
}

impl Contexts {
    /// Reads `$KUBECONFIG`, falling back to `~/.kube/config`, like kubectl.
    pub fn load() -> Result<Self> {
        Ok(Self::new(Kubeconfig::read()?))
    }

    /// Parses kubeconfig YAML, for tests and pasted configs.
    pub fn from_yaml(yaml: &str) -> Result<Self> {
        Ok(Self::new(Kubeconfig::from_yaml(yaml)?))
    }

    fn new(kubeconfig: Kubeconfig) -> Self {
        Self { kubeconfig }
    }

    pub fn list(&self) -> Vec<ClusterContext> {
        let current = self.kubeconfig.current_context.as_deref();
        self.kubeconfig
            .contexts
            .iter()
            .map(|named| ClusterContext {
                name: named.name.clone(),
                cluster: named
                    .context
                    .as_ref()
                    .map(|context| context.cluster.clone())
                    .unwrap_or_default(),
                is_current: current == Some(named.name.as_str()),
            })
            .collect()
    }

    /// The namespace the user set for a context.
    pub(crate) fn namespace(&self, context: &str) -> Option<String> {
        let mut contexts = self.kubeconfig.contexts.iter();
        let named = contexts.find(|named| named.name == context)?;
        named.context.as_ref()?.namespace.clone()
    }

    /// Whether signing in to a context runs a login command.
    pub(crate) fn has_login_command(&self, context: &str) -> bool {
        let user = self
            .kubeconfig
            .contexts
            .iter()
            .find(|named| named.name == context)
            .and_then(|named| named.context.as_ref()?.user.as_ref());
        self.kubeconfig
            .auth_infos
            .iter()
            .filter(|named| Some(&named.name) == user)
            .any(|named| {
                named
                    .auth_info
                    .as_ref()
                    .is_some_and(|auth| auth.exec.is_some())
            })
    }

    /// Creates a client for one context without changing the current context.
    ///
    /// kube-rs runs the kubeconfig's login command here and blocks its thread
    /// until the command exits, so this happens on Tokio's blocking pool.
    /// Dropping the future stops waiting, but can't stop the command.
    pub(crate) async fn client(
        &self,
        context: &str,
        shell_path: Option<&ShellPath>,
    ) -> Result<Client> {
        let options = KubeConfigOptions {
            context: Some(context.to_owned()),
            ..Default::default()
        };
        let mut config = Config::from_custom_kubeconfig(self.kubeconfig.clone(), &options).await?;
        // By default, kube-rs sends a request up to 16 times if the server is
        // busy. The user confirms a change once, so it may be sent only once.
        // Everything that watches starts over by itself.
        config.default_retry = false;
        let mut command = None;
        if let Some(exec) = &mut config.auth_info.exec {
            command = exec.command.clone();
            if let Some(shell_path) = shell_path
                && let Some(path) = shell_path.get().await
            {
                set_path(exec, path);
            }
        }
        let client = tokio::task::spawn_blocking(move || Client::try_from(config))
            .await
            .map_err(|error| {
                tracing::error!(%error, "creating the client failed");
                Error::TaskFailed
            })?;
        client.map_err(|error| match (error, command) {
            (kube::Error::Auth(AuthError::AuthExecStart(error)), Some(command))
                if error.kind() == ErrorKind::NotFound =>
            {
                Error::LoginCommandMissing(command)
            }
            (error, _) => error.into(),
        })
    }
}

/// Whether Kubernetes would allow a namespace with this name.
pub fn is_namespace_name(name: &str) -> bool {
    let is_allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    (1..=63).contains(&name.len())
        && name.chars().all(is_allowed)
        && !name.starts_with('-')
        && !name.ends_with('-')
}

#[cfg(test)]
mod tests {
    #[test]
    fn namespace_names_follow_the_rules_of_kubernetes() {
        for name in ["shop", "kube-system", "team-1", "1"] {
            assert!(super::is_namespace_name(name), "{name}");
        }
        for name in [
            "",
            "-shop",
            "shop-",
            "Shop",
            "../pods",
            "a b",
            &"a".repeat(64),
        ] {
            assert!(!super::is_namespace_name(name), "{name}");
        }
    }

    use super::*;

    const KUBECONFIG: &str = r#"
apiVersion: v1
kind: Config
current-context: staging
clusters:
  - name: local
    cluster: { server: "http://127.0.0.1:1" }
contexts:
  - name: kind-dev
    context: { cluster: local, user: dev }
  - name: staging
    context: { cluster: local, user: dev }
users:
  - name: dev
    user: {}
"#;

    #[test]
    fn lists_contexts_and_marks_the_current_one() {
        let contexts = Contexts::from_yaml(KUBECONFIG).expect("valid kubeconfig");

        let listed = contexts.list();

        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].name, "kind-dev");
        assert!(!listed[0].is_current);
        assert_eq!(listed[1].name, "staging");
        assert!(listed[1].is_current);
    }

    #[test]
    fn a_broken_kubeconfig_never_shows_its_contents() {
        let broken = [
            "users:\n  - name: dev\n    user: { token: fake-token",
            "users:\n  - name: dev\n    user: { token: [fake-token] }",
            "users: fake-token",
            "users:\n  - name: dev\n    user:\n      token: fake-token\n     x: [",
        ];
        for yaml in broken {
            let message = Contexts::from_yaml(yaml).expect_err("invalid").to_string();
            assert!(!message.contains("fake"), "{message}");
            assert!(message.contains("check line"), "{message}");
        }
    }

    #[test]
    fn empty_kubeconfig_has_no_contexts() {
        assert!(Contexts::new(Kubeconfig::default()).list().is_empty());
    }
}
