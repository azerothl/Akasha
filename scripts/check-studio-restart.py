"""Check a restarted Kanban task against its durable ticket and events."""
import argparse
import json
import sqlite3
from pathlib import Path
from uuid import UUID


def check(data, task_id):
    db = (data / "akasha.db").resolve().as_uri() + "?mode=ro"
    with sqlite3.connect(db, uri=True) as conn:
        conn.row_factory = sqlite3.Row
        task = conn.execute("SELECT * FROM tasks WHERE id=?", (task_id,)).fetchone()
        if not task:
            raise SystemExit("Unknown task")
        events = conn.execute(
            "SELECT event_type FROM task_events WHERE task_id=? ORDER BY rowid",
            (task_id,),
        ).fetchall()
    kinds = [e["event_type"] for e in events]
    root = data / "studio-projects" / str(UUID(task["studio_project_id"]))
    board = json.loads((root / ".akasha-studio-tickets.json").read_text(encoding="utf-8"))
    tickets = [t for t in board["tickets"] if t.get("related_task_id") == task_id]
    print(task_id, task["status"], [t["status"] for t in tickets])
    if len(tickets) != 1 or "studio_ticket_link" not in kinds:
        raise SystemExit("Missing or ambiguous task binding")
    restart = [k for k in kinds if k in ("studio_restart_interrupted", "studio_restart_resumed")]
    print(restart)
    if not restart or restart[-1] != "studio_restart_resumed" or "studio_restart_interrupted" not in restart:
        raise SystemExit("Incomplete restart sequence or event history")
    if task["status"] != "completed":
        raise SystemExit("Task did not complete")
    if task["assigned_agent"] == "studio_reviewer":
        if tickets[0]["status"] != "done" or tickets[0].get("review_outcome") != "approved":
            raise SystemExit("Review has not approved the delivery")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("data", type=Path)
    parser.add_argument("task", type=UUID)
    args = parser.parse_args()
    check(args.data, str(args.task))
