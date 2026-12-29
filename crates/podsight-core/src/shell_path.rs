use std::{collections::HashMap, ffi::OsString, fs::File, process::Stdio, time::Duration};

use kube::config::ExecConfig;
use tokio::{io::AsyncReadExt, process::Command, sync::OnceCell, time::timeout};

const START: &str = "__PODSIGHT_PATH_START__";
const END: &str = "__PODSIGHT_PATH_END__";
/// Shell setup files may print anything, so mark where the answer is.
/// `printenv` gives the same format in every shell, including fish.
const PRINT_PATH: &str =
    "printf __PODSIGHT_PATH_START__; /usr/bin/printenv PATH; printf __PODSIGHT_PATH_END__";

/// The `PATH` the user has in a terminal, for running login commands.
///
/// macOS starts apps from Finder with a minimal `PATH`, so commands such as
/// `aws` are not found. This asks the user's shell for the real one, once.
pub(crate) struct ShellPath {
    program: OsString,
    args: Vec<String>,
    limit: Duration,
    found: OnceCell<Option<String>>,
}

impl ShellPath {
    /// Returns `None` when the app already has the right `PATH`: on other
    /// systems, and when it was started from a terminal.
    pub(crate) fn detect() -> Option<Self> {
        // Opening this only works for programs that belong to a terminal.
        if !cfg!(target_os = "macos") || File::open("/dev/tty").is_ok() {
            return None;
        }
        let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/zsh".into());
        // Many tools extend PATH in .zshrc, which only interactive shells read.
        let args = ["-l", "-i", "-c", PRINT_PATH].map(str::to_owned).to_vec();
        Some(Self::new(shell, args, Duration::from_secs(5)))
    }

    fn new(program: OsString, args: Vec<String>, limit: Duration) -> Self {
        Self {
            program,
            args,
            limit,
            found: OnceCell::new(),
        }
    }

    /// Waits for the shell's answer. `None` means it gave none in time.
    pub(crate) async fn get(&self) -> Option<&str> {
        self.found
            .get_or_init(|| async {
                let answer = timeout(self.limit, self.ask()).await.ok().flatten();
                if answer.is_none() {
                    tracing::warn!("could not get PATH from the login shell");
                }
                let inherited = std::env::var("PATH").unwrap_or_default();
                answer.map(|path| merge(&path, &inherited))
            })
            .await
            .as_deref()
    }

    async fn ask(&self) -> Option<String> {
        let mut shell = Command::new(&self.program)
            .args(&self.args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        let mut stdout = shell.stdout.take()?;
        let mut output = Vec::new();
        // Stop at the end marker, not at the end of the output: a program that
        // a setup file leaves running can keep the output open.
        while stdout.read_buf(&mut output).await.ok()? > 0 {
            if let Some(path) = extract(&output) {
                return Some(path);
            }
        }
        None
    }
}

/// Lets a login command, and the programs it starts, be found through `path`.
/// A `PATH` that the kubeconfig sets for the command wins.
pub(crate) fn set_path(exec: &mut ExecConfig, path: &str) {
    let env = exec.env.get_or_insert_default();
    let is_path = |entry: &HashMap<String, String>| entry.get("name").is_some_and(|n| n == "PATH");
    if !env.iter().any(is_path) {
        env.push(HashMap::from([
            ("name".to_owned(), "PATH".to_owned()),
            ("value".to_owned(), path.to_owned()),
        ]));
    }
}

fn extract(output: &[u8]) -> Option<String> {
    let output = str::from_utf8(output).ok()?;
    let (_, answer) = output.split_once(START)?;
    let (path, _) = answer.split_once(END)?;
    let path = path.trim_end_matches('\n');
    (!path.is_empty()).then(|| path.to_owned())
}

/// All folders of `first`, then those only in `second`. Leaves out empty
/// entries, because they stand for the current folder.
fn merge(first: &str, second: &str) -> String {
    let mut folders: Vec<&str> = Vec::new();
    for folder in first.split(':').chain(second.split(':')) {
        if !folder.is_empty() && !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    folders.join(":")
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::Instant;

    use super::*;

    /// A stand-in for the user's shell. `setup` plays the role of `.zshrc`.
    pub(crate) fn fake_shell(setup: &str, limit: Duration) -> ShellPath {
        let script = format!("{setup}\n{PRINT_PATH}");
        ShellPath::new("/bin/sh".into(), vec!["-c".into(), script], limit)
    }

    fn block_on<T>(future: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(future)
    }

    #[test]
    fn finds_the_answer_between_other_output() {
        let output = format!("Welcome!\n{START}/a:/b c\n{END}bye");
        assert_eq!(extract(output.as_bytes()).as_deref(), Some("/a:/b c"));
        assert_eq!(extract(format!("{START}/a:/b").as_bytes()), None);
        assert_eq!(extract(format!("{START}\n{END}").as_bytes()), None);
        assert_eq!(extract(b"no answer"), None);
    }

    #[test]
    fn merging_keeps_the_order_and_drops_repeats() {
        assert_eq!(
            merge("/shell:/usr/bin", "/usr/bin:/app"),
            "/shell:/usr/bin:/app"
        );
        assert_eq!(merge("/shell::", ":/app"), "/shell:/app");
    }

    #[test]
    fn a_path_from_the_kubeconfig_wins() {
        let entry = |name: &str, value: &str| {
            [("name", name), ("value", value)]
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .into()
        };
        let mut exec = ExecConfig::default();
        set_path(&mut exec, "/shell");
        assert_eq!(exec.env, Some(vec![entry("PATH", "/shell")]));

        let own = Some(vec![entry("PATH", "/own")]);
        let mut exec = ExecConfig {
            env: own.clone(),
            ..Default::default()
        };
        set_path(&mut exec, "/shell");
        assert_eq!(exec.env, own);
    }

    #[cfg(unix)]
    #[test]
    fn reads_path_from_a_shell_that_prints_other_text() {
        let shell = fake_shell("echo Welcome; PATH=/from-shell", Duration::from_secs(20));
        let path = block_on(shell.get()).map(str::to_owned).expect("an answer");
        assert!(path.starts_with("/from-shell:"), "{path}");
    }

    #[cfg(unix)]
    #[test]
    fn a_program_left_running_does_not_delay_the_answer() {
        let started = Instant::now();
        let shell = fake_shell("sleep 5 &", Duration::from_secs(20));
        assert!(block_on(shell.get()).is_some());
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_that_fails_or_does_not_exist_gives_no_answer() {
        let limit = Duration::from_secs(20);
        assert_eq!(block_on(fake_shell("exit 1", limit).get()), None);
        let missing = ShellPath::new("/nonexistent/shell".into(), Vec::new(), limit);
        assert_eq!(block_on(missing.get()), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_that_hangs_is_stopped() {
        let id = std::env::temp_dir().join(format!("podsight-shell-{}", std::process::id()));
        let setup = format!("echo $$ > '{}'; exec sleep 5", id.display());
        block_on(async {
            assert_eq!(fake_shell(&setup, Duration::from_secs(1)).get().await, None);
            let shell = std::fs::read_to_string(&id).expect("the shell started");
            std::fs::remove_file(&id).expect("clean up");
            let started = Instant::now();
            loop {
                let running = Command::new("kill")
                    .args(["-0", shell.trim()])
                    .stderr(Stdio::null())
                    .status()
                    .await
                    .expect("kill");
                if !running.success() {
                    break;
                }
                assert!(started.elapsed() < Duration::from_secs(3), "still running");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
    }
}
