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

## Live data

A watch produces many updates, not one result. `Backend::watch_pods` and `watch_namespaces` return a `Watch`, which a view reads in a loop inside `cx.spawn`:

1. A Tokio task lists everything with a kube-rs `watcher` and then follows the changes.
2. It turns each resource into what the UI shows, such as a `PodRow`, and forgets the rest. Whole pods can contain passwords in environment variables, and are much larger. That is why there is no kube-rs `reflector`, which stores whole objects.
3. It sends a new `WatchedList` through a Tokio `watch` channel, whose receiver works on any executor. At most ten a second, and none when nothing visible changed.
4. Each list says whether it is `Live`, `Reconnecting` or `Stopped`. While reconnecting, the last known items stay in it.

Dropping the `Watch` stops the work.

CPU and memory use are the exception. Kubernetes' metrics API can't be watched, so `Backend::watch_usage` asks for it every 15 seconds, which is how often metrics-server measures. It hands the numbers out as a `Watch` too, so views don't notice the difference. The API is optional. Without it, PodSight says so and looks again once a minute. Numbers don't stay on screen after an error, unlike pods, because nothing would show that they are old.

`Backend::watch_resources` follows any kind of resource. It asks for tables instead of objects, see [ADR 4](adr/0004-lists-from-the-table-api.md). Only pods have a type of their own. In the UI, an `Item` is either of the two, and `Columns` says what a list shows about it.

Kubernetes can list one namespace or all of them, but not a few. So `ListView` has one `Watch` for each chosen namespace, and `WatchedList::combine` makes one list of them. This also works for users who may not see all namespaces, which watching everything and filtering it would not. Choosing one more namespace only starts one more watch. If some have stopped and the others are live, the state is `Incomplete`.

After any error the task starts over with a complete list. kube-rs could often continue by itself, but doesn't tell us when it has, so the UI couldn't say that its pods are right again. Attempts are at most 10 seconds apart. Two kinds of errors stop the watch until the user acts: failed logins, because trying again could open a browser each time, and missing permissions. A cluster that restarts can refuse everyone for a moment, so a refusal after a working connection is retried a few times first.

A connection can also die silently, for example when the computer sleeps. PodSight starts a new watch request every 30 seconds, so it notices this in about a minute. The kube-rs default would take about five.

## Changes

`Backend::change` is the only way to change a cluster, see [ADR 6](adr/0006-changes.md). The steps before it each have a type, so none can be skipped:

```text
Backend::look_up ──► Subject ──► Change ──► Confirmed ──► Backend::change
 what is there now    what to do with it     the user agreed
```

`look_up` asks for the resource again instead of using what is on screen, which can be out of date. A `Subject` holds its connection and the `uid` of the resource, so a change can't reach another cluster or another resource with the same name. A connection starts read-only unless its context starts with `kind-`, and refuses changes by itself.

Editing has one step more, because only the cluster knows what comes of it: defaults are filled in, and rules can refuse it.

```text
Subject ──► Edit ──► Backend::try_out ──► Review ──► Change
 the YAML   what the user wrote           the lines that would change
```

`try_out` sends the same request as the change itself, with `dryRun=All`, which makes Kubernetes check everything and store nothing. `edit.rs` merges what the user changed into the newest version, field by field, so that it never undoes what someone else did elsewhere in the resource. Values that can be passwords are hidden in the text. They are put back by their name, and refused rather than guessed if that isn't certain. Kubernetes quotes values in its errors, so they are hidden there as well.

A change that got no answer may have been made. `Error::of_change` tells that apart from one that never arrived.

## Window

`Workspaces` is the root view: the strip on the left and the workspace in front. The other workspaces keep their entities, so their watches go on and they are current when the user comes back. A `Workspace` passes on a change in the background only when the strip shows something different, because every notification draws the window again. Only the workspace in front may take the focus.

`ClusterView` is one connected cluster: the sidebar, the tabs and the status bar. It asks the cluster which kinds of resources it has, and again when the user comes back to the window after more than a minute, because someone may have installed something. `ListView` is a page with the list of one kind, a filter and the panel with details. Only the page on screen is followed, and the pods, which the strip with workspaces needs. Another page keeps its last items and catches up when the user returns. It tells `ClusterView` when something should open in a tab.

The chosen namespaces belong to the cluster, not to one page: every page about things in a namespace shows the same `NamespacePicker` in the same place. Nodes and namespaces themselves are not in a namespace, so it is not in the sidebar.

A `Workspace` shows either `ClusterPicker` or the `ClusterView` of the connected cluster, never both, so nothing can act on a cluster that is no longer on screen. "Switch cluster" goes back to the picker and drops the `ClusterView`, and its watches with it. There is no quicker way, such as a menu of clusters, because landing in the wrong cluster by accident is the costliest mistake here. `ResourceTable` holds the rows for gpui-kit's `DataTable`, which only draws the visible ones. That table has no groups, so a group's heading is a row too. `ListView` moves the selection past it.

