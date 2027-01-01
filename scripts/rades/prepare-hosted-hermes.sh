#!/usr/bin/env bash
set -euo pipefail

if [[ ${RUNNER_ENVIRONMENT:-} != github-hosted || $(id -u) == 0 ]]; then
    printf 'hermes_host=requires_disposable_hosted_runner\n' >&2
    exit 1
fi
. /etc/os-release
if [[ $ID != ubuntu || $VERSION_ID != 26.04 || $(dpkg --print-architecture) != amd64 ]]; then
    printf 'hermes_host=unexpected_runner_image\n' >&2
    exit 1
fi

if [[ ! -x /usr/bin/bwrap ]]; then
    printf 'hermes_host=bubblewrap_missing\n' >&2
    exit 1
fi
version=$(dpkg-query -W -f='${Version}' bubblewrap)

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
