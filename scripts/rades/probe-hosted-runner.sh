#!/usr/bin/env bash
# Capacity probe for a disposable hosted job. The unit payload runs as the job UID.
set -eu

describe_group() {
    local label=$1 path=$2 entry meta
    for entry in . cgroup.procs cgroup.subtree_control cgroup.threads; do
        if meta=$(stat -c '%u:%a' "$path/$entry" 2>/dev/null); then
            printf 'cgroup_file scope=%s file=%s uid_mode=%s\n' "$label" "$entry" "$meta"
        fi
    done
    for entry in cgroup.controllers cgroup.subtree_control; do
        if meta=$(cat "$path/$entry" 2>/dev/null); then
            printf 'cgroup_controller scope=%s file=%s values=%s\n' "$label" "$entry" "$meta"
        fi
    done
}

unavailable() {
    printf 'delegation_detail=%s\n' "$1"
    exit 1
}

check_unit() {
    local variant=$1 unit group parent processes control
    test "$(id -u)" != 0 || unavailable root_payload
    printf 'probe_euid=%s\n' "$(id -u)"
    case "$variant" in
        subgroup) unit=rades-cgroup-subgroup.service ;;
        direct) unit=rades-cgroup-direct.service ;;
        *) unavailable unknown_variant ;;
    esac
    timeout 3s systemctl show "$unit" --no-pager \
        --property=ControlGroup,User,Delegate,DelegateControllers,DelegateSubgroup || true
    group=$(awk -F: '$1=="0" && $2=="" {print $3}' /proc/self/cgroup)
    parent="/sys/fs/cgroup/system.slice/$unit"
    case "$variant:$group" in
        "subgroup:/system.slice/$unit/probe-worker")
            describe_group subgroup "$parent/probe-worker" ;;
        "direct:/system.slice/$unit") ;;
        *) unavailable unexpected_unit_scope ;;
    esac
    describe_group unit_parent "$parent"
    test -O "$parent" || unavailable parent_not_owned
    test -w "$parent/cgroup.subtree_control" || unavailable controllers_not_writable

    if [[ $variant == direct ]]; then
        # systemd delegates the service itself. Move only this shell out of its
        # inner node so CPU, memory and PID controllers can be enabled there.
        control="$parent/probe-worker"
        mkdir -- "$control" || unavailable create_child_failed
        printf '%s\n' "$$" >"$control/cgroup.procs" || unavailable move_self_failed
        describe_group subgroup "$control"
    fi
    processes=$(cat "$parent/cgroup.procs") || unavailable parent_processes_unreadable
    test -z "$processes" || unavailable parent_contains_processes
    printf '%s\n' '+cpu +memory +pids' >"$parent/cgroup.subtree_control" ||
        unavailable controller_write_failed
    exec /usr/bin/python3 -B -m integrations.acp_supervision --check-cgroup "$parent"
}

if [[ $# == 2 && $1 == --unit-probe ]]; then
    check_unit "$2"
fi

printf 'runner=%s architecture=%s kernel=%s\n' "${RUNNER_ENVIRONMENT:-unknown}" "$(uname -m)" "$(uname -r)"
findmnt -n -o FSTYPE,OPTIONS /sys/fs/cgroup || true
if timeout 8s docker info --format 'server={{.ServerVersion}} cgroup={{.CgroupVersion}}' 2>/dev/null; then
    printf 'container_daemon=reachable\n'
else
    printf 'container_daemon=unverified\n'
fi
if [[ -c /dev/kvm && -r /dev/kvm && -w /dev/kvm ]]; then
    printf 'kvm=visible_and_accessible_to_job\n'
else
    printf 'kvm=not_accessible_to_job\n'
fi
if [[ ${RUNNER_ENVIRONMENT:-} != github-hosted || $(id -u) == 0 ]] ||
    ! sudo -n true 2>/dev/null; then
    printf 'delegation=not_attempted\n'
    exit 0
fi

systemd --version | sed -n '1p'
if timeout 3s systemctl --user show --property=Version --value >/dev/null 2>&1; then
    printf 'user_manager=reachable\n'
else
    printf 'user_manager=unavailable\n'
fi

# Compare the same Delegate request with and without DelegateSubgroup. Any
# mutation stays within a newly created unit, as its unprivileged named user.
for variant in subgroup direct; do
    properties=()
    if [[ $variant == subgroup ]]; then
        properties=(-p DelegateSubgroup=probe-worker)
    fi
    if timeout 28s sudo -n systemd-run --unit="rades-cgroup-$variant" --wait --pipe --collect \
        -p "User=$(id -un)" -p "WorkingDirectory=$(pwd)" \
        -p 'Delegate=cpu memory pids' -p RuntimeMaxSec=20 \
        "${properties[@]}" /usr/bin/bash "$PWD/scripts/rades/probe-hosted-runner.sh" \
        --unit-probe "$variant"; then
        printf 'delegation=preflight_passed variant=%s\n' "$variant"
        exit 0
    fi
    printf 'delegation=unavailable variant=%s\n' "$variant"
done
