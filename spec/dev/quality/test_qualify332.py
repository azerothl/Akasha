"""Negative controls for the same checks that determine the campaign's exit code."""

from pathlib import Path
import tempfile
import unittest

from qualify332 import (
    CONTRACT,
    EXPECTED,
    MARKER,
    QUOTE,
    UNKNOWN,
    document_checks,
    event_checks,
    passed,
    recall_checks,
)
from replay_reconciliation import verify


class QualificationTests(unittest.TestCase):
    def setUp(self):
        self.rows = {case: dict(case=case, checks={"ok": True}, passed=True) for case in EXPECTED}
        self.summary = {"cases": list(self.rows.values())}
        self.assertEqual(len(self.rows), 34)
        self.assertTrue(passed(self.summary))

    def reject(self, case, **checks):
        # Even a stale success flag must not mask a failed assertion.
        self.rows[case]["checks"] = checks
        self.assertFalse(passed(self.summary))

    def test_bad_amount(self):
        wrong = "Le total est de 287 € (320 € × 0,85, arrondi au centime, puis + 16 € de frais)."
        self.reject("quote", answer_ok=document_checks("quote", wrong, None))

    def test_invented_citation(self):
        self.reject("citation", answer_ok=document_checks("citation", f"2: {QUOTE} Sauf exception.", None))
        self.reject("citation", answer_ok=document_checks("citation", f"3: {QUOTE}", None))

    def test_changed_copy(self):
        with tempfile.TemporaryDirectory() as tmp:
            dst = Path(tmp) / "copy.txt"
            dst.write_bytes(CONTRACT.replace("\r\n", "\n").encode())
            self.reject("copy", answer_ok=document_checks("copy", "vérifié", dst))

    def test_cross_session_answer_or_prompt(self):
        outcome = {"session_fact_verified": False}
        self.reject("isolation", **recall_checks(MARKER, UNKNOWN, [], 0, outcome))
        self.reject("isolation", **recall_checks(UNKNOWN, UNKNOWN, [{"marker": True}], 0, outcome))

    def test_missing_outputs_despite_success(self):
        result = {
            "case": "success",
            "model": "mock",
            "unchanged": True,
            "existing_preserved": True,
            "bilan.json": None,
            "rapport.md": None,
        }
        task = {
            "status": "completed",
            "progress": [],
            "outcome": {
                "status": "completed",
                "result": "succeeded",
                "acceptance_verified": True,
                "response": "2/2 bilan.json et rapport.md",
            },
        }
        checks = verify(result, task, Path("bilan.json"), Path("rapport.md"))
        self.assertTrue(checks["response"])
        for name in ("lines", "totals", "report"):
            self.reject("success", **{name: checks[name]})

    def test_disagreeing_events_and_verdict(self):
        outcome = dict(status="completed", result="succeeded", response="2/2")
        task = dict(task_id="test", status="completed", outcome=outcome)
        event = dict(event_type="task_completed", payload=dict(task_id="test", outcome=outcome.copy()))
        self.assertTrue(all(event_checks(task, [event], []).values()))
        self.reject("approve", **event_checks(task, [event], [{"id": "missing"}]))
        self.reject("success", **event_checks(task, [], []))
        event["payload"]["outcome"]["response"] = "1/2"
        self.reject("success", **event_checks(task, [event], []))
        event["payload"]["outcome"] = outcome
        outcome["result"] = "failed"
        self.reject("success", **event_checks(task, [event], []))

    def test_incomplete_or_duplicate_matrix(self):
        rows = self.summary["cases"]
        rows.pop()
        self.assertFalse(passed(self.summary))
        rows.append(rows[0])
        self.assertFalse(passed(self.summary))
