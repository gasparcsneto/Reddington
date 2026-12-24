"""Opt-in evidence collector using the real ACP operator and a sealed bundle."""

import argparse
from contextlib import contextmanager
import json
from pathlib import Path
import signal
import subprocess
import sys
from time import monotonic

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from integrations.acp_broker import TURN_SECONDS
from integrations.acp_operator import records
from integrations.acp_supervision import ATTEMPT_NAME, LIMITS, tree_empty


def require(condition, code):
    if not condition:
        raise RuntimeError(code)


@contextmanager
def operator(command):
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, start_new_session=True) as process:
        try:
            yield process, records(process.stdout, monotonic() + TURN_SECONDS + 12)
        finally:
            # Ask the real operator to tear down its reservation before giving up.
            if process.poll() is None:
                process.send_signal(signal.SIGINT)
                try:
                    process.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=4)


class Qualification:
    def __init__(self, arguments):
        self.command = [sys.executable, "-B", "-m", "integrations.acp_operator"]
        self.cgroup = arguments.cgroup
        self.scratch = arguments.scratch
        self.journal = arguments.state / "reservation.json"
        self.digest = arguments.approved_sha256
        for name, path in vars(arguments).items():
            self.command += ["--" + name.replace("_", "-"), str(path)]

    def active(self):
        reservation = json.loads(self.journal.read_bytes())
        name = reservation["attempt"]
        require(ATTEMPT_NAME.fullmatch(name), "invalid_reservation_name")
        group = self.cgroup / name
        require(not tree_empty(group), "active_tree_not_populated")
        observed = {file: " ".join((group / file).read_text().split()) for file in LIMITS}
        require(observed == LIMITS, "effective_limits_differ")
        return name

    def removed(self, name):
        require(not (self.cgroup / name).exists() and not (self.scratch / name).exists(),
                "reservation_resources_remain")

    def stopped(self, name):
        self.removed(name)
        require(not self.journal.exists(), "reservation_journal_remains")

    def turn(self, action, previous=None):
        prompt = ("Count from 1 to 80 in words, one number per line. Do not stop early."
                  if action != "finish" else "Reply with one short sentence containing Reddington.")
        with operator(self.command) as (process, events):
            record = next(events, {})
            require(record == {"type": "ready"}, "operator_turn_not_ready:" + str(record.get("code")))
            name = self.active()
            if previous is not None:
                self.removed(previous)
                require(previous != name, "interrupted_reservation_reused")
            process.stdin.write(prompt.encode())
            process.stdin.close()
            text_events = 0
            if action != "finish":
                for record in events:
                    if record.get("type") != "text":
                        break
                    if record.get("text"):
                        text_events += 1
                        break
                require(text_events == 1 and self.active() == name, "no_text_while_active")
                if action == "interrupt":
                    process.kill()
                    require(process.wait(timeout=5) == -signal.SIGKILL, "operator_interrupt_unverified")
                    require(self.journal.exists() and (self.cgroup / name).exists(),
                            "interrupted_reservation_not_recoverable")
                    return name
                process.send_signal(signal.SIGINT)

            terminal = None
            for record in events:
                require(terminal is None, "events_follow_terminal")
                if record.get("type") == "text":
                    text_events += bool(record.get("text"))
                else:
                    terminal = record
            require(terminal and terminal.get("type") == "finished" and text_events > 0,
                    "operator_did_not_finish")
            rc = process.wait(timeout=5)
            if action == "cancel":
                require(rc == 130 and terminal["reason"] == "cancelled" and terminal["usage"] is None,
                        "active_cancel_unverified")
            else:
                usage = terminal.get("usage")
                require(rc == 0 and terminal["reason"] in {"end_turn", "max_tokens"}
                        and terminal["manifest_sha256"] == self.digest
                        and usage and usage["completion_tokens"] > 0, "real_model_turn_unverified")
            self.stopped(name)
            return {"reason": terminal["reason"], "text_events": text_events, "usage": terminal["usage"]}

    def run(self):
        check = subprocess.run(self.command + ["--check"], capture_output=True, text=True, timeout=60)
        record = json.loads(check.stdout)
        require(check.returncode == 0 and record == {
            "type": "preflight", "status": "passed", "manifest_sha256": self.digest,
        }, "operator_preflight:" + str(record.get("code")))
        completed = self.turn("finish")
        cancelled = self.turn("cancel")
        interrupted = self.turn("interrupt")
        recovered = self.turn("finish", previous=interrupted)
        print(json.dumps({"scope": "real ACP with sealed bundle and native cgroup",
                          "manifest_sha256": self.digest, "limits": LIMITS,
                          "completed": completed, "cancelled": cancelled,
                          "recovered_same_slot": recovered}))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("cgroup", "state", "scratch", "bundle", "manifest"):
        parser.add_argument("--" + flag, type=Path, required=True)
    parser.add_argument("--approved-sha256", required=True)
    args = parser.parse_args()
    try:
        Qualification(args).run()
    except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
        raise SystemExit(f"Hermes qualification failed: {error}") from None


if __name__ == "__main__":
    main()
