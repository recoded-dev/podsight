# 2. Run kube-rs on its own Tokio runtime

Status: accepted, December 2026

## Context

kube-rs needs Tokio. GPUI has its own executor and polls futures on the UI thread, where Tokio's I/O and timers are not available.

## Decision

`Backend` in `podsight-core` owns a multi-threaded Tokio runtime with two workers. Its methods return a `BackendTask` that any executor can await and that cancels its work when dropped.

## Consequences

- The UI crate needs no Tokio dependency.
- Tests that go through `Backend` need `allow_parking()` and must wait in real time.
