# Product

## Why

Lens needs an account and is cluttered. Other tools assume you already know Kubernetes. PodSight is a fast, native client that needs no account and helps you understand what your cluster is doing.

It is also a learning project for native UI in Rust. When two options are equally good for users, pick the one that teaches more.

## Who it is for

Developers who deploy to Kubernetes but don't run it full time. They know what a pod is and forget which command shows why it is stuck.

## Principles

1. **Explain, don't only display.** "Pending: no node has enough memory" beats "Pending".
2. **Always show where you are.** The active context is visible on every screen, and the namespace on every screen it applies to.
3. **Safe by default.** You choose a cluster at startup. Changes need confirmation.
4. **Fast and quiet.** Lists stay smooth with thousands of rows. The app uses little when idle.
5. **Private.** No account, no telemetry. It talks only to your clusters.

## In scope for 1.0

- Connecting to any context in your kubeconfig, including cloud logins that use exec plugins
- Live lists of workloads, networking, config and custom resources
- Details with events, YAML and logs
- Forwarding ports to your own computer
- What Helm installed, and why an upgrade failed
- Plain-language explanations of common pod failures
- Restart, scale, delete and edit, with confirmation

## Out of scope for 1.0

- Installing or managing clusters
- Metrics dashboards and alerting
- Upgrades and rollbacks with Helm, and GitOps
- A plugin system
- Web or mobile versions
- AI features
