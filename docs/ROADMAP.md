# Roadmap

Finish milestones in order. Each ends in something usable.

## M0: Skeleton (done)

- [x] Workspace, CI and contribution docs
- [x] Pick a context and see the server's version
- [x] Tokio and GPUI bridge, with cancellation

## M1: Live pods

- [x] Connection timeout and cancel button
- [x] Resolve the login shell's `PATH` at startup on macOS
- [x] Pod list in a virtualized table: name, namespace, status, restarts, age, node
- [x] Live updates through a watcher
- [x] Group pods by health, namespace or node, and filter them by name
- [x] Sort by any column, within the groups
- [x] Namespace switcher for one, several or all, that also works when listing namespaces is forbidden
- [x] Context always visible, and the namespace wherever it applies
- [x] Start page to choose a cluster, and the way back to it
- [x] Several workspaces next to each other

**Done when:** a pod created in kind appears without a refresh, restarting the cluster recovers by itself, and a list of 5,000 pods scrolls smoothly.

## M2: Understand a pod

- [x] Detail panel next to the list, with containers and conditions
- [x] Events of a pod
- [x] Explanations for `Pending`, `ImagePullBackOff`, `CrashLoopBackOff`, `OOMKilled` and failing probes
- [x] Open details in a tab of their own
- [x] Streaming logs with container choice
- [x] Search in logs, and previous-container logs
- [x] Read-only YAML with highlighting

**Done when:** for each failure above, a test manifest in `dev/failures/` produces an explanation that names the cause and a next step.

## M3: Everything else, read-only

- [x] Deployments, StatefulSets, DaemonSets, Jobs, CronJobs
- [x] Services, Ingresses, ConfigMaps, Secrets (masked), Nodes
- [x] Namespace overview: how much is in each one and how much needs attention, leading to its pods
- [x] Custom resources through API discovery
- [x] Links between related resources, with back and forward and a breadcrumb of the path taken. ⌘[ and ⌘] go back and forward, also in logs and YAML, where the text field would use them to indent. Pages of one resource, such as its logs, are not steps
- [x] Command palette with ⌘P, because ⌘K clears the logs
- [x] Hide columns, and remember that together with their widths, the order and Group by

**Done when:** a custom resource with no PodSight-specific code can be listed and inspected.

## M4: Changes

- [x] Confirmation dialog that names the context, namespace and resource
- [x] Per-context read-only mode, on by default except for `kind-` contexts
- [x] Restart, scale, delete
- [x] Edit YAML with a diff before applying

**Done when:** no change can reach a cluster without confirmation, and tests prove it.

## M5: 0.1 release

- [x] macOS app in a disk image, with the icon from `assets` (`script/package-mac.sh`)
- [x] Linux package and archive, with the icon (`script/package-linux.sh`)
- [ ] Windows installer, with the icon (`script/package-windows.iss`). It is written, but nobody has built or tried it on Windows yet
- [x] Application ID `app.podsight.desktop` on every platform
- [x] Screenshots and install instructions in the README
- [ ] Download page at podsight.app

## Later

A signed and notarized macOS app, and a signed Windows installer. Both cost money every year, so they wait until enough people use PodSight. Until then, the README explains the warnings.

Exec into a container, port forwarding, metrics over time, Helm.
