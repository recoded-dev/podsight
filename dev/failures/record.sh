#!/bin/sh
# Saves what a cluster says about the pods in this folder, for the tests of
# the explanations. Run it against a local kind cluster:
#
#   kubectl --context kind-NAME apply -f dev/failures/
#   (wait 15 minutes: Kubernetes then stops reporting every failure, which is
#   the hardest to explain)
#   dev/failures/record.sh kind-NAME
#
# Other options for kubectl can follow the context. Needs jq.
set -eu

context=$1
shift
case $context in
    kind-*) ;;
    *)
        echo "Only use this with a kind cluster." >&2
        exit 1
        ;;
esac

here=$(cd "$(dirname "$0")" && pwd)
to=${RECORD_TO:-$here/../../crates/podsight-core/tests/failures}
mkdir -p "$to"
for manifest in "$here"/*.yaml; do
    name=$(basename "$manifest" .yaml)
    pod=$(kubectl --context "$context" "$@" get pod "$name" -o json)
    uid=$(printf "%s" "$pod" | jq -r .metadata.uid)
    events=$(kubectl --context "$context" "$@" get events -o json \
        --field-selector "involvedObject.uid=$uid")
    # The annotation repeats the whole manifest.
    jq -n --argjson pod "$pod" --argjson events "$events" \
        '{ pod: ($pod | del(.metadata.annotations, .metadata.managedFields)),
           events: [$events.items[] | del(.metadata.managedFields)] }' \
        >"$to/$name.json"
done
