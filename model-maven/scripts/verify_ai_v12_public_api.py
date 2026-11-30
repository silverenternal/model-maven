#!/usr/bin/env python3
"""Exercise the versioned CLI/MCP boundary with an independent stdio client."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import AbstractContextManager
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import time
from uuid import uuid4


class Client(AbstractContextManager):
    def __init__(self, program, env, project, grant=None):
        args = ["mcp", "serve", "--project", str(project)]
        if grant:
            args.extend(["--grant", grant])
        self.child = subprocess.Popen(program + args, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.sequence = 0

    def request(self, method, params):
        self.sequence += 1
        self.send({"id": self.sequence, "method": method, "params": params})
        reply = json.loads(self.child.stdout.readline())
        assert reply["id"] == self.sequence and reply["jsonrpc"] == "2.0", reply
        assert "error" not in reply, reply["error"]
        return reply["result"]

    def send(self, frame):
        self.child.stdin.write(json.dumps({"jsonrpc": "2.0", **frame}) + "\n")
        self.child.stdin.flush()

    def __enter__(self):
        info = self.request("initialize", {"protocolVersion": "2025-11-25", "capabilities": {},
                                         "clientInfo": {"name": "acceptance-driver", "version": "1"}})
        assert info["serverInfo"]["name"] == "model-maven"
        assert info["protocolVersion"] == "2025-11-25"
        self.send({"method": "notifications/initialized"})
        return self

    def call(self, name, **arguments):
        result = self.request("tools/call", {"name": name, "arguments": arguments})
        structured = result["structuredContent"]
        assert structured == json.loads(result["content"][0]["text"])
        return structured

    def __exit__(self, *_):
        self.child.stdin.close()
        try:
            self.child.wait(timeout=10)
        finally:
            if self.child.poll() is None:
                self.child.kill()
                self.child.wait()
            self.child.stdout.close()


def content(report):
    assert report["status"] == "success", report["diagnostics"]
    return report["data"]


def failure(report, code):
    assert report["status"] == "error", report
    assert report["diagnostics"][0]["code"] == code, report["diagnostics"]


def main(args):
    args.output.mkdir(mode=0o700)
    env = {**os.environ, "MODEL_MAVEN_AI": "0", "MODEL_MAVEN_AI_STATE_DIR": str(args.output / "tasks")}
    program = [str(args.cli), "--seed", "42", "--python", str(args.python)]
    root = args.output / "project"
    alternate = args.output / "other-project"
    shutil.copytree(args.fixture, root)
    alternate.mkdir()
    saved = hashlib.sha256((root / "model-graph.json").read_bytes()).hexdigest()
    notes = {}

    def owner(*argv, payload=None, project=root):
        proc = subprocess.run(program + list(argv), cwd=project, env=env, text=True, capture_output=True,
                              timeout=90, input=None if payload is None else json.dumps(payload))
        return json.loads(proc.stdout)

    def approve(*tools, checks=0, seconds=180, more=(), project=root):
        flags = []
        for tool in tools:
            flags += ["--allow", tool]
        return content(owner("agent", "authorize", "--seconds", str(seconds), "--checks", str(checks),
                             *flags, *more, project=project))["grant"]

    def save(name, data):
        (args.output / f"{name}.json").write_text(json.dumps(data, indent=2) + "\n")

    with Client(program, env, root) as client:
        tools = client.request("tools/list", {})["tools"]
        assert "maven_snapshot" in [tool["name"] for tool in tools]
        assert "maven_edit" not in [tool["name"] for tool in tools]
        snapshot = client.call("maven_snapshot")
        assert snapshot == owner("agent", "call", "maven_snapshot", payload={})
        resources = client.request("resources/list", {})["resources"]
        workspace = client.request("resources/read", {"uri": resources[0]["uri"]})
        assert json.loads(workspace["contents"][0]["text"]) == snapshot
        base = content(snapshot)["revision"]
        failure(client.call("maven_edit", base=base, invocation_id="unapproved-edit"), "AGENT_GRANT_REQUIRED")
        bad_source = client.call("maven_review_delivery", base=base, source="../escaped.py")
        assert bad_source["status"] == "error" and not (args.output / "escaped.py").exists()
        notes["discovery"] = {"read_only_tools": len(tools), "resource_matches_cli": True, "outside_delivery_rejected": True}
    good = [{"action": "set_parameter", "definition": "pool", "name": "min_count", "value": 0.87}]
    bad = [{"action": "set_parameter", "definition": "pool", "name": "use_mask", "value": False}]
    scope = approve("maven_save_task", "maven_propose", "maven_capture_batch", "maven_check_task_candidate",
                    "maven_verify_batch", checks=3)
    with Client(program, env, root, scope) as client:
        tools = client.request("tools/list", {})["tools"]
        propose = next(tool for tool in tools if tool["name"] == "maven_propose")
        assert "invocation_id" in propose["inputSchema"]["required"]
        task = content(client.call("maven_save_task", base=base, invocation_id="create-task",
                                  intent="Compare the pooled outputs under altered padding"))["task"]
        proposal = content(client.call("maven_propose", id=task, base=base, invocation_id="proposal",
                                      label="Keep the mask", reason="The declared behavior requires unchanged outputs.", operations=good))
        capture = client.call("maven_capture_batch", base=base, invocation_id="capture-once")
        assert capture == client.call("maven_capture_batch", base=base, invocation_id="capture-once")
        batch = content(capture)
        failure(client.call("maven_capture_batch", base="different", invocation_id="capture-once"), "AGENT_INVOCATION_CONFLICT")
    with Client(program, env, root, scope) as client:
        restored = content(client.call("maven_task_status", id=task))["external_review"]
        assert restored["candidate"] == proposal["candidate"]
        common = dict(id=task, base=base, capture=batch["capture"], trial=True)
        blocked = client.call("maven_check_task_candidate", **common, operations=bad, invocation_id="checks-bad")
        assert blocked["status"] == "error" and blocked["data"]["optimizer_updates"] == 0
        passing = content(client.call("maven_check_task_candidate", **common, operations=good, invocation_id="checks-good"))
        assert passing["optimizer_updates"] == 1 and passing["input_digest"] == batch["input_digest"]
        failure(client.call("maven_verify_batch", base=base, capture=batch["capture"], trial=True, invocation_id="over-budget"),
                "AGENT_BUDGET_EXHAUSTED")
        assert content(client.call("maven_capabilities"))["grant"]["remaining_checks"] == 0
        failure(client.call("maven_confirm_delivery", base=base, source="model_graph.py", plan="x", invocation_id="unapproved-delivery"),
                "AGENT_SCOPE_DENIED")
        failure(owner("agent", "call", "maven_capture_batch", "--grant", scope, project=alternate,
                      payload={"base":base,"invocation_id":"other-project"}), "AGENT_GRANT_UNAVAILABLE")
        content(owner("agent", "revoke", scope))
        failure(client.call("maven_capture_batch", base=base, invocation_id="after-revoke"), "AGENT_GRANT_EXPIRED")
    notes["proposal"] = {"task": task, "candidate": restored["candidate"], "input_digest": batch["input_digest"],
                         "bad_updates": 0, "good_updates": 1, "reopened_via_new_connection": True,
                         "budget_replay": True, "revocation_immediate": True, "unapproved_delivery_rejected": True}

    edit_scope = approve("maven_edit")
    def race(pair):
        index, label = pair
        operation = {"action": "update_node", "id": "left", "changes": {"label": label}}
        return owner("agent", "call", "maven_edit", "--grant", edit_scope,
                     payload={"base":base,"request_id":uuid4().hex,"invocation_id":f"edit-{index}","operations":[operation]})
    with ThreadPoolExecutor(max_workers=2) as pool:
        reports = list(pool.map(race, enumerate(["Author A", "Author B"])))
    assert sum(report["status"] == "success" for report in reports) == 1
    failure(next(report for report in reports if report["status"] == "error"), "WORKSPACE_REVISION_CONFLICT")
    short = approve("maven_edit", seconds=1, project=alternate)
    time.sleep(1.1)
    failure(owner("agent", "call", "maven_edit", "--grant", short, project=alternate,
                  payload={"base":base,"request_id":uuid4().hex,"invocation_id":"expired","operations":good}),
            "AGENT_GRANT_EXPIRED")
    assert saved == hashlib.sha256((root / "model-graph.json").read_bytes()).hexdigest()
    assert not (root / "model_graph.py").exists()
    notes["concurrency"] = {"successful_edits": 1, "conflicts": 1, "closed_grant_rejected": True, "formal_source_writes": 0}
    save("receipt", {"status":"passed", **notes})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("cli","python","fixture","output"):
        parser.add_argument(f"--{option}", required=True, type=lambda value: Path(value).absolute())
    main(parser.parse_args())
