# 5. What PodSight remembers is in a small file without anything about clusters

Status: accepted, December 2026

## Context

Hidden columns, widths, the order and Group by should still be there after a restart. That is the first thing that PodSight writes to disk, and it holds credentials for real clusters. What people do with their clusters shouldn't end up in a file that gets into a backup or a screenshot by accident.

## Decision

One file, `settings.json`, in the folder that the system has for this:

- macOS: `~/Library/Application Support/PodSight/`
- Linux: `~/.config/podsight/`
- Windows: `%APPDATA%\PodSight\`

It has kinds of resources (`deployments.apps`) and titles of columns in it, and whether PodSight is always light or dark. It never has the name or address of a cluster, a context, a namespace, the name of a resource, a filter, or anything from a kubeconfig. A test checks this.

So settings are for a kind, and the same in every cluster. Columns go by their title, because a newer version of Kubernetes can add one in between.

The `dirs` crate finds the folder. GPUI already depends on it.

## Consequences

- Something that belongs to one cluster, such as the last namespace, can't be remembered this way. That needs a new decision.
- The names of custom resources can say something about a company. They are only in the file if someone changed how that list looks.
- An unknown or invalid part is ignored, so an older version can read a newer file. It leaves out what it doesn't know when it saves, though.
- If the file can't be read or written, PodSight says so in its log and works without it.
- Two copies of PodSight at the same time overwrite each other's changes. The last one wins.
