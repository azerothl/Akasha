"""Akasha Expert native bridge for Brain's experimental host-approval v1.

Only the native window holds the transient signing key. The isolated child
reads the paired project and verifies decisions through Brain.
"""
import base64
import hashlib
import json
import sqlite3
import sys
import time
from uuid import UUID, uuid4

from akasha_brain import host_approval as brain
from akasha_brain.desktop_settings import app_directory
from akasha_brain.project_common import ProjectError


def encode(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def digest(data):
    return hashlib.sha256(data).hexdigest()


def review(request, registry, user, confirm):
    identifier = str(UUID(request["proposal_id"]))
    try:
        binding = brain.trusted_host(registry, "akasha", user)
    except ProjectError:
        binding = None
    if not binding or binding["public_key"] != request["public_key"]:
        if request["action"] == "status":
            return {"status": "unpaired", "public_key": request["public_key"], "user": user}
        return {"status": "refused"}
    item, manifest = brain.load_proposal(binding, identifier)
    view = dict(proposal_id=identifier, file=item.target, test=item.test,
                proposal_path=str(item.proposal), diff_sha256=digest(item.diff.encode()),
                approval_expires_at=item.approval_expires_at.isoformat())
    if request.get("view") != view:
        return {"status": "mismatch"}
    state = brain.proposal_state(item, manifest)
    if state != "awaiting_approval":
        return {"status": state}
    context = dict(host="akasha", user=user, scope=binding["scope"], proposal_id=identifier,
                   proposal_sha256=item.approval_sha256, diff_sha256=view["diff_sha256"])
    project = str(item.project)
    ticket = digest(encode([view, project, context, binding["public_key"]]))
    if request["action"] == "status":
        return {"status": state, "ticket": ticket, "project": project, "user": user,
                "context": context}
    if request["action"] != "approve" or request.get("ticket") != ticket:
        return {"status": "refused"}
    expiry = min(int(time.time()) + 90, int(item.approval_expires_at.timestamp()))
    if expiry <= time.time():
        return {"status": "expired"}
    receipt = dict(context, version=1, decision="approve", expires_at=expiry, nonce=str(uuid4()))
    payload = base64.b64encode(encode(receipt)).decode("ascii")
    signature = confirm(dict(payload=payload, project=project, view=view, diff=item.diff))
    if not signature:
        return {"status": "rejected"}
    if brain.trusted_host(registry, "akasha", user) != binding:
        return {"status": "refused"}
    try:
        result = brain.consume(registry, {"payload": payload, "signature": signature})
        if result["status"] != "applied" or result["receipt_id"] != receipt["nonce"]:
            return {"status": "needs_reconciliation"}
        return {"status": "applied", "receipt_id": result["receipt_id"]}
    except (ProjectError, sqlite3.Error, OSError, TypeError, KeyError, ValueError, RuntimeError):
        # The write may have landed even if its acknowledgement was lost.
        return {"status": "needs_reconciliation"}


def windows_session():
    import ctypes
    name = ctypes.create_unicode_buffer(512)
    size = ctypes.c_ulong(len(name))
    session = ctypes.c_ulong()
    api = ctypes.windll.kernel32
    if not (ctypes.windll.secur32.GetUserNameExW(2, name, ctypes.byref(size))
            and api.ProcessIdToSessionId(api.GetCurrentProcessId(), ctypes.byref(session))
            and session.value and name.value):
        raise RuntimeError("Interactive session required")
    return f"{name.value}:{session.value}"


def main():
    def confirm(challenge):
        print(json.dumps({"challenge": challenge}), flush=True)
        return json.loads(sys.stdin.buffer.readline(256)).get("signature")

    request = json.loads(sys.stdin.buffer.readline(32769))
    return review(request, app_directory() / "trusted-project-hosts.json", windows_session(), confirm)


if __name__ == "__main__":
    try:
        print(json.dumps(main()))
    except ProjectError:
        print(json.dumps({"status": "refused"}))
    except (OSError, ValueError, KeyError, TypeError, RuntimeError, sqlite3.Error):
        print(json.dumps({"status": "unavailable"}))
