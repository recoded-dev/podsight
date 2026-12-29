# Changelog

This project follows [Keep a Changelog](https://keepachangelog.com) and [Semantic Versioning](https://semver.org).

## [Unreleased]

### Added

- Choose a context from your kubeconfig and see the cluster's Kubernetes version.
- Cancel a connection attempt. PodSight also gives up by itself, and says why, when a cluster doesn't answer within 15 seconds or signing in takes longer than 2 minutes.
- On macOS, login commands such as `aws` are found when PodSight is opened from Finder. If one is missing, PodSight names it.

### Security

- Error messages no longer quote a login command's output or lines from your kubeconfig, which could contain tokens.
