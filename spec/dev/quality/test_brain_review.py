"""Run with the isolated Brain pilot and host-approval v1 on PYTHONPATH."""
import base64
from datetime import datetime, timedelta, timezone
import json
from pathlib import Path
import sys
import sqlite3
import tempfile
import unittest
from unittest.mock import patch
from uuid import uuid4

try:
    from akasha_brain import host_approval as brain, project
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
except ImportError as exc:
    raise unittest.SkipTest("Requires Brain host-approval v1 and cryptography") from exc

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "apps/akasha-ui/src-tauri/src"))
import brain_review as bridge


class BrainReview(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        base = Path(temp.name).resolve()
        root = base / "project"
        root.mkdir()
        self.target = root / "value.py"
        self.original = b"VALUE = 1\n"
        self.target.write_bytes(self.original)
        (root / "check.py").write_bytes(b"from value import VALUE\nassert VALUE == 2\n")
        candidate = base / "candidate"
        candidate.write_bytes(b"VALUE = 2\n")
        identifier = str(uuid4())
        runs = base / "runs"
        proposal = runs / "projects" / identifier / "proposal"
        verdict = {"status": "passed", "guest_exit_code": 0x4700}
        with patch.object(project, "validate_in_sandbox", return_value=verdict):
            project.prepare(root, proposal, "value.py", candidate, "check.py", base)
        scope = brain.project_scope(root)
        (proposal.parent / "report.json").write_text(json.dumps({
            "scope": scope, "status": "awaiting_approval", "validation": verdict}), encoding="utf-8")
        self.registry = base / "trusted-project-hosts.json"
        self.key = Ed25519PrivateKey.generate()
        binding = dict(user="pilot", scope=scope, project=str(root), runs=str(runs),
                       public_key=self.key.public_key().public_bytes_raw().hex())
        self.registry.write_text(json.dumps({"akasha": binding}), encoding="utf-8")
        item = project.preview_proposal(root, proposal)
        self.view = dict(proposal_id=identifier, file="value.py", test="check.py", proposal_path=str(proposal),
                         approval_expires_at=item.approval_expires_at.isoformat(),
                         diff_sha256=bridge.digest(item.diff.encode()))
        self.request = dict(action="status", public_key=binding["public_key"], proposal_id=identifier, view=self.view)
        self.calls = 0
        self.ticket = self.run_bridge()["ticket"]
        self.assertEqual(self.calls, 0)
        self.addCleanup(self.assert_unchanged_unless_applied)
        self.expected = self.original

    def assert_unchanged_unless_applied(self):
        self.assertEqual(self.target.read_bytes(), self.expected)

    def sign(self, challenge):
        self.calls += 1
        self.assertEqual(bridge.digest(challenge["diff"].encode()), self.view["diff_sha256"])
        data = base64.b64decode(challenge["payload"])
        return base64.b64encode(self.key.sign(data)).decode()

    def run_bridge(self, **args):
        return bridge.review({**self.request, **args}, self.registry, "pilot", self.sign)

    def approve(self):
        return self.run_bridge(action="approve", ticket=self.ticket)

    def test_uncertain_acknowledgement(self):
        for result in ({}, {"status": "applied"}, {"status": "applied", "receipt_id": "wrong"}):
            with patch.object(brain, "consume", return_value=result):
                self.assertEqual(self.approve()["status"], "needs_reconciliation")
        for error in (sqlite3.Error(), OSError(), RuntimeError()):
            with patch.object(brain, "consume", side_effect=error):
                self.assertEqual(self.approve()["status"], "needs_reconciliation")

    @unittest.skipUnless(sys.platform == "win32", "Native replacement")
    def test_lost_acknowledgement_after_real_write(self):
        consume = brain.consume

        def interrupted(*args):
            consume(*args)
            self.expected = b"VALUE = 2\n"
            raise OSError("lost response")

        with patch.object(brain, "consume", side_effect=interrupted):
            self.assertEqual(self.approve()["status"], "needs_reconciliation")
        self.assertEqual(self.run_bridge()["status"], "applied")
        self.assertEqual(self.calls, 1)

    def test_refusal(self):
        with patch.object(self, "sign", return_value=None):
            self.assertEqual(self.approve()["status"], "rejected")

    def test_fields(self):
        for field in self.view:
            view = {**self.view, field: "changed"}
            result = self.run_bridge(action="approve", view=view, ticket=self.ticket)
            self.assertEqual(result["status"], "mismatch")
        self.assertEqual(self.run_bridge(action="approve", ticket="chat")["status"], "refused")
        self.assertEqual(self.calls, 0)

    def test_revoked(self):
        self.registry.write_text("{}", encoding="utf-8")
        self.assertEqual(self.approve()["status"], "refused")
        self.assertEqual(self.calls, 0)

    def test_unpaired_process(self):
        self.assertEqual(self.run_bridge(public_key="0" * 64)["status"], "unpaired")
        result = self.run_bridge(public_key="0" * 64, action="approve", ticket=self.ticket)
        self.assertEqual(result["status"], "refused")
        self.assertEqual(self.calls, 0)

    def test_stale(self):
        self.expected = b"VALUE = 4\n"
        self.target.write_bytes(self.expected)
        self.assertEqual(self.approve()["status"], "stale_target")
        self.assertEqual(self.calls, 0)

    def test_expired(self):
        with patch.object(brain, "utc_now", return_value=datetime.now(timezone.utc) + timedelta(days=1)):
            self.assertEqual(self.approve()["status"], "expired")
        self.assertEqual(self.calls, 0)

    @unittest.skipUnless(sys.platform == "win32", "Native Brain application requires Windows")
    def test_lost_reply_and_repeated_action(self):
        result = self.approve()
        self.assertEqual(result["status"], "applied")
        self.assertTrue(result["receipt_id"])
        self.expected = b"VALUE = 2\n"
        written = self.target.stat().st_mtime_ns
        self.assertEqual(self.run_bridge()["status"], "applied")
        self.assertEqual(self.approve()["status"], "applied")
        self.assertEqual(self.calls, 1)
        self.assertEqual(written, self.target.stat().st_mtime_ns)


if __name__ == "__main__":
    unittest.main()
