# 1. Use GPUI with gpui-kit

Status: accepted, December 2026

## Context

The app needs large live tables, a YAML viewer, logs and split panels, drawn natively from Rust. Learning native Rust UI is a goal in itself, which rules out Tauri and other web views. We considered egui, iced, Slint and GPUI.

## Decision

Use GPUI through `gpui-kit`, which pins a matching GPUI version and provides virtualized tables, a code editor and dockable panels.

## Consequences

- Most of the hard widgets already exist.
- GPUI is pre-1.0. Expect breaking changes and thin documentation, so upgrade `gpui-kit` in its own pull request.
- The Kubernetes code stays in a separate crate, so a change of UI toolkit would not touch it.
