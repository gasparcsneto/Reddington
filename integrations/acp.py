"""Operator-run ACP v1 supervisor. No subprocess is exposed to the web API."""
import argparse
import contextlib
import json
import os
from pathlib import Path
import resource
import selectors
import signal
import subprocess
import sys
import tempfile
import time

FRAME_BYTES = 65_536
MAX_EVENTS = 128
MAX_PROMPT_BYTES = 8_192
PEER_HOME = "/home/acp"


class ProtocolError(RuntimeError):
    """A peer failed its bounded protocol contract."""


def limited_exec(command):
    # This launches in a fresh process before any peer code. It is a resource
    # boundary, not a filesystem or network sandbox.
    for restrict, amount in (
        (resource.RLIMIT_CPU, 60), (resource.RLIMIT_AS, 1_610_612_736),
        (resource.RLIMIT_FSIZE, 33_554_432), (resource.RLIMIT_NOFILE, 64),
        (resource.RLIMIT_CORE, 0),
    ):
        resource.setrlimit(restrict, (amount, amount))
    os.execv(command[0], command)


def sandbox_command(command, profile, runtimes):
    """Deny host networking and mount only system runtime and operator inputs."""
    launcher = Path("/usr/bin/bwrap")
    if not launcher.is_file():
        raise ProtocolError("ACP requires Bubblewrap with user and network namespaces")
    mounts = [
        str(launcher), "--unshare-all", "--die-with-parent", "--new-session",
        "--cap-drop", "ALL", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp",
    ]
    for system in ("/usr", "/lib", "/lib64", "/bin"):
        if Path(system).exists():
            mounts.extend(("--ro-bind", system, system))
    for path in runtimes:
        source = path.resolve(strict=True)
        if source == Path("/") or not path.is_absolute():
            raise ProtocolError("ACP runtime mounts must be explicit absolute paths below root")
        mounts.extend(("--ro-bind", str(source), str(path)))
    home = profile.resolve(strict=True)
    if home == Path("/") or not home.is_dir():
        raise ProtocolError("ACP profile must be a dedicated directory")
    return [*mounts, "--bind", str(home), PEER_HOME, "--chdir", PEER_HOME,
            "--clearenv", "--setenv", "HOME", PEER_HOME, "--setenv", "HERMES_HOME", PEER_HOME,
            "--setenv", "PATH", "/usr/bin:/bin", "--", *command]


