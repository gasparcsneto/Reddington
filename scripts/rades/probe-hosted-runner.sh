#!/usr/bin/env bash
# Capability check for the existing disposable GitHub-hosted Ubuntu job.
set -eu

printf 'runner=%s architecture=%s\n' "${RUNNER_ENVIRONMENT:-unknown}" "$(uname -m)"
findmnt -n -o FSTYPE,OPTIONS /sys/fs/cgroup || true
if timeout 8s docker info --format 'server={{.ServerVersion}} cgroup={{.CgroupVersion}}' 2>/dev/null; then
    printf 'container_daemon=reachable\n'
else
    printf 'container_daemon=unverified\n'
fi

if [[ ${RUNNER_ENVIRONMENT:-} != github-hosted || $(id -u) == 0 ]] ||
    ! sudo -n true 2>/dev/null; then
    printf 'delegation=not_attempted\n'
    exit 0
fi

if sudo -n systemd-run --unit=rades-cgroup-capability --wait --pipe --collect \
    -p "User=$(id -u)" -p "WorkingDirectory=$(pwd)" \
    -p 'Delegate=cpu memory pids' -p DelegateSubgroup=probe-worker -p RuntimeMaxSec=20 \
    /usr/bin/bash -euc '
        unavailable() {
            printf "delegation_detail=%s\n" "$1"
            exit 1
        }
        group=$(awk -F: '\''$1=="0" && $2=="" {print $3}'\'' /proc/self/cgroup)
        case "$group" in
            /system.slice/rades-cgroup-capability.service/probe-worker) ;;
            /system.slice/rades-cgroup-capability.service) unavailable subgroup_missing ;;
            *) unavailable unexpected_unit_scope ;;
        esac
        parent="/sys/fs/cgroup${group%/probe-worker}"
        test -O "$parent" || unavailable parent_not_owned
        processes=$(cat "$parent/cgroup.procs") || unavailable parent_processes_unreadable
        test -z "$processes" || unavailable parent_contains_processes
        printf "%s\n" "+cpu +memory +pids" > "$parent/cgroup.subtree_control" ||
            unavailable controller_write_failed
        exec /usr/bin/python3 -B -m integrations.acp_supervision --check-cgroup "$parent"
    '; then
    printf 'delegation=preflight_passed\n'
else
    printf 'delegation=unavailable\n'
fi
