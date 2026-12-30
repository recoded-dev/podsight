# PodSight

A native Kubernetes desktop client in Rust, built with GPUI, gpui-kit and kube-rs. For people who find `kubectl` and existing GUIs hard to approach: it should explain what is wrong, not only show a status.

Read before planning work:

- `docs/PRODUCT.md`: who it is for, what is in and out of scope
- `docs/ARCHITECTURE.md`: crates, async model, data flow
- `docs/ROADMAP.md`: milestones and acceptance criteria. Work on the first unfinished one
- `docs/adr/`: decisions already made. Don't reopen one without new evidence

## Commands

```sh
cargo run                                                  # start the app
cargo test --workspace --locked                            # all tests, no cluster needed
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo fmt --all
```

A change is done when the last three pass. The first build takes several minutes; that is normal.

## Architecture rules

- `podsight-core` holds all Kubernetes logic and must never depend on GPUI. `podsight` holds the UI and must never depend on `kube`, `k8s-openapi` or `tokio`.
- kube-rs needs Tokio, and GPUI has its own executor. Every Kubernetes call goes through `Backend`, which returns a `BackendTask`. Await that inside `cx.spawn`.
- Never block or do I/O in `render` or an event handler.
- Dropping a `BackendTask` or GPUI `Task` cancels it. Store it in the view that needs it. Use `.detach()` only when the work should outlive the view.
- Keep live data current with kube-rs watchers, not polling.

## GPUI and gpui-kit

- Depend only on `gpui-kit`, which pins and re-exports GPUI. Never add `gpui` directly.
- These APIs change quickly and your memory of them is likely out of date. Use the `gpui-kit` skill if it is installed, and check the source of the locked version in `~/.cargo/registry/src/` before guessing.
- Take icons from `gpui_kit::component::IconName`. The larger `gpui_kit::assets::IconName` also compiles, but most of its icons show nothing until you add them to `crates/podsight/src/icons.rs`.
- Use a gpui-kit component before writing your own, and theme colours (`cx.theme()`) rather than fixed ones.

## Safety

This app holds credentials for real clusters.

- Never run the app, `kubectl` or tests against a cluster other than a local `kind` one. Contexts must start with `kind-`. Ask if you need anything else.
- Never read, print or copy the user's kubeconfig. Tests use inline kubeconfigs with fake data.
- Never log or display tokens, certificates or Secret values. Secrets are masked until the user reveals them.
- The app never writes to the kubeconfig and never changes the current context.
- Anything that changes a cluster shows the context, namespace and resource, and needs confirmation.
- No telemetry, no accounts, no network traffic except to the clusters the user picks.

## Tests

- Put logic in `podsight-core` or plain functions and test it with `#[test]`.
- Test UI flows with `#[gpui_kit::test]` against the real view. Follow `crates/podsight/tests/pods.rs`, which uses the fake cluster in `crates/podsight-core/tests/fake_cluster/`.
- gpui-kit's `wait_for` uses a simulated clock that Tokio and the network ignore. When a test waits on `Backend`, use `wait_for_label` in `crates/podsight/tests/support/mod.rs`.
- A bug fix starts with a failing test.

## Working style

- One milestone item per commit, small enough to review. The maintainer's work goes straight to `main`, without a branch or pull request, once the three checks above pass. Afterwards, look at CI: it also tests Linux and Windows. Everyone else follows `CONTRIBUTING.md`.
- Conventional Commits: `feat:`, `fix:`, `docs:`, `refactor:`, `test:`, `chore:`.
- Update `CHANGELOG.md` for anything a user would notice.
- Ask before adding a dependency. Say what it replaces and check its license against `deny.toml`.
- Record decisions that are costly to reverse as a new file in `docs/adr/`.
- The maintainer is learning both Rust GUI work and Kubernetes. Explain the reasoning behind non-obvious choices in the commit message, and in the pull request if there is one.