`DetailsView` shows one resource in a panel next to the list. A `ResourceRef` says which one: its kind, namespace and name. What is special about pods is in `pod_overview.rs`, and `resource_overview.rs` shows the rest from what most kinds have in common, so it needs no code for a new kind. It is a new entity for each resource, so its watches stop when the user moves on. It asks for a list with a field selector that only this resource matches, instead of for the resource itself: a list also says when it is deleted, and when another one with the same name takes its place. The last details stay on screen after that. Events are found by the `uid`, so they start loading once the resource is known, and never mix with those of an earlier one. Resources without a namespace are the exception: their events are found by name, because a node reports its own events with its name as the `uid`. `ResourceTable` only has its name and status columns while the panel is open.

`explain` in `podsight-core` turns a pod and its events into a cause and a next step. It is a plain function, tested with what a real cluster reported: every manifest in `dev/failures` has a recording in `crates/podsight-core/tests/failures`, written by `dev/failures/record.sh`. To add an explanation, add a manifest, record it, and add a line to the table in the tests. Kubernetes' messages aren't an API and can change, so an unknown one falls back to its own words, and recording again after a Kubernetes release shows what changed.

`Status` does the same for workloads and nodes: a few words, a `Health`, and an `Explanation` if something is wrong. Only lists of those kinds ask for whole objects. Many of these kinds don't say when something changed. Then the time in `managedFields` tells a restart that just began from one that takes too long.

`Content` holds what the details of Services, Ingresses, ConfigMaps and Secrets show besides columns. An `Entry` of a Secret has its value, but prints without it, and the UI only asks for the text of one that the user wants to see. `PodFilter` says which pods a resource is about: those with certain labels, or those on a node. `DetailsView` follows them in a `Related` list, next to its events.

The page with namespaces is a `ListView` like the others, that also follows all pods and what they use. `totals` in `podsight-core` adds them up. If the user may not see all pods, the names are still there.

`Settings` in the core is what PodSight remembers about lists: hidden columns, widths, the order and Group by, for each kind. `preferences.rs` in the UI keeps them for the whole app and saves them in the background after a change. A `ResourceTable` starts with a copy, and `ListView` hands back the one part that the user changed, so lists in other workspaces don't move under anyone's hands. [ADR 5](adr/0005-settings-file.md) says what may be in the file.

`Palette` gets a list of everything that it can go to when it opens, from the workspace in front: a `Choice` has a name and a `Place`. It closes and reports the chosen place, and `Workspaces` passes it down to who can go there. It only knows the items of pages that were opened, because asking the cluster for every kind would load all of it.

Details are about an `About`: a resource, or one container of a pod. A container's tab follows the whole pod, because Kubernetes has no way to ask for one container, and shows only what belongs to it. `Setup` in the core says how a container is set up. The values of environment variables are left out there, because they are often passwords.

`YamlView` has two editors: one follows the cluster, and the other holds what the user types, so new versions don't move the text under their hands. Editing happens in a tab, because the panel shows something else after one click in the list. `unsent` says which edits the cluster doesn't have yet, for everything that closes a tab, a workspace or the window. The diff is part of the `Confirmation`, so an edit goes through the same dialog as every other change.

`DetailsPane` is what the panel and the tabs hold. It keeps the details behind and ahead of the ones on screen, like a tab of a browser, and draws the arrows and the path. A few steps in each direction stay loaded, with their watches. Those further away only remember what they were about and which page was open.

A `Link` in `podsight-core` is how Kubernetes points at something: with the name of a kind, which says nothing about whether it is in a namespace or where the API has it. `Kinds` holds what the cluster has and turns it into a `ResourceRef`. A link to a kind that the cluster doesn't have, or that could not be looked up, is only text. `DetailsView` emits `Follow` for a click, and the pane or the tabs do the rest. A pod names its ReplicaSet but not its Deployment. That one is in the name of the ReplicaSet, so no request is needed for it.

"Open in tab" moves the `DetailsPane` entity out of the panel and into `ClusterView::tabs`, so everything in it stays as it was. A double-click on a row does the same: the first click opens the panel, and `ListView` catches the second one before the panel or the table does, because the panel often opens under the pointer. Every tab keeps its watches, also in the background. A resource has at most one tab. Tabs belong to the `ClusterView`, so they are gone after switching to another cluster. ⌘W is handled by `Workspaces`, which first asks the workspace in front to close a tab. If the views handled it by themselves, it would depend on where the focus is whether a tab or the whole workspace closes.

A `KeyBinding` for the same key and context as one of gpui-kit's wins if it is added later. That is how Escape closes the panel before it clears the table's selection, and why `menu::init` comes after `gpui_kit::init`.

