"""Join the disposable lab tailnet with pinned Tailscale and GitHub OIDC."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
from urllib.parse import parse_qsl, urlencode, urlsplit, urlunsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener

from postgres_multihost_smoke import ROLE, command, run_suffix, verify_workflow, wait_for

RELEASE = "tailscale_1.104.4_amd64"
DIGEST = "624ea093d47d62cf56f17b8332d74b8decda4a1faa610ebc60a1de334b2b3dc9"
UNIT = "rades-pg-tailnet.service"


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *_args, **_kwargs):
        return None


def install_client(directory):
    archive = directory / "tailscale.tgz"
    command("curl", "--disable", "--fail", "--silent", "--proto", "=https",
            "--max-time", "75", "--max-filesize", "65000000", "--output", str(archive),
            f"https://pkgs.tailscale.com/stable/{RELEASE}.tgz", timeout=80)
    with archive.open("rb") as file:
        if hashlib.file_digest(file, "sha256").hexdigest() != DIGEST:
            raise RuntimeError("tailnet package integrity check failed")
    with tarfile.open(archive, "r:gz") as contents:
        for name in ("tailscale", "tailscaled"):
            records = [member for member in contents.getmembers() if member.name == f"{RELEASE}/{name}"]
            if len(records) != 1 or not records[0].isfile() or not 0 < records[0].size <= 100_000_000:
                raise RuntimeError("tailnet package member check failed")
            path = directory / name
            with contents.extractfile(records[0]) as source, path.open("xb") as target:
                shutil.copyfileobj(source, target)
            path.chmod(0o700)
    archive.unlink()


def oidc_request(url, audience, authorization):
    parsed = urlsplit(url)
    host = parsed.hostname or ""
    if (parsed.scheme != "https" or not host.endswith(".actions.githubusercontent.com")
            or parsed.username or parsed.password or parsed.port is not None or parsed.fragment):
        raise RuntimeError("unexpected GitHub OIDC endpoint")
    parameters = parse_qsl(parsed.query, keep_blank_values=True)
    if not audience or len(audience) > 256 or any(key == "audience" for key, _ in parameters):
        raise RuntimeError("invalid GitHub OIDC audience")
    request_url = urlunsplit(parsed._replace(query=urlencode([*parameters, ("audience", audience)])))
    request = Request(request_url, headers={"Authorization": "Bearer " + authorization})
    with build_opener(NoRedirect()).open(request, timeout=12) as response:
        value = json.loads(response.read(16_384))["value"]
    if not re.fullmatch(r"[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+", value):
        raise RuntimeError("invalid GitHub OIDC response")
    return value


def connect(directory, role):
    directory.mkdir(mode=0o700)
    client_id = os.environ["RADES_TS_CLIENT_ID"]
    if not re.fullmatch(r"[A-Za-z0-9._-]{1,128}", client_id):
        raise RuntimeError("invalid tailnet workload identity")
    install_client(directory)
    socket = directory / "tailscale.sock"
    command("sudo", "systemd-run", "--quiet", "--collect", "--unit=" + UNIT,
            "--property=RuntimeMaxSec=1200", str(directory / "tailscaled"),
            "--state=mem:", f"--socket={socket}", "--tun=tailscale0")
    wait_for(lambda: True if socket.is_socket() else None, 10, "tailnet daemon socket")
    token = oidc_request(os.environ["ACTIONS_ID_TOKEN_REQUEST_URL"], os.environ["RADES_TS_AUDIENCE"],
                         os.environ["ACTIONS_ID_TOKEN_REQUEST_TOKEN"])
    token_path = directory / "id-token"
    try:
        descriptor = os.open(token_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(descriptor, "w", encoding="ascii") as file:
            file.write(token)
        result = command("sudo", str(directory / "tailscale"), f"--socket={socket}", "up",
                         "--accept-routes=false", "--accept-dns=false", "--ssh=false", "--timeout=45s",
                         "--client-id=" + client_id + "?preauthorized=true&ephemeral=true",
                         f"--id-token=file:{token_path}", f"--advertise-tags=tag:rades-pg-{role}",
                         f"--hostname=rdd-pg-{role}-{run_suffix()}", timeout=50, check=False)
        if result.returncode:
            diagnostic = (result.stdout + result.stderr).lower()
            code = ("federation_denied" if b"unauthoriz" in diagnostic or b"invalid_grant" in diagnostic
                    else "argument_rejected" if b"flag provided" in diagnostic else "connection_failed")
            raise RuntimeError("tailnet startup: " + code)
    finally:
        token_path.unlink(missing_ok=True)
    print("tailnet_wif=connected routes=false dns=false ssh=false", flush=True)


def cleanup(directory):
    if not directory.exists():
        return
    socket = directory / "tailscale.sock"
    try:
        if socket.is_socket():
            command("sudo", str(directory / "tailscale"), f"--socket={socket}", "logout", timeout=20)
    finally:
        try:
            if command("systemctl", "is-active", "--quiet", UNIT, check=False).returncode == 0:
                command("sudo", "systemctl", "stop", UNIT, timeout=15)
        finally:
            shutil.rmtree(directory)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", choices=("connect", "cleanup"))
    parser.add_argument("role", choices=ROLE)
    args = parser.parse_args()
    os.umask(0o077)
    try:
        verify_workflow()
        directory = Path(os.environ["RUNNER_TEMP"]) / "rades-pg-tailnet"
        if directory.is_symlink():
            raise RuntimeError("tailnet requires the private runner directory")
        if args.stage == "connect":
            connect(directory, args.role)
        else:
            cleanup(directory)
    except (KeyError, OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        # HTTP and CLI diagnostics may contain data from authentication responses.
        detail = str(error) if type(error) is RuntimeError else type(error).__name__
        parser.exit(1, f"tailnet {args.stage}: {detail}\n")


if __name__ == "__main__":
    main()
