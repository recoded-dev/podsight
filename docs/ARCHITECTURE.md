# Architecture

## Crates

| Crate | Holds | May not depend on |
|---|---|---|
| `podsight-core` | kubeconfig, clients, watchers, failure explanations | GPUI, gpui-kit |
| `podsight` | windows, views, input, theming | kube, k8s-openapi, Tokio |

The split keeps Kubernetes logic testable without a window, and keeps breaking GPUI changes out of it.

## Two async runtimes

GPUI runs its own executor on the UI thread. kube-rs needs Tokio. `Backend` owns a small Tokio runtime and is the only bridge between them:

```text
view ── cx.spawn ──► awaits BackendTask ──► this.update(cx, …) ──► cx.notify()
                          ▲
                          │ result
Backend ── Tokio runtime ─┴─ kube-rs ──► API server
```

- `Backend` methods start work on Tokio and return a `BackendTask<T>`.
- A `BackendTask` wraps a Tokio `JoinHandle`, which any executor can await.
- Dropping a `BackendTask` cancels the work. So when a user picks another cluster, the previous attempt stops.
- Entities are only updated on the UI thread, inside `this.update`.

## Live data (planned for M1)

A watch produces many updates, not one result. The intended design:

1. `Backend` runs a kube-rs `watcher` that feeds a `reflector` store.
2. It tells the UI that something changed through a Tokio `watch` channel, whose receiver works on any executor.
3. The view reads a snapshot of plain PodSight row types, not `k8s-openapi` objects.
4. Bursts are coalesced, so a busy cluster causes at most about ten redraws a second.

Dropping the subscription stops the watch. `kube-rs` reconnects after errors; the UI shows that data is stale while it does.

## Errors

`podsight_core::Error` is the only error type that reaches the UI. Its messages are for users and never contain credentials. Details go to `tracing`; run with `RUST_LOG=debug` to see them.

## Known traps

- **PATH on macOS.** Apps opened from Finder don't inherit the shell's `PATH`, so exec plugins such as `aws` or `gke-gcloud-auth-plugin` are not found, even though `cargo run` works. `Backend::with_shell_path` asks an interactive login shell for it once, in the background, and gives up after 5 seconds. The result is set only on exec plugins, because changing the app's own environment needs `unsafe`. Other shell variables, such as `AWS_PROFILE`, are not copied.
- **Errors that quote secrets.** kube-rs errors can contain an exec plugin's output or lines of the kubeconfig. `Error` replaces those messages with its own. Check what a new kube-rs error can contain before showing it.
- **Expired credentials.** An exec plugin may open a browser or wait for input. So signing in has its own, longer time limit than waiting for the server, and the user can cancel.
- **Blocking exec plugins.** `Client::try_from` runs the exec plugin and blocks its thread until the plugin exits. On a runtime worker that would stall every other task, and Tokio's timers with them, so clients are created with `spawn_blocking`. Cancelling only stops waiting: kube-rs offers no way to stop the plugin itself, which runs until it exits. `Backend` therefore shuts its runtime down without waiting.
- **Permissions.** Users often can't list namespaces or some resources. Treat "forbidden" as a normal state with its own message.
- **Proxies.** kube-rs reads `HTTPS_PROXY` and `NO_PROXY`. Without its `http-proxy` and `socks5` features it refuses to connect when a proxy is set, so keep both enabled.