class Client:
    def __init__(self, command, workdir, profile, timeout=10, peer_workdir=None):
        self.timeout = timeout
        local_cwd = str(Path(workdir).resolve())
        self.cwd = peer_workdir or local_cwd
        self.child = subprocess.Popen(
            [sys.executable, str(Path(__file__).resolve()), "_limit", *command],
            cwd=local_cwd, env={"PATH":"/usr/local/bin:/usr/bin:/bin","HERMES_HOME":str(profile)},
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
        os.set_blocking(self.child.stdout.fileno(), False)
        os.set_blocking(self.child.stdin.fileno(), False)
        self.buffer = bytearray()
        self.sequence = 0
        self.session = None
        self.capabilities = {}

    def close(self):
        if self.child.poll() is None:
            with contextlib.suppress(ProcessLookupError):
                os.killpg(self.child.pid,signal.SIGTERM)
            try:
                self.child.wait(timeout=.3)
            except subprocess.TimeoutExpired:
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(self.child.pid,signal.SIGKILL)
                self.child.wait(timeout=2)
        self.child.stdin.close()
        self.child.stdout.close()

    def wait_fd(self, stream, event, deadline):
        remaining=deadline-time.monotonic()
        with selectors.DefaultSelector() as sel:
            sel.register(stream,event)
            if remaining<=0 or not sel.select(remaining):
                raise TimeoutError("ACP process deadline exceeded")

    def send(self, payload, deadline):
        data=json.dumps(payload,separators=(",",":")).encode()+b"\n"
        if len(data)>FRAME_BYTES:
            raise ProtocolError("ACP request exceeds frame limit")
        while data:
            self.wait_fd(self.child.stdin,selectors.EVENT_WRITE,deadline)
            try:
                data=data[os.write(self.child.stdin.fileno(),data):]
            except BlockingIOError:
                continue
            except BrokenPipeError as error:
                raise ProtocolError("ACP process closed its input") from error

    def receive(self, deadline):
        while b"\n" not in self.buffer:
            self.wait_fd(self.child.stdout,selectors.EVENT_READ,deadline)
            try:
                data=os.read(self.child.stdout.fileno(),4096)
            except BlockingIOError:
                continue
            if not data:
                raise ProtocolError("ACP process exited before replying")
            self.buffer.extend(data)
            if len(self.buffer)>FRAME_BYTES and b"\n" not in self.buffer[:FRAME_BYTES]:
                raise ProtocolError("ACP response exceeds frame limit")
        line,_,self.buffer=self.buffer.partition(b"\n")
        if len(line)>=FRAME_BYTES:
            raise ProtocolError("ACP response exceeds frame limit")
        try:
            message=json.loads(line)
        except (ValueError,RecursionError) as error:
            raise ProtocolError("ACP process sent invalid JSON") from error
        if not isinstance(message,dict) or message.get("jsonrpc")!="2.0":
            raise ProtocolError("ACP process sent an invalid frame")
        return message

    def call(self, method, params, observer=lambda _:None):
        self.sequence+=1
        identifier=self.sequence
        deadline=time.monotonic()+self.timeout
        self.send({"jsonrpc":"2.0","id":identifier,"method":method,"params":params},deadline)
        for _ in range(MAX_EVENTS):
            response=self.receive(deadline)
            if "method" in response:
                self.peer_message(response,observer,deadline)
                continue
            if response.get("id")!=identifier:
                raise ProtocolError("ACP response ID does not match request")
            if "error" in response:
                error=response["error"]
                code=error.get("code") if isinstance(error,dict) else None
                code=code if type(code) is int else "unknown"
                raise ProtocolError(f"ACP rejected {method} ({code})")
            result=response.get("result")
            if not isinstance(result,dict):
                raise ProtocolError("ACP response did not provide a result object")
            return result
        raise ProtocolError("ACP event limit exceeded")

    def peer_message(self,message,observer,deadline):
        method=message["method"]
        if "id" in message:
            response={"jsonrpc":"2.0","id":message["id"]}
            if method=="session/request_permission":
                response["result"]={"outcome":{"outcome":"cancelled"}}
                observer({"type":"permission_denied"})
            else:
                response["error"]={"code":-32601,"message":"Client capability disabled"}
            self.send(response,deadline)
            return
        params=message.get("params")
        if method!="session/update" or not isinstance(params,dict) or params.get("sessionId")!=self.session:
            return
        update=params.get("update")
        if not isinstance(update,dict):
            raise ProtocolError("invalid ACP session update")
        kind=update.get("sessionUpdate")
        if kind=="agent_message_chunk":
            content=update.get("content")
            if isinstance(content,dict) and content.get("type")=="text" and isinstance(content.get("text"),str):
                observer({"type":"text","text":content["text"]})
        elif kind in ("tool_call","tool_call_update"):
            observer({"type":kind})

    def initialize(self):
        result=self.call("initialize",{"protocolVersion":1,"clientCapabilities":{},
                                      "clientInfo":{"name":"reddington","version":"0.1.0"}})
        if result.get("protocolVersion")!=1:
            raise ProtocolError("ACP peer did not negotiate version 1")
        caps=result.get("agentCapabilities",{})
        if not isinstance(caps,dict):
            raise ProtocolError("ACP capabilities must be an object")
        self.capabilities={"protocol_version":1,"load_session":caps.get("loadSession") is True}
        return self.capabilities

    def open_session(self,session=None):
        args={"cwd":self.cwd,"mcpServers":[]}
        if session is not None:
            if not self.capabilities.get("load_session") or not isinstance(session,str) or not 1<=len(session)<=256:
                raise ProtocolError("ACP peer or session does not support recovery")
            self.session=session
            self.call("session/load",{**args,"sessionId":session})
        else:
            self.session=self.call("session/new",args).get("sessionId")
            if not isinstance(self.session,str) or not 1<=len(self.session)<=256:
                raise ProtocolError("ACP peer did not return a valid session")
        return self.session

    def cancel(self):
        if self.session is not None:
            with contextlib.suppress(TimeoutError,ProtocolError,OSError):
                self.send({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":self.session}},
                          time.monotonic()+.15)

    def prompt(self,text,observer):
        if self.session is None or not text.strip() or len(text.encode())>MAX_PROMPT_BYTES:
            raise ProtocolError("prompt requires a session and 1–8192 UTF-8 bytes")
        try:
            result=self.call("session/prompt",{"sessionId":self.session,
                            "prompt":[{"type":"text","text":text}]},observer)
        except (TimeoutError,KeyboardInterrupt):
            self.cancel()
            raise
        reason=result.get("stopReason")
        if reason not in {"end_turn","max_tokens","max_turn_requests","refusal","cancelled"}:
            raise ProtocolError("ACP peer did not return a recognized stop reason")
        usage=result.get("usage")
        measured={}
        if isinstance(usage,dict):
            for key in ("inputTokens","outputTokens"):
                if type(usage.get(key)) is int and usage[key]>=0:
                    measured[key]=usage[key]
        return {"type":"finished","reason":reason,"usage":measured or None}


def main():
    if len(sys.argv)>2 and sys.argv[1]=="_limit":
        limited_exec(sys.argv[2:])
        return
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--timeout",type=float,default=10)
    parser.add_argument("--load")
    parser.add_argument("--profile",type=Path)
    parser.add_argument("--runtime", type=Path, action="append", default=[],
                        help="Explicit host directory or file to mount read-only")
    parser.add_argument("--check",action="store_true",help="Only initialize and create or load a session")
    parser.add_argument("command",nargs=argparse.REMAINDER)
    args=parser.parse_args()
    command=args.command[1:] if args.command[:1]==["--"] else args.command
    if not command or not Path(command[0]).is_absolute() or not 0<args.timeout<=60:
        parser.error("use an absolute peer executable and a timeout of at most 60 seconds")
    def display(event): print(json.dumps(event,ensure_ascii=False),flush=True)
    with tempfile.TemporaryDirectory(prefix="reddington-acp-") as home:
        profile = args.profile or Path(home)
        isolated = sandbox_command(command, profile, args.runtime)
        client = Client(isolated, home, profile, args.timeout, peer_workdir=PEER_HOME)
        try:
            display({"type":"initialized",**client.initialize()})
            display({"type":"session","id":client.open_session(args.load)})
            if not args.check:
                from integrations.models import AcpProvider, ModelRouter

                router = ModelRouter({"acp": AcpProvider(client)}, {"operator": "acp"})
                text=sys.stdin.read(MAX_PROMPT_BYTES+1)
                display(router.select("operator").prompt(text,display))
        finally:
            client.close()


if __name__=="__main__":
    try:
        main()
    except (TimeoutError,ProtocolError,OSError) as error:
        sys.exit(str(error))
