"""Controlled Unix socket fixture: commit, lose reply, deduplicate, compensate."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import socketserver
import tempfile
import threading
import time
from urllib.error import HTTPError

from process_smoke import api, until_done
from server_harness import launch, test_binary


class Sink(socketserver.StreamRequestHandler):
    def handle(self):
        call = json.loads(self.rfile.readline(2048))
        key, action, reservation = (call[field] for field in ("key","action","reservation"))
        self.server.received.append(key)
        if key not in self.server.receipts:
            self.server.receipts[key] = call
            if action == "reserve":
                self.server.active.add(reservation)
                return  # lose first receipt after committing
            self.server.active.remove(reservation)
        else:
            assert call == self.server.receipts[key]
        self.wfile.write(json.dumps({"version":1,"key":key,"confirmed":True}).encode())


@contextmanager
def sink(path):
    with socketserver.UnixStreamServer(str(path),Sink) as server:
        server.received,server.receipts,server.active=[],{},set()
        thread=threading.Thread(target=server.serve_forever,daemon=True)
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join()


def await_effect(base,id,state):
    deadline=time.monotonic()+7
    while time.monotonic()<deadline:
        effect=api(base,f"/api/effects/{id}")
        if effect["state"]==state:
            return effect
        time.sleep(.05)
    raise AssertionError(f"effect {id} did not reach {state}")


def main():
    with tempfile.TemporaryDirectory(prefix="reddington-effect-") as scratch:
        root=Path(scratch)
        path=root/"sink.sock"
        policy=root/"policy.json"
        policy.write_text(json.dumps({"socket":str(path),"replay_safe":True,"grants":[
            {"profile":"local","workflow":"test","revision":1,"tool":"local.reservation","compensate":True}
        ]}))
        original=os.environ.get("REDDINGTON_EFFECTS_POLICY")
        os.environ["REDDINGTON_EFFECTS_POLICY"]=str(policy)
        try:
            with sink(path) as peer, launch(test_binary(),root/"db.sqlite") as base:
                api(base,"/api/workflows",{"workflow":{"schema_version":1,"id":"test","name":"Effect test",
                    "nodes":[{"id":"start","kind":"manual"},{"id":"result","kind":"set","fields":{"checked":True}}],
                    "edges":[{"from":"start","to":"result"}]}})
                run=api(base,"/api/runs",{"workflow_id":"test"})["run_id"]
                until_done(base,run)
                other=api(base,"/api/agents/other/session/turns",{"request_key":"one","input":"fixture"})["id"]
                local=api(base,"/api/agents/local/session/turns",{"request_key":"one","input":"fixture"})["id"]
                request={"run_id":run,"turn_id":other,"request_key":"original","reservation":"slot-a"}
                try:
                    api(base,"/api/effects",request)
                except HTTPError as error:
                    assert error.code==403
                else:
                    raise AssertionError("unapproved profile admitted")
                request["turn_id"]=local
                before=api(base,"/api/effects",request)
                assert before["state"]=="awaiting_approval" and peer.received==[]
                effect=before["id"]
                api(base,f"/api/effects/{effect}/approve",{})
                receipt=await_effect(base,effect,"confirmed")
                assert receipt["attempt"]==2 and peer.active=={"slot-a"}
                assert len(peer.received)==2 and len(set(peer.received))==1
                timeline=api(base,f"/api/effects/{effect}/audit")
                assert [row["kind"] for row in timeline]==[
                    "requested","approved","claimed","retry_scheduled","claimed","confirmed"]
                assert "slot-a" not in json.dumps(timeline)
                compensation=api(base,"/api/effects",{**request,"request_key":"compensate","compensate_of":effect})
                assert compensation["action"]=="release" and peer.active=={"slot-a"}
                api(base,f'/api/effects/{compensation["id"]}/approve',{})
                await_effect(base,compensation["id"],"confirmed")
                assert peer.active==set()
        finally:
            if original is None:
                os.environ.pop("REDDINGTON_EFFECTS_POLICY",None)
            else:
                os.environ["REDDINGTON_EFFECTS_POLICY"]=original
    print("Effect smoke passed: denial, approval, lost receipt, idempotent retry, audit and compensation.")


if __name__=="__main__":
    main()
