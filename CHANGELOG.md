# Changelog

This project follows [Keep a Changelog](https://keepachangelog.com) and [Semantic Versioning](https://semver.org).

## [Unreleased]

### Added

- Choose a context from your kubeconfig on the start page. "Switch cluster" in the sidebar brings you back there.
- See a cluster's pods, updated live, with the same status words as `kubectl`. Pods that need attention come first: failing ones, and ones that take more than a minute to start or stop.
- Group pods by health, namespace or node, and filter them by name.
- Switch between namespaces from the sidebar. If you are not allowed to list them, type the name.
- When the connection is lost, the last known pods stay visible and are marked as possibly out of date. PodSight reconnects by itself.
- Cancel a connection attempt. PodSight also gives up by itself, and says why, when a cluster doesn't answer within 15 seconds or signing in takes longer than 2 minutes.
- On macOS, login commands such as `aws` are found when PodSight is opened from Finder. If one is missing, PodSight names it.

### Security

- Error messages no longer quote a login command's output or lines from your kubeconfig, which could contain tokens.
