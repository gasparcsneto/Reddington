#!/usr/bin/env bash
set -euo pipefail

if [[ ${RUNNER_ENVIRONMENT:-} != github-hosted || $(id -u) == 0 ]]; then
    printf 'hermes_host=requires_disposable_hosted_runner\n' >&2
    exit 1
fi
. /etc/os-release
if [[ $ID != ubuntu || $VERSION_ID != 24.04 || $(dpkg --print-architecture) != amd64 ]]; then
    printf 'hermes_host=unexpected_runner_image\n' >&2
    exit 1
fi

version=0.9.0-1ubuntu0.3
sources=/etc/apt/sources.list.d/ubuntu.sources
installed=$(dpkg-query -W -f='${Version}' bubblewrap 2>/dev/null || true)
if [[ -z $installed ]]; then
    printf 'hermes_host=bubblewrap_missing_before_prepare\n'
    if [[ ! -r $sources ]]; then
        printf 'hermes_host=ubuntu_sources_unavailable\n' >&2
        exit 1
    fi
    apt_options=(-o "Dir::Etc::sourcelist=$sources" -o Dir::Etc::sourceparts=-
                 -o Acquire::Retries=2 -o DPkg::Lock::Timeout=30)
    sudo -n apt-get "${apt_options[@]}" -o APT::Update::Error-Mode=any -q update
    sudo -n apt-get "${apt_options[@]}" -q -y --no-install-recommends install "bubblewrap=$version"
fi
if [[ $(dpkg-query -W -f='${Version}' bubblewrap) != "$version" || ! -x /usr/bin/bwrap ]]; then
    printf 'hermes_host=bubblewrap_version_mismatch\n' >&2
    exit 1
fi

python3 -B - <<'PY'
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from integrations.stdio import sandbox_command

with TemporaryDirectory(prefix="rades-hermes-hosted-check-") as directory:
    command = sandbox_command(["/usr/bin/true"], Path(directory), [])
    subprocess.run(command, timeout=15, check=True)
PY
printf 'hermes_host=bubblewrap_sandbox_passed version=%s\n' "$version"
