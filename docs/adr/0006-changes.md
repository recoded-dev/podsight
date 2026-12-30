# 6. Changes go through one function, and only after a confirmation

Status: accepted, December 2026

## Context

Until now, PodSight could only read. Restarting, scaling, deleting and editing can break something that people depend on. The most expensive mistakes are changing the wrong cluster, changing something by accident, and changing something else than what was on screen.

A dialog alone doesn't prevent these. Someone can forget it when adding the next button.

## Decision

**One way out.** `Backend::change` is the only method that sends anything but a read to a cluster. It takes a `Confirmed`, which can only be made from a `Change`, which can only be made from a `Subject`: what the cluster said about one resource a moment ago. Each holds the one before it, so a change can't end up in another cluster, and Rust doesn't allow sending a `Confirmed` twice.

**Read-only by default.** The connection itself refuses changes until the user allows them, except for contexts that start with `kind-`. `Backend::change` checks this, not only the UI. PodSight doesn't remember that changes were allowed: they are allowed for one connection, until the user switches to another cluster or quits. Remembering would mean writing names of clusters to disk, which [ADR 5](0005-settings-file.md) rules out, and a cluster that was safe to change last month may not be now.

**The same resource.** Every change carries the `uid` of the resource. Kubernetes refuses it when another one took the same name.

**Once.** kube-rs repeats requests by itself when a server is busy. We turned that off, for reading too, because both use one connection and a second one could make the user sign in twice. If the answer to a change doesn't arrive, PodSight says that it doesn't know whether the change was made.

## Consequences

- A new kind of change needs a function on `Subject`, and gets the rest for free.
- Rust can't tell whether `Change::confirm` was called by a dialog. Only `confirm.rs` in the UI may do that, and UI tests check for every kind of change that nothing is sent before the user agrees.
- A name that starts with `kind-` is only a name. Someone can give it to any cluster. Changes still need confirmation there.
- When a server is busy, lists start over instead of waiting for one request. They did that already for every other error.