Ages and health also change without news from the cluster, so `ListView` refreshes them every 30 seconds.

## Errors

`LogStream` follows what one or more containers write, of one pod or of all pods of a workload, over one connection for each. It waits up to 3 seconds for the first lines of all of them and sorts by time. `set_sources` changes which containers it follows without losing the place in the others. A container whose pod is gone is read to its end first, because its last lines often matter most. `LogView` reads at most 20 pods at once, to spare the cluster. Lines that arrive later are never moved. It asks Kubernetes for the time of each line, so that it can continue where it was after a lost connection or a restart of the container, without repeating or missing lines. Lines are never written to disk or to `tracing`, because they can hold passwords. `LogView` shows them in gpui-kit's `Editor`, which was measured first: with 10,000 lines of 175 characters, adding lines takes about 2 ms and drawing a frame less than 5 ms. While the user scrolls up, has text selected or searches, `LogView` holds new lines back, so the text under the pointer never moves.

`Forward` makes a port in the cluster available on this computer, until it is dropped. It listens only on 127.0.0.1, and every connection gets its own WebSocket to a pod. Kubernetes only forwards to pods, so for a Service PodSight follows its pods and picks one that is ready. It opens one connection right away, to say whether it works before anyone uses it. A port that another program answers on is left alone: macOS would let both have it. `Forwards` in the UI holds the ones of a cluster, so they stop when the user leaves it. They work in read-only clusters too, because they change nothing in Kubernetes. What goes through them is never logged.

A release of Helm is not a resource. Helm keeps each revision in a Secret with the type `helm.sh/release.v1`. To PodSight it is one more kind, `ResourceKind::release()`, so lists, tabs, search and history work without extra code. `releases.rs` lists the labels of those Secrets, which say what release and revision each is, and then reads only the newest one of every release. The details read up to 20. Each can hold passwords in its values and manifest, so both are a `Manifest` with hidden values, and nothing of it is logged. Releases that Helm keeps in ConfigMaps or a database, which is a setting of Helm, don't show up.

What a release made has a badge, in lists and details. It comes from the annotations `meta.helm.sh/release-name` and `-namespace`, which are in the metadata of every row, so it costs no request. Something with an owner doesn't get one: a Deployment copies its annotations to its ReplicaSets, but Helm only knows the Deployment. The label `app.kubernetes.io/managed-by: Helm` doesn't count, because charts write it themselves, so it is also there when another tool installed the chart.

`Shared` is what all views of a connected cluster need: the `Backend`, the `Cluster`, its `Kinds` and its `Forwards`.

`Manifest` is a resource as YAML. It comes from a watch of its own that starts when the user opens the page, and is read without fixed types, so fields that PodSight doesn't know are shown too. The values of environment variables and all values of a Secret are masked, also inside the `last-applied-configuration` annotation. Passwords in other places, such as the arguments of a command, are not recognised.

The `Search` action (⌘F) belongs to the part of the window that has the focus: the page in the details if it can search, else the filter above the table. New tables follow the same rule.

A page in `DetailsView` keeps its state while another one is on screen.

`podsight_core::Error` is the only error type that reaches the UI. Its messages are for users and never contain credentials. Details go to `tracing`; run with `RUST_LOG=debug` to see them. `log_filter` always leaves out the module of kube-rs that logs whole answers.

## Known traps

- **PATH on macOS.** Apps opened from Finder don't inherit the shell's `PATH`, so exec plugins such as `aws` or `gke-gcloud-auth-plugin` are not found, even though `cargo run` works. `Backend::with_shell_path` asks an interactive login shell for it once, in the background, and gives up after 5 seconds. The result is set only on exec plugins, because changing the app's own environment needs `unsafe`. Other shell variables, such as `AWS_PROFILE`, are not copied.
- **Errors that quote secrets.** kube-rs errors can contain an exec plugin's output or lines of the kubeconfig. `Error` replaces those messages with its own. Check what a new kube-rs error can contain before showing it.
- **Expired credentials.** An exec plugin may open a browser or wait for input. So signing in has its own, longer time limit than waiting for the server, and the user can cancel.
- **Blocking exec plugins.** `Client::try_from` runs the exec plugin and blocks its thread until the plugin exits. On a runtime worker that would stall every other task, and Tokio's timers with them, so clients are created with `spawn_blocking`. Cancelling only stops waiting: kube-rs offers no way to stop the plugin itself, which runs until it exits. `Backend` therefore shuts its runtime down without waiting.
- **Permissions.** Users often can't list namespaces or some resources. Treat "forbidden" as a normal state with its own message.
- **Proxies.** kube-rs reads `HTTPS_PROXY` and `NO_PROXY`. Without its `http-proxy` and `socks5` features it refuses to connect when a proxy is set, so keep both enabled.
