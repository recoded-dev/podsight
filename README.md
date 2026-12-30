<img src="assets/icon.svg" alt="" width="96">

# PodSight

A native Kubernetes desktop client that explains what is going on in your cluster. Written in Rust with [GPUI](https://github.com/zed-industries/gpui) and [kube-rs](https://github.com/kube-rs/kube).

[![CI](https://github.com/recoded-dev/podsight/actions/workflows/ci.yml/badge.svg)](https://github.com/recoded-dev/podsight/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

> [!WARNING]
> Early development. Today it shows everything in a cluster, with logs, YAML and what is wrong. It can restart, scale, edit and delete, and asks before each change. The [roadmap](docs/ROADMAP.md) shows what comes next.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/problem-dark.png">
  <img src="docs/images/problem-light.png" alt="The pods of a namespace. The details of one that failed say that the program keeps crashing, and to read the logs from before the crash.">
</picture>

Nothing changes before you have seen what will be different:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/review-dark.png">
  <img src="docs/images/review-light.png" alt="A question whether to apply changes to a Deployment. It names the context and the namespace, and shows that the replicas go from 3 to 5.">
</picture>

## Goals

- **No account, no telemetry.** It talks only to the clusters you pick.
- **Helpful to newcomers.** It tells you why a pod is stuck, not just that it is.
- **Native and fast.** No Electron and no web view.
- **Hard to misuse.** You choose a cluster at startup, and it never changes your kubeconfig.

## Install

There are no downloads yet. Until then, build it for your system first, with what [Run it from source](#run-it-from-source) lists:

```sh
cargo build --release --locked
```

### macOS

```sh
script/package-mac.sh target/release/podsight
```

This writes a disk image for Macs with an Apple chip to `target/package`. Open it and drag PodSight to Applications.

The app is not signed by a registered Apple developer, so macOS blocks it the first time on any other Mac:

1. Open PodSight, and close the warning.
2. Go to System Settings > Privacy & Security, scroll down, and click "Open Anyway" next to the message about PodSight.
3. Confirm with your password. After that, it opens normally.

A Mac that is managed by a company may not allow this.

Opened from Finder, PodSight reads `~/.kube/config`. If you set `KUBECONFIG` in your shell, start it from a terminal instead: `/Applications/PodSight.app/Contents/MacOS/podsight`.

### Linux

```sh
script/package-linux.sh target/release/podsight
```

This writes two files to `target/package`. On the same version of Debian or Ubuntu, or a newer one, install the package:

```sh
sudo apt install ./target/package/podsight-linux-*.deb
```

Elsewhere, the archive has the same files. This puts them in your home folder, without `sudo`:

```sh
tar -xzf target/package/podsight-linux-*.tar.gz -C ~/.local --strip-components=1
```

PodSight draws with Vulkan, so it needs a graphics driver that supports it.

### Windows

Install [Inno Setup 6](https://jrsoftware.org/isinfo.php), and run this in PowerShell:

```powershell
& "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /DVersion=0.1.0 script\package-windows.iss
```

This writes an installer to `target\package`. It installs PodSight only for you, so it doesn't need an administrator. It is not signed, so on another computer Windows shows a warning first: click "More info", and then "Run anyway".

## Run it from source

You need [Rust](https://rustup.rs) and a kubeconfig. Then, for your platform:

- **macOS:** Xcode, or its command line tools
- **Linux (Debian, Ubuntu):** `script/install-linux-deps.sh`
- **Windows:** Visual Studio with the "Desktop development with C++" workload

```sh
git clone https://github.com/recoded-dev/podsight
cd podsight
cargo run
```

The first build takes several minutes.

## Contributing

Contributions are welcome. Start with [CONTRIBUTING.md](CONTRIBUTING.md). Report security problems [privately](SECURITY.md).

## License

[Apache-2.0](LICENSE)
