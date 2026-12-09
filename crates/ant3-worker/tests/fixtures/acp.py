import json
import os
import sys
import urllib.request

label = sys.argv[1]
received = []
active = None
memory_url = None


def emit(**fields):
    print(json.dumps({"jsonrpc": "2.0", **fields}), flush=True)


def response(request_id, **result):
    emit(id=request_id, result=result)


def update(kind, **fields):
    emit(method="session/update", params={
        "sessionId": "fixture", "update": {"sessionUpdate": kind, **fields},
    })


def mcp_call(name, arguments):
    request = urllib.request.Request(
        memory_url,
        data=json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                         "params": {"name": name, "arguments": arguments}}).encode(),
        headers={"Content-Type": "application/json"},
    )
    with urllib.request.urlopen(request, timeout=5) as reply:
        result = json.load(reply)["result"]
    assert not result.get("isError"), result
    return json.loads(result["content"][0]["text"])


for line in sys.stdin:
    message = json.loads(line)
    method = message["method"]
    if method == "initialize":
        assert message["params"]["clientCapabilities"] == {}
        capabilities = {"mcpCapabilities": {"http": True}} if label == "memory" else {}
        response(message["id"], protocolVersion=1, authMethods=[{"id": "fixture"}],
                 agentCapabilities=capabilities)
    elif method == "authenticate":
        assert message["params"]["methodId"] == "fixture"
        response(message["id"])
    elif method == "session/new":
        assert message["params"]["cwd"] == os.getcwd()
        if label == "memory":
            server, = message["params"]["mcpServers"]
            assert server["type"] == "http"
            memory_url = server["url"]
        else:
            assert message["params"]["mcpServers"] == []
        response(message["id"], sessionId="fixture")
    elif method == "session/prompt":
        assert message["params"]["sessionId"] == "fixture"
        prompt = message["params"]["prompt"][0]["text"]
        if memory_url:
            if "Resume the pairing task" in prompt:
                assert "imported_history_lookup" in prompt
                matches = mcp_call("imported_history_lookup", {"project": "phone", "query": "配对"})["matches"]
                assert len(matches) == 1 and matches[0]["session"]["source"] == "codex"
                hit = matches[0]
                nearby = mcp_call("imported_history_lookup", {
                    "session": hit["session"], "message_index": hit["message_index"],
                })
                result = nearby["messages"][-1]["text"]
            else:
                entries = mcp_call("colony_environment_search", {"query": "colony-fixture"})["entries"]
                result = entries[0]["path"]
            update("agent_message_chunk", content={"type": "text", "text": result})
            response(message["id"], stopReason="end_turn")
            continue
        if prompt == "disconnect":
            sys.exit(0)
        if prompt == "wait":
            active = message["id"]
            update("plan", entries=[])
            continue
        emit(id="permission", method="session/request_permission", params={
            "sessionId": "fixture", "options": [
                {"kind": "allow_once", "optionId": "allow"},
                {"kind": "reject_once", "optionId": "reject"},
            ],
        })
        assert json.loads(next(sys.stdin))["result"]["outcome"]["optionId"] == "reject"
        received.append(prompt)
        update("agent_message_chunk", content={"type": "text", "text": label + ": "})
        update("agent_message_chunk", content={"type": "text", "text": ", ".join(received)})
        response(message["id"], stopReason="end_turn")
    elif method == "session/cancel":
        assert active is not None
        assert message["params"]["sessionId"] == "fixture"
        response(active, stopReason="cancelled")
    else:
        raise AssertionError(method)
