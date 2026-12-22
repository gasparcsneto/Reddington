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
    -p 'Delegate=cpu memory pids' -p DelegateSubgroup=control -p RuntimeMaxSec=20 \
    /usr/bin/bash -euc '
        group=$(awk -F: '\''$1=="0" && $2=="" {print $3}'\'' /proc/self/cgroup)
        test "$group" = /system.slice/rades-cgroup-capability.service/control
        parent="/sys/fs/cgroup${group%/control}"
        test -O "$parent"
        processes=$(cat "$parent/cgroup.procs")
        test -z "$processes"
        printf "%s\n" "+cpu +memory +pids" > "$parent/cgroup.subtree_control"
        exec /usr/bin/python3 -B -m integrations.acp_supervision --check-cgroup "$parent"
    '; then
    printf 'delegation=preflight_passed\n'
else
    printf 'delegation=unavailable\n'
fi
