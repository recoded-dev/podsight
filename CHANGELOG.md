# Changelog

This project follows [Keep a Changelog](https://keepachangelog.com) and [Semantic Versioning](https://semver.org).

## [Unreleased]

### Added

- Choose a context from your kubeconfig on the start page. "Switch cluster" in the sidebar brings you back there. If you added a cluster meanwhile, "Refresh" finds it.
- Open several workspaces next to each other, each with its own cluster and namespace. The ones in the background stay current and show how many pods need attention. ⌘T opens one, ⌘W closes it when it has no open tab in front, and ⌘1 to ⌘9 switch between them (Ctrl on Windows and Linux). Hold ⌘ to see the numbers.
- See a cluster's pods, updated live, with the same status words as `kubectl`. Pods that need attention come first: failing ones, and ones that take more than a minute to start or stop.
- Browse everything else in the cluster from the sidebar: workloads, network, config, the cluster itself and custom resources, also ones that PodSight has never heard of. Each list is live and has the columns that `kubectl` shows. You can sort, filter and group it by namespace. Events start with the latest.
- See which Deployments, StatefulSets, DaemonSets, ReplicaSets, Jobs, CronJobs and nodes need attention. They come first in their lists, and their details say what is wrong and what to do next. That includes updates that are stuck while the old pods keep running, Jobs that failed, CronJobs whose last run failed, and nodes that are low on disk space or memory.
- See from where a Service can be used, where its ports lead and which pods are behind it. If nothing answers, because no pod has its labels or none is ready, the details say so.
- See where an Ingress sends requests, and whether one of those Services does not exist.
- Read the values of a ConfigMap one below the other. Those of a Secret are hidden, and you show or copy them one at a time.
- See more about a container: click its name for the digest of its image, how much CPU and memory it uses, reserves and may use, since when it runs, its ports, command and health checks. The button next to it opens the container in a tab of its own, with its logs, events, where its environment variables come from and which files it gets from elsewhere.
- Restart a Deployment, StatefulSet or DaemonSet from the menu at the top of its details, or by right-clicking its row. PodSight first shows the context, the namespace and the resource, and what will happen. If it fails, it says why, and it never tries again by itself.
- Scale a Deployment, a StatefulSet or anything else that can be scaled, from the same menu. While you choose a number, the dialog says how many pods start or stop.
- Delete any resource from the same menu. The dialog says what is deleted along with it, and whether something makes it again: a pod of a Deployment comes back, so deleting one restarts it. For namespaces, nodes, volumes, volume claims and custom resource definitions, you type the name first. PodSight never deletes a new resource that took the name of the one you saw.
- Edit any resource as YAML, from the same menu or on its YAML page. It opens in a tab. Before anything changes, the cluster checks it, which also finds mistakes such as `replica: 3`, and PodSight shows which lines would be different. If someone else changes the resource while you type, their change stays. Hidden values stay hidden and keep their value. PodSight asks before it throws away what you typed.
- Know before you change something whether it will last. The dialog warns if an autoscaler chooses the number of pods, if something else made the resource, or if Helm, Argo CD or Flux manages it. It also says when a restart would wait for something.
- Every cluster is read-only until you allow changes with the lock below its name. Point at a disabled Edit button to see why, and to allow changes from there. The menu with actions offers it too. That lasts until you switch to another cluster or quit. Clusters made with kind allow changes from the start.
- PodSight is dark gray when your system is dark, and switches along with it. The button next to the magnifying glass at the top keeps it light or dark instead.
- Hide columns with the button next to Group by. PodSight remembers that for each kind of resource, together with the widths, the order and Group by, also after a restart. The file with these settings never has anything about your clusters in it.
- Press ⌘P (Ctrl+P on Windows and Linux), or click the magnifying glass at the top, to go to a page, a tab, a namespace, another workspace or a resource by typing a part of its name. `web shop` finds what is called web in the namespace shop. Resources are found once their page has been open.
- See on the Namespaces page how many pods each namespace has, how many of them need attention and how much CPU and memory they use. Namespaces with problems come first, and a click leads to the pods. Only pods count: a Deployment that can't make any doesn't show up here.
- Go from one resource to another: from a pod to its Deployment, its node and the Secrets it uses, from a Service or a node to its pods, from an Ingress to its Services, and from a CronJob to its Jobs. The namespace below the name is a link too, and so is the pod of a container. The arrows in the details and ⌘[ and ⌘] go back and forward (Ctrl+[ and Ctrl+] on Windows and Linux), and a path shows how you got there. Clicking a link with ⌘ (Ctrl on Windows and Linux) opens it in a tab in the background.
- See how much CPU and memory each pod uses, sort by it, and compare it with the limits of each container in the details. The cluster has to measure this, usually with metrics-server. If it doesn't, PodSight says so.
- Click a pod, or press Enter on it, to see its containers, conditions and events next to the list, updated live. The arrow keys then move through the pods, and Escape closes the details. Everything else in the cluster has details too: its columns, conditions, labels, annotations and events.
- Read the logs of a pod in its details, live. PodSight loads the last 1,000 lines and keeps at most 10,000, only in memory. The text keeps still while you scroll up, select something or search.
- Read the logs of all containers of a pod together, in the order of time. Each line starts with the name of its container.
- See what Helm installed, on the new Releases page: the chart, the version, and whether the last upgrade worked. The details explain what went wrong, and list the earlier revisions and the resources of a release. The values that were given to Helm stay hidden until you ask for them. Upgrades and rollbacks are still for Helm itself.
- See in every list which resources are part of a Helm release: they have a badge next to their name. Point at it to see which release, or click the one in the details to go there.
- Use a port of a Service or a container on your own computer: click "Forward" next to it, and open it in the browser. For a Service, PodSight moves on to another pod when the first one goes away. The status bar shows what is forwarded and whether it works. Everything stops when you switch cluster or quit.
- Read the logs of all pods of a Deployment, StatefulSet, DaemonSet, ReplicaSet or Job together, in its details. Each line starts with the last part of the pod's name. Pods that come and go during an update are followed too. PodSight reads at most 20 pods at once, and says so if there are more.
- Clear the logs on screen with a button or ⌘K (Ctrl+K on Windows and Linux). New lines keep coming, and the earlier ones can be loaded again.
- Search in the logs with ⌘F as well, and read the logs from before a container was last started again. The explanation of a crash has a button that opens the right ones.
- Read any resource as YAML, with colours, search and sections that fold. It stays current. The values of Secrets and of environment variables are hidden until you ask for them.
- Open details in a tab, by double-clicking a row or with the button in the details. Clicking a row with ⌘ (Ctrl on Windows and Linux) opens the tab in the background, like in a browser. Tabs stay current in the background and show when their pod needs attention. ⇧⌘] and ⇧⌘[ go to the next and the previous one (Ctrl+Shift+] and Ctrl+Shift+[ on Windows and Linux), and so do Ctrl+Tab and Ctrl+Shift+Tab. ⌘W closes the one in front.
- When a pod has a problem, its details start with the cause in plain words and what to do next: pods that no node can run, images that cannot be downloaded, crashes, too little memory, failing probes, and missing ConfigMaps and Secrets. Other problems show what Kubernetes itself says.
- Group pods by health, namespace or node, and filter them by name. ⌘F goes to the filter (Ctrl+F on Windows and Linux).
- Click a column's title to sort the pods, and again to turn the order around. Groups stay in place, so problems stay on top.
- Switch between namespaces next to the other pod filters, or tick several to see them together. If you are not allowed to list them, type the name. If you may not see one of them, PodSight says so and still shows the others.
- When the connection is lost, the last known pods stay visible and are marked as possibly out of date. PodSight reconnects by itself.
- Cancel a connection attempt. PodSight also gives up by itself, and says why, when a cluster doesn't answer within 15 seconds or signing in takes longer than 2 minutes.
- On Macs with an Apple chip, PodSight can be packaged as an app in a disk image. It is not signed or notarized yet, so macOS asks for confirmation the first time.
- On Linux, PodSight can be packaged for Debian and Ubuntu, and as an archive for other systems. On Windows, it can be packaged as an installer that doesn't need an administrator. That one is not signed, so Windows shows a warning first.
- On macOS, login commands such as `aws` are found when PodSight is opened from Finder. If one is missing, PodSight names it.

### Fixed

- Dividers between columns follow the pointer. The name column can be resized too, and a double-click on a divider fits the column to its text.
- ⌘Q quits PodSight (Ctrl+Q on Windows and Linux), and so does closing its window. On macOS there is now a menu bar.

### Security

- Error messages no longer quote a login command's output or lines from your kubeconfig, which could contain tokens.
- An answer from a cluster that PodSight can't read is no longer written to the terminal. It could contain the values of environment variables.
