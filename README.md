<img src="assets/icon.svg" alt="" width="96">

# PodSight

A native Kubernetes desktop client that explains what is going on in your cluster. Written in Rust with [GPUI](https://github.com/zed-industries/gpui) and [kube-rs](https://github.com/kube-rs/kube).

[![CI](https://github.com/recoded-dev/podsight/actions/workflows/ci.yml/badge.svg)](https://github.com/recoded-dev/podsight/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

> [!WARNING]
> Early development. Today it connects to a cluster and shows its version. The [roadmap](docs/ROADMAP.md) shows what comes next.

## Goals

- **No account, no telemetry.** It talks only to the clusters you pick.
- **Helpful to newcomers.** It tells you why a pod is stuck, not just that it is.
- **Native and fast.** No Electron and no web view.
- **Hard to misuse.** You choose a cluster at startup, and it never changes your kubeconfig.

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
