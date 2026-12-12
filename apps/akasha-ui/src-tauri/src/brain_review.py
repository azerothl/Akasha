"""Akasha Expert native bridge for Brain's experimental host-approval v1.

Embedded by Tauri. The independently protected signer must authenticate the
caller, display the review and require user presence. No signing key lives here.
"""
import base64
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import time
from uuid import UUID, uuid4

from akasha_brain import host_approval as brain
from akasha_brain.desktop_settings import app_directory
from akasha_brain.project import check_current
from akasha_brain.project_common import ProjectError


def encode(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def digest(data):
    return hashlib.sha256(data).hexdigest()


def review(request, registry, user, confirm):
    identifier = str(UUID(request["proposal_id"]))
    binding = brain.trusted_host(registry, "akasha", user)
    item, manifest = brain.load_proposal(binding, identifier)
    view = dict(proposal_id=identifier, file=item.target, test=item.test,
                proposal_path=str(item.proposal), diff_sha256=digest(item.diff.encode()),
                approval_expires_at=item.approval_expires_at.isoformat())
    if request.get("view") != view:
        return {"status": "mismatch"}
    state = brain.proposal_state(item, manifest)
    if state != "awaiting_approval":
        return {"status": state}
    try:
        check_current(item.project, manifest)
    except ProjectError:
        return {"status": "stale_target"}
    context = dict(host="akasha", user=user, scope=binding["scope"], proposal_id=identifier,
                   proposal_sha256=item.approval_sha256, diff_sha256=view["diff_sha256"])
    project = str(item.project)
    ticket = digest(encode([view, project, context, binding["public_key"]]))
    if request["action"] == "status":
        return {"status": state, "ticket": ticket, "project": project, "user": user}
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
    except ProjectError:
        # A concurrent application or a lost response must be reconciled via status.
        return {"status": "needs_reconciliation"}
    return {"status": "applied", "receipt_id": result["receipt_id"]}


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
    signer = Path(sys.argv[1])
    if not signer.is_absolute() or not signer.is_file():
        return {"status": "unavailable"}

    def confirm(challenge):
        # Only the protected component can authorize and sign this exact review.
        reply = subprocess.run([str(signer)], input=encode(challenge), capture_output=True,
                               timeout=90, check=True, cwd=signer.parent)
        result = json.loads(reply.stdout)
        if result.get("decision") == "reject":
            return None
        if result.get("decision") != "approve" or not isinstance(result.get("signature"), str):
            raise ValueError("Invalid decision")
        return result["signature"]

    request = json.loads(sys.stdin.buffer.read(32769))
    return review(request, app_directory() / "trusted-project-hosts.json", windows_session(), confirm)


if __name__ == "__main__":
    try:
        print(json.dumps(main()))
    except ProjectError:
        print(json.dumps({"status": "refused"}))
    except (OSError, ValueError, KeyError, TypeError, RuntimeError, subprocess.SubprocessError):
        print(json.dumps({"status": "unavailable"}))
