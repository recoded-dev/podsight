# 4. Lists come as tables from the server

Status: accepted, December 2026

## Context

PodSight should list every kind of resource, also custom ones that didn't exist when it was built. For each kind, someone has to decide which columns say something useful.

There are three ways to get there:

- Write a type and columns for each kind. That never covers custom resources.
- Fetch whole objects and guess columns from them. A list of 5,000 objects is large, and the guess is often poor.
- Ask the API server for a table. This is what `kubectl get` does. The author of a kind chose the columns, and for custom resources they are in the definition (`additionalPrinterColumns`).

## Decision

Lists use the Table API (`meta.k8s.io/v1`), for every kind except pods. Pods keep their own type, because PodSight says more about them than a table does.

We ask for the metadata of each object next to its cells. The name, namespace and age come from there. The server writes an age as text, which would be out of date a minute later. Columns such as "Last Seen" only exist as text, so PodSight turns those back into a moment.

kube-rs can't read tables, so `table.rs` in `podsight-core` makes these requests: a list in pages, and then a watch that goes on from there.

## Consequences

- A new kind works without a release of PodSight.
- The values of Secrets are never part of a list, only how many there are.
- Lists are small, also for large objects.
- The columns are the server's words, so they differ between versions of Kubernetes and are not always clear.
- We maintain about 250 lines that kube-rs has for typed objects. Reading an answer is done there as well, because kube-rs writes answers it can't read to its log, and those may hold secrets.
- If kube-rs gets support for tables, `table.rs` can go.
