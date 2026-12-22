#!/usr/bin/env bash
# Read-only checks on the approved host, run as the unprivileged operator.
set -euo pipefail

usage() {
    printf '%s\n' 'Usage: check-hermes-executor.sh CGROUP [STATE SCRATCH BUNDLE MANIFEST APPROVED_SHA256]'
}

if [[ ${1:-} == --help && $# == 1 ]]; then
    usage
    exit 0
fi
if [[ $# != 1 && $# != 6 ]]; then
    usage >&2
    exit 2
fi

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."
if [[ $# == 1 ]]; then
    exec /usr/bin/python3 -B -m integrations.acp_supervision --check-cgroup "$1"
fi
exec /usr/bin/python3 -B -m integrations.acp_operator --check \
    --cgroup "$1" --state "$2" --scratch "$3" --bundle "$4" \
    --manifest "$5" --approved-sha256 "$6"
