"""Operator-run ACP v1 supervisor. No subprocess is exposed to the web API."""
import argparse
import contextlib
from pathlib import Path
import json
import sys
import tempfile
import time

from integrations.stdio import PEER_HOME, ProtocolError, StdioPeer, sandbox_command

MAX_PROMPT_BYTES = 8_192


class Client(StdioPeer):
    def __init__(self, command, workdir, profile, timeout=10, peer_workdir=None):
        super().__init__(command, workdir, profile, timeout)
        self.cwd = peer_workdir or str(Path(workdir).resolve())
        self.session = None
        self.capabilities = {}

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
