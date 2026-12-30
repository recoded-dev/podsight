<img src="assets/icon.svg" alt="" width="96">

# PodSight

A native Kubernetes desktop client that explains what is going on in your cluster. Written in Rust with [GPUI](https://github.com/zed-industries/gpui) and [kube-rs](https://github.com/kube-rs/kube).

[![CI](https://github.com/recoded-dev/podsight/actions/workflows/ci.yml/badge.svg)](https://github.com/recoded-dev/podsight/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

> [!WARNING]
> Early development. Today it shows everything in a cluster, with logs, YAML and what is wrong. It can restart, scale, edit and delete, and asks before each change. The [roadmap](docs/ROADMAP.md) shows what comes next.

## Goals

- **No account, no telemetry.** It talks only to the clusters you pick.
- **Helpful to newcomers.** It tells you why a pod is stuck, not just that it is.
- **Native and fast.** No Electron and no web view.
- **Hard to misuse.** You choose a cluster at startup, and it never changes your kubeconfig.

## Install on macOS

There is no download yet. To make one for Macs with an Apple chip:

```sh
cargo build --release --locked
script/package-mac.sh target/release/podsight
```

This writes `target/package/podsight-macos-arm64.dmg`. Open it and drag PodSight to Applications.

The app is not signed by a registered Apple developer yet, so macOS blocks it the first time on any other Mac:

1. Open PodSight, and close the warning.
2. Go to System Settings > Privacy & Security, scroll down, and click "Open Anyway" next to the message about PodSight.
3. Confirm with your password. After that, it opens normally.

A Mac that is managed by a company may not allow this.

Opened from Finder, PodSight reads `~/.kube/config`. If you set `KUBECONFIG` in your shell, start it from a terminal instead: `/Applications/PodSight.app/Contents/MacOS/podsight`.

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
