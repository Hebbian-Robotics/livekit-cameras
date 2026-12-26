#!/usr/bin/env bash
set -euo pipefail

: "${TLA2TOOLS:?Set TLA2TOOLS to the path of tla2tools.jar}"
jar=$(realpath "$TLA2TOOLS")
cd "$(dirname "$0")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp Subscriber.tla Subscriber.cfg Recovery.tla Recovery.cfg "$work/"
cd "$work"

# Require the specific TLC failure for each mutation. Syntax errors, a different
# broken property, or a mutation that passes must all fail the experiment.
check() {
    local name=$1 expected_status=$2 expected_message=$3 status=0
    shift 3
    sed "$@" "$module.cfg" > "$name.cfg"
    java -XX:+UseParallelGC -Xmx512m -jar "$jar" -config "$name.cfg" "$module" > "$name.log" 2>&1 || status=$?
    if [[ $status != "$expected_status" ]] || ! rg -Fq "$expected_message" "$name.log"; then
        cat "$name.log" >&2
        echo "Unexpected TLC result for $name (exit $status)" >&2
        exit 1
    fi
    echo "PASS $name"
    if [[ $status == 0 ]]; then
        rg '^\d+ states generated' "$name.log"
    else
        rg '^(Error: (Invariant|Temporal property)|State [0-9]+:|Back to state)' "$name.log"
    fi
}

success='Model checking completed. No error has been found.'
skip_join='s/JoinBeforeReplace = TRUE/JoinBeforeReplace = FALSE/'
allow_overlap=(-e "$skip_join" -e 's/ SingleReceiver//')

module=Subscriber
check subscriber 0 "$success" -e ''
check join_only 0 "$success" -e 's/GuardPublish = TRUE/GuardPublish = FALSE/' \
    -e 's/GuardDrop = TRUE/GuardDrop = FALSE/'
check missing_join 12 'Invariant SingleReceiver is violated' -e "$skip_join"
check overlapping_writers 0 "$success" "${allow_overlap[@]}"
check stale_write 12 'Invariant ImageIsCurrent is violated' "${allow_overlap[@]}" \
    -e 's/GuardPublish = TRUE/GuardPublish = FALSE/'
check stale_cleanup 12 'Invariant RegistrationIntact is violated' "${allow_overlap[@]}" \
    -e 's/GuardDrop = TRUE/GuardDrop = FALSE/'
check missing_cancellation 13 'Temporal property ShutdownDrains was violated' \
    -e 's/CancelOnShutdown = TRUE/CancelOnShutdown = FALSE/'

module=Recovery
check balanced_recovery 0 "$success" -e ''
check abandoned_pause 12 'Invariant ReadyReceiverEnabled is violated' \
    -e 's/RestoreOnCancel = TRUE/RestoreOnCancel = FALSE/'
check stalled_replacement 13 'Temporal property DeliveryRestored was violated' \
    -e 's/RestoreOnCancel = TRUE/RestoreOnCancel = FALSE/' -e 's/ ReadyReceiverEnabled//'
