#!/usr/bin/env bash
# Execute only on a disposable GitHub-hosted Ubuntu job with an owner-approved bundle.
set -euo pipefail
unit=rades-hermes-qualification
state=/run/rddq-state
scratch=/run/rddq-scratch
runtime_bundle=/run/rddq-bundle

verify_only=()
if [[ ${1:-} == --verify-only ]]; then
    verify_only=(--verify-only)
    shift
fi
bundle=${1:-}
manifest=${2:-}
digest=${3:-}
if [[ $# != 3 || ! $bundle =~ ^/[A-Za-z0-9._/-]+$ ||
      ! $manifest =~ ^/[A-Za-z0-9._/-]+$ || ! $digest =~ ^[a-f0-9]{64}$ ]]; then
    printf 'Usage: %s [--verify-only] BUNDLE_PATH MANIFEST_PATH OWNER_APPROVED_SHA256\n' "$0" >&2
    exit 2
fi
if [[ ${RUNNER_ENVIRONMENT:-} != github-hosted || $(id -u) == 0 ]]; then
    printf 'hermes=requires_disposable_hosted_runner\n' >&2
    exit 1
fi
if [[ ! -d $bundle || ! -f $manifest ]]; then
    printf 'hermes=approved_artifact_unavailable\n' >&2
    exit 1
fi
if [[ ! -x /usr/bin/bwrap ]]; then
    printf 'hermes=bubblewrap_unavailable\n' >&2
    exit 1
fi
if [[ "$bundle" != "$(realpath -e -- "$bundle")" ||
      "$manifest" != "$(realpath -e -- "$manifest")" ]]; then
    printf 'hermes=noncanonical_bundle_or_manifest_path\n' >&2
    exit 1
fi
python3 -B -m integrations.acp_manifest --manifest "$manifest" --approved-sha256 "$digest"

if [[ ${RDD_HERMES_UNIT_PAYLOAD:-} == 1 ]]; then
    if [[ "$bundle" != "$runtime_bundle" ]]; then
        printf 'hermes=unexpected_runtime_bundle_path\n' >&2
        exit 1
    fi
    group=$(awk -F: '$1=="0" && $2=="" {print $3}' /proc/self/cgroup)
    test "$group" = "/system.slice/$unit.service/probe-worker"
    parent="/sys/fs/cgroup${group%/probe-worker}"
    test -O "$parent"
    test -z "$(cat "$parent/cgroup.procs")"
    printf '%s\n' '+cpu +memory +pids' >"$parent/cgroup.subtree_control"
    operator_args=(--cgroup "$parent" --state "$state" --scratch "$scratch" --bundle "$bundle"
                   --manifest "$manifest" --approved-sha256 "$digest")
    if (( ${#verify_only[@]} )); then
        exec /usr/bin/python3 -B -m integrations.acp_operator --check "${operator_args[@]}"
    fi
    exec /usr/bin/python3 -B scripts/rades/qualify-hermes-turns.py "${operator_args[@]}"
fi

exec sudo -n systemd-run --unit="$unit" --wait --pipe --collect \
    --setenv=RUNNER_ENVIRONMENT=github-hosted --setenv=RDD_HERMES_UNIT_PAYLOAD=1 \
    -p "User=$(id -un)" -p "WorkingDirectory=$(pwd)" \
    -p 'Delegate=cpu memory pids' -p DelegateSubgroup=probe-worker \
    -p KillMode=control-group -p RuntimeMaxSec=320 -p TimeoutStopSec=8 \
    -p RuntimeDirectory=rddq-state -p RuntimeDirectoryMode=0700 \
    -p "TemporaryFileSystem=$scratch:rw,nosuid,nodev,noexec,size=64M,mode=0700,uid=$(id -u),gid=$(id -g)" \
    -p "BindReadOnlyPaths=$bundle:$runtime_bundle $manifest" \
    /usr/bin/bash "$PWD/scripts/rades/qualify-hosted-hermes.sh" "${verify_only[@]}" "$runtime_bundle" "$manifest" "$digest"
