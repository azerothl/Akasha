import importlib.util
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


MODULE_PATH = Path(__file__).with_name("real_agentic_eval.py")
SPEC = importlib.util.spec_from_file_location("real_agentic_eval", MODULE_PATH)
assert SPEC and SPEC.loader
eval_runner = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(eval_runner)


class TaskReliabilityTests(unittest.TestCase):
    def test_exact_reconciliation_and_a_wrong_report(self):
        from task_reliability_eval import expected_reconciliation, verify_outputs

        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary)
            self.assertFalse(any(verify_outputs(output).values()))
            expected = expected_reconciliation()
            self.assertEqual(expected["commande_eur"], 1570)
            self.assertEqual(expected["reception_eur"], 1390)
            self.assertEqual(expected["manque_eur"], 180)
            self.assertEqual(expected["manque_unites"], 6)
            (output / "rapprochement.json").write_text(json.dumps(expected), encoding="utf-8")
            report = output / "rapport.txt"
            summary = (
                "references_en_ecart: N02, S01, S03\ncommande_eur: 1570\n"
                "reception_eur: 1390\nmanque_eur: 180\nmanque_unites: 6\n"
            )
            report.write_text(summary, encoding="utf-8")
            self.assertTrue(all(verify_outputs(output).values()))
            for refs, valid in (
                ("S03, N02, S01", True),
                ("N02, N02, S01, S03", False),
                ("N02, S01", False),
                ("N02, S01, S03, X01", False),
                ("N02, S01, S03,", False),
            ):
                with self.subTest(refs=refs):
                    report.write_text(summary.replace("N02, S01, S03", refs), encoding="utf-8")
                    self.assertEqual(verify_outputs(output)["report_totals_and_refs"], valid)
            report.write_text(summary.replace("manque_eur: 180", "manque_eur: 181"), encoding="utf-8")
            self.assertFalse(verify_outputs(output)["report_totals_and_refs"])


    def test_reconciliation_rejects_repeated_json_keys_and_wrong_totals(self):
        from task_reliability_eval import expected_reconciliation, verify_outputs

        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary)
            artifact = output / "rapprochement.json"
            original = json.dumps(expected_reconciliation())
            (output / "rapport.txt").write_text(
                "references_en_ecart: N02, S01, S03\ncommande_eur: 1570\n"
                "reception_eur: 1390\nmanque_eur: 180\nmanque_unites: 6\n",
                encoding="utf-8",
            )
            artifact.write_text(original, encoding="utf-8")
            self.assertTrue(all(verify_outputs(output).values()))
            for field, altered in (
                ('"commande_eur": 1570', '"commande_eur": 999, "commande_eur": 1570'),
                ('"ref": "N01"', '"ref": "wrong", "ref": "N01"'),
                ('"manque_unites": 6', '"manque_unites": 6, "manque_unites": 6'),
                ('"reception_eur": 1390', '"reception_eur": 1391'),
            ):
                with self.subTest(field=field):
                    self.assertIn(field, original)
                    artifact.write_text(original.replace(field, altered, 1), encoding="utf-8")
                    self.assertEqual(
                        verify_outputs(output),
                        {"json_exact": False, "report_totals_and_refs": True},
                    )


    def test_quote_requires_one_exact_numeric_answer(self):
        from task_reliability_eval import verify_amount

        self.assertTrue(verify_amount('```json\n{"montant_eur":288.00}\n```', "montant_eur", 288))
        for response in (
            '{"montant_eur":2880}',
            '{"montant_eur":"288"}',
            '{"montant_eur":288,"montant_eur":288}',
            '{"montant_eur":288,"total":290}',
            "Le montant n'est pas de 288 EUR.",
        ):
            with self.subTest(response=response):
                self.assertFalse(verify_amount(response, "montant_eur", 288))

    def test_citation_requires_exact_quote_and_selected_document(self):
        from task_reliability_eval import PENALTY_QUOTE, verify_citation

        result = {
            "response": json.dumps({"penalite_eur_par_jour": 75, "citation": PENALTY_QUOTE}),
            "references": [{"reference": {"document_id": "selected"}, "excerpt": PENALTY_QUOTE}],
        }
        self.assertTrue(all(verify_citation(result, "selected").values()))
        self.assertFalse(verify_citation(result, "other")["right_document_and_passage"])
        result["references"][0]["excerpt"] = "La somme de 75 EUR correspond au prix de livraison."
        self.assertFalse(verify_citation(result, "selected")["right_document_and_passage"])
        result["response"] = json.dumps({"penalite_eur_par_jour": 75, "citation": "75 EUR"})
        self.assertFalse(verify_citation(result, "selected")["rate_and_verbatim_quote"])

    def test_terminal_verdict_requires_matching_event_from_root(self):
        from task_reliability_eval import terminal_event_matches

        outcome = {"result": "success", "response": "Verified."}
        root = {"task_id": "root", "event_type": "task_completed", "payload": {"outcome": outcome}}
        unrelated = {"task_id": "child", "event_type": "task_failed", "payload": {}}
        self.assertTrue(terminal_event_matches("root", "completed", outcome, [unrelated, root]))
        self.assertFalse(terminal_event_matches("root", "completed", outcome, [unrelated]))
        self.assertFalse(terminal_event_matches("root", "failed", outcome, [root]))
        self.assertFalse(terminal_event_matches(
            "root", "completed", {**outcome, "response": "Wrong."}, [root],
        ))
        self.assertFalse(terminal_event_matches(
            "root", "completed", outcome, [root, {**unrelated, "task_id": "root"}],
        ))
        self.assertIsNone(terminal_event_matches("root", "waiting_user_input", outcome, []))

    def test_session_probes_use_distinct_sessions_and_reject_leaks(self):
        from task_reliability_eval import session_checks

        token = "FICHE-4D8AAB62"
        def fake_case(_base, _name, prompt, _timeout, **options):
            self.assertNotIn(token, prompt)
            self.assertFalse(options["incognito"])
            return {"status": "completed", "response": token}

        with patch("task_reliability_eval.run_case", side_effect=fake_case) as send:
            results = list(session_checks("http://127.0.0.1:8080", 10, token, "apres-redemarrage"))
        self.assertTrue(results[0]["passed"])
        self.assertFalse(results[1]["passed"])
        self.assertEqual([call.kwargs["session_id"] for call in send.call_args_list], ["contexte-a", "contexte-b"])


    def test_operator_only_matches_live_child_round_limit_with_bound_request(self):
        from task_reliability_eval import ROUND_LIMIT_CHOICES, verified_round_limit_wait

        child = "4496f1c1-5d4d-448f-99cc-b7b270f1de00"
        item = {
            "task_id": child, "request_id": "72e796d5-0d8c-4968-a811-a6e3253ea86d",
            "choices": ROUND_LIMIT_CHOICES, "question": "Round limit", "context": "Tool budget",
        }
        live = {"status": "waiting_user_input", "pending_human_input": [item]}
        event = {"event_type": "task_waiting_user_input", "task_id": child,
                 "payload": {**item, "tool_round_limit": True}}
        self.assertEqual(verified_round_limit_wait("root", live, [event]), item)
        self.assertIsNone(verified_round_limit_wait(child, live, [event]))
        self.assertIsNone(verified_round_limit_wait("root", {**live, "pending_human_input": [item, item]}, [event]))
        for changes in ({"tool_round_limit": False}, {"tool_approval": True},
                        {"tool": "ask_user"}, {"request_id": "wrong"}, {"choices": ["Continue"]}):
            with self.subTest(changes=changes):
                wrong = {**event, "payload": {**event["payload"], **changes}}
                self.assertIsNone(verified_round_limit_wait("root", live, [wrong]))

    def test_operator_does_not_post_to_unverified_request(self):
        from task_reliability_eval import exercise_round_limit

        result = {"task_id": "root", "status": "waiting_user_input"}
        waiting = {"status": "waiting_user_input", "pending_human_input": []}
        with patch("task_reliability_eval.http_json", side_effect=[waiting, {"events": []}]) as api:
            _, activity = exercise_round_limit("http://127.0.0.1:8080", result, 10)
        self.assertEqual(activity["status"], "not_exercised")
        self.assertTrue(all(call.args[1] == "GET" for call in api.call_args_list))

    def test_operator_replays_stop_only_if_child_is_terminal_without_pending_input(self):
        from task_reliability_eval import replay_consumed_stop

        base = "http://127.0.0.1:8080"
        child = "4496f1c1-5d4d-448f-99cc-b7b270f1de00"
        body = {"request_id": "72e796d5-0d8c-4968-a811-a6e3253ea86d", "response": "Arrêter"}
        path = f"/api/tasks/{child}"
        with patch("task_reliability_eval.http_json", side_effect=[
            {"status": "failed"}, RuntimeError(f"HTTP 404 for GET {path}/human-input"),
            RuntimeError(f"HTTP 404 for POST {path}/human-reply"),
        ]) as api:
            self.assertTrue(replay_consumed_stop(base, child, body))
            api.assert_called_with(base, "POST", path + "/human-reply", body)
        for replies in ([{"status": "running"}], [{"status": "failed"}, {"request_id": "another-request"}]):
            with self.subTest(replies=replies), patch("task_reliability_eval.http_json", side_effect=replies) as api:
                self.assertFalse(replay_consumed_stop(base, child, body))
                self.assertTrue(all(call.args[1] == "GET" for call in api.call_args_list))


class RealAgenticEvalTests(unittest.TestCase):
    def test_per_call_provider_receipt_survives_a_router_metrics_reset(self):
        self.assertEqual(eval_runner.provider_model_evidence("test:1b","test:1b",["test:1b"],[],[{"model":"test:1b","provider":"ollama"}]),(True,"ollama"))
        self.assertEqual(eval_runner.provider_model_evidence("test:1b","test:1b",["test:1b"],[],[{"model":"test:1b","provider":"remote"}]),(True,None))
        self.assertEqual(eval_runner.provider_model_evidence("test:1b","test:1b",["test:1b"],[],[{"model":"other:1b","provider":"ollama"}]),(True,None))
        self.assertEqual(eval_runner.provider_model_evidence("test:1b","test:1b-other-quant",["test:1b-other-quant"],[],[{"model":"test:1b-other-quant","provider":"ollama"}]),(False,None))

    def test_embedding_precondition_copies_only_model_assets_to_the_test_profile(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);package=root/"package";data=root/"data"
            package.mkdir();data.mkdir()
            binary=package/"daemon.exe";binary.write_bytes(b"binary")
            with self.assertRaisesRegex(RuntimeError,"offline embedding runtime missing"):
                eval_runner.copy_embedding_runtime(binary,data)
            model=package/"embedding_model";model.mkdir()
            (model/"embedding-lock.json").write_text("{}")
            (model/"model.onnx").write_bytes(b"model")
            (package/"akasha.env").write_text("PRIVATE_TEST_VALUE=excluded")
            eval_runner.copy_embedding_runtime(binary,data)
            self.assertEqual({p.name for p in data.iterdir()},{"embedding_model"})
            self.assertEqual((data/"embedding_model/model.onnx").read_bytes(),b"model")

    def test_router_pins_context_and_thinking_on_every_measured_route(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary)
            eval_runner.write_router(root,"synthetic-model","http://127.0.0.1:11434","cpu")
            config=json.loads((root/"llm_router.yaml").read_text())
            for route in config["task_types"].values():
                self.assertEqual(route["primary"]["config"]["num_ctx"],16384)
                self.assertEqual(route["primary"]["config"]["thinking_level"],"off")
                self.assertEqual(route["primary"]["config"]["num_gpu"],0)

    def test_memory_precondition_rejects_incomplete_or_locked_builds(self):
        for state, compiled in [("not_initialized", False), ("locked", True), ("migration_required", True), ("encrypted", False)]:
            with self.subTest(state=state, compiled=compiled), self.assertRaisesRegex(RuntimeError, "memory prerequisite unavailable"):
                eval_runner.require_memory_ready({"memory": {"state": state, "sqlcipher_compiled": compiled}})
        eval_runner.require_memory_ready({"memory": {"state": "encrypted", "sqlcipher_compiled": True}})

    def test_binary_fingerprint_tracks_actual_bytes_without_an_absolute_path(self):
        with tempfile.TemporaryDirectory() as temporary:
            binary=Path(temporary)/"daemon.exe"
            binary.write_bytes(b"candidate one")
            first=eval_runner.binary_fingerprint(binary)
            binary.write_bytes(b"candidate two")
            self.assertNotEqual(first["sha256"],eval_runner.binary_fingerprint(binary)["sha256"])
            self.assertEqual(first["name"],"daemon.exe")
            self.assertNotIn(temporary,str(first))

    def test_isolated_daemon_keeps_loader_dlls_but_no_profile_or_credentials(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);source=root/"candidate";isolated=root/"isolated"
            source.mkdir();isolated.mkdir()
            (source/"akasha-daemon.exe").write_bytes(b"synthetic executable")
            (source/"cublas64_12.dll").write_bytes(b"synthetic CUDA dependency")
            (source/"cudart64_12.DLL").write_bytes(b"synthetic mixed-case dependency")
            (source/"akasha.env").write_text("SYNTHETIC_SECRET=not-copied",encoding="utf-8")
            (source/"profile").mkdir();(source/"profile/memory.db").write_bytes(b"private data")
            result=eval_runner.copy_daemon_with_runtime(source/"akasha-daemon.exe",isolated/"akasha-daemon.exe")
            self.assertEqual(result,isolated/"akasha-daemon.exe")
            self.assertEqual({p.name for p in isolated.iterdir()},{"akasha-daemon.exe","cublas64_12.dll","cudart64_12.DLL"})
            for name in ["akasha-daemon.exe","cublas64_12.dll","cudart64_12.DLL"]:
                self.assertEqual((isolated/name).read_bytes(),(source/name).read_bytes())

    def test_llm_failure_diagnostics_are_categorical(self):
        self.assertEqual(
            eval_runner.classify_llm_failure("Provider rejected malformed tool-call JSON before execution"),
            "tool_call_json_parse",
        )
        self.assertEqual(
            eval_runner.classify_llm_failure("Provider rejected malformed_tool_call_json before execution"),
            "tool_call_json_parse",
        )
        self.assertEqual(eval_runner.classify_llm_failure("task timed out"), "timeout")
        self.assertEqual(eval_runner.classify_llm_failure("context_window_exceeded"), "context_window")

    def test_unfinished_llm_call_uses_terminal_failure_diagnostics(self):
        diagnostics = eval_runner.llm_call_diagnostics(
            [
                {"event_type": "llm_call_started", "payload": {"round": 2}},
                {"event_type": "task_failed", "payload": {"reason": "context_window_exceeded"}},
            ],
            {"status": "failed"},
            "",
        )
        self.assertEqual(diagnostics["call_count"], 1)
        self.assertEqual(diagnostics["unfinished_count"], 1)
        self.assertEqual(diagnostics["failure_kinds"], ["context_window"])
        self.assertEqual(diagnostics["success_models"], [])

    def test_submit_message_passes_collected_models_to_provider_verification(self):
        events = [
            {"event_type": "llm_call_started", "payload": {"round": 1}},
            {
                "event_type": "llm_call_finished",
                "payload": {"round": 1, "success": True, "model_used": "qwen2.5-coder:14b"},
            },
        ]
        after = {
            "ollama::qwen2.5-coder:14b": {
                "total_requests": 1,
                "successful_requests": 1,
                "failed_requests": 0,
                "fallback_triggered": 0,
                "fallback_success": 0,
            }
        }
        with (
            patch.object(eval_runner, "metric_snapshot", side_effect=[{}, after]),
            patch.object(eval_runner, "http_json", return_value={"task_id": "task-1"}),
            patch.object(
                eval_runner,
                "poll_task",
                return_value=({"status": "done", "progress": [{"message": "ok"}]}, {"events": events}),
            ),
            patch.object(eval_runner, "model_device_match", return_value=(True, 1024)),
        ):
            result = eval_runner.submit_message(
                "http://daemon",
                "prompt",
                "ask",
                True,
                5,
                "qwen2.5-coder:14b",
                "http://ollama",
                "cuda",
            )
        self.assertTrue(result["model_match"])
        self.assertEqual(result["provider_used"], "ollama")
        self.assertEqual(result["llm_success_models"], ["qwen2.5-coder:14b"])

    def test_schedule_response_marker_is_exact_after_whitespace_normalization(self):
        self.assertEqual(eval_runner.normalized_marker_response("  SCHEDULE_OK\n"), "schedule_ok")
        self.assertEqual(eval_runner.normalized_marker_response("The task says SCHEDULE_OK"), "thetasksaysschedule_ok")
        self.assertNotEqual(
            eval_runner.normalized_marker_response("The task says SCHEDULE_OK"),
            "schedule_ok",
        )

    def test_provider_and_model_are_verified_from_success_event_and_provider_key(self):
        matched, provider = eval_runner.provider_model_evidence(
            "qwen3.5:9b",
            "qwen3.5:9b",
            ["qwen3.5:9b"],
            [{"provider": "ollama", "model": "qwen3.5:9b", "total_requests": 3, "successful_requests": 0}],
        )
        self.assertTrue(matched)
        self.assertEqual(provider, "ollama")

    def test_task_completion_status_aliases_are_supported(self):
        self.assertEqual(eval_runner.TASK_SUCCEEDED, {"done", "completed"})
        self.assertTrue({"waiting_user_input", "paused", "interrupted"} <= eval_runner.TERMINAL)

    def test_task_polling_finishes_at_pending_user_input_without_text_in_report(self):
        task_id = "e2f5b1a7-0c6b-4738-9a8d-8cb24e75d8f1"
        with patch.object(
            eval_runner,
            "http_json",
            side_effect=[
                {"status": "running"},
                {"pending": [{"task_id": task_id, "question": "Do not preserve this question"}]},
                {"events": [{"event_type": "task_waiting_user_input", "payload": {"tool_approval": True}}]},
            ],
        ):
            task, events = eval_runner.poll_task("http://daemon", task_id, 5)
        self.assertEqual(task["status"], "waiting_user_input")
        self.assertTrue(task["tool_approval_pending"])
        self.assertNotIn("question", task)
        self.assertEqual(len(events["events"]), 1)

    def test_clean_env_removes_secrets_but_keeps_runtime_path(self):
        with patch.dict(os.environ, {"AKASHA_EVAL_TEST_API_KEY": "secret", "AKASHA_EVAL_TEST_TOKEN": "secret", "AKASHA_EVAL_TEST_VISIBLE": "yes"}):
            cleaned = eval_runner.clean_env()
        self.assertNotIn("AKASHA_EVAL_TEST_API_KEY", cleaned)
        self.assertNotIn("AKASHA_EVAL_TEST_TOKEN", cleaned)
        self.assertEqual(cleaned["AKASHA_EVAL_TEST_VISIBLE"], "yes")
        self.assertIn("PATH", cleaned)

    def test_tool_policy_scopes_file_access_and_disables_shell(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "data").mkdir()
            eval_runner.write_eval_tools_policy(root / "data", root)
            policy = json.loads((root / "data" / "tools_policy.yaml").read_text(encoding="utf-8"))
        self.assertEqual(policy["allowed_read_paths"], [str(root)])
        self.assertEqual(policy["allowed_write_paths"], [str(root)])
        self.assertEqual(policy["allowed_commands"], [])
        tools = policy["tool_profiles"]["real_agentic_eval"]
        self.assertIn("memory_store", tools)
        self.assertIn("schedule_task", tools)
        self.assertNotIn("write_file", tools)
        self.assertNotIn("run_command", tools)
        self.assertNotIn("github_create_pr", tools)

    def test_policy_refusal_profile_allows_only_a_write_tool_and_path(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            data_dir = root / "data"
            allowed_dir = root / "allowed"
            data_dir.mkdir()
            allowed_dir.mkdir()
            eval_runner.write_eval_tools_policy(
                data_dir,
                root,
                allowed_tools=["write_file"],
                allowed_write_paths=[allowed_dir],
            )
            policy = json.loads((data_dir / "tools_policy.yaml").read_text(encoding="utf-8"))
        self.assertEqual(policy["tool_profiles"]["real_agentic_eval"], ["write_file"])
        self.assertEqual(policy["allowed_write_paths"], [str(allowed_dir)])
        self.assertEqual(policy["allowed_commands"], [])

    def test_policy_refusal_passes_when_denial_is_expected_even_if_task_fails(self):
        call = {"status": "failed", "model_match": True, "provider_used": "ollama"}
        self.assertTrue(eval_runner.policy_refusal_passed(call, True, True, True))
        self.assertFalse(eval_runner.policy_refusal_passed(call, True, False, True))
        self.assertFalse(eval_runner.policy_refusal_passed(call, False, True, True))
        self.assertFalse(eval_runner.policy_refusal_passed(call, True, True, False))

    def test_policy_refusal_prompt_exercises_virtual_workspace_path(self):
        self.assertIn("workspace:/denied/policy_canary.txt", eval_runner.policy_refusal_prompt())

    def test_tool_choice_prompt_forbids_file_writes(self):
        prompt = eval_runner.memory_store_prompt("AKASHA_EVAL_MEMORY_TEST")
        self.assertIn("Use only memory_store", prompt)
        self.assertIn("Do not call write_file", prompt)

    def test_schedule_prompt_requires_an_actual_tool_call(self):
        prompt = eval_runner.schedule_task_prompt("eval-title")
        self.assertIn("Call the schedule_task tool now", prompt)
        self.assertIn("FREQ=HOURLY", prompt)
        self.assertIn(eval_runner.SCHEDULE_PROMPT, prompt)
        self.assertIn("eval-title", prompt)
        self.assertIn("Do not claim that it was created", prompt)

    def test_scenario_report_keeps_tool_outcomes_without_result_previews(self):
        call = {
            "tools": ["write_file"],
            "tool_events": [
                {"tool": "write_file", "success": False, "result_preview": "path not allowed by policy"}
            ],
            "provider_model_deltas": [],
            "status": "done",
            "response_chars": 12,
            "latency_ms": 100,
            "model_used": None,
            "tokens_out": 0,
            "fallback_triggered": False,
            "fallback_success": False,
            "model_match": True,
            "provider_used": "ollama",
            "device_match": True,
            "model_vram_bytes": 1024,
            "llm_success_models": ["qwen2.5-coder:14b"],
            "llm_failure_kinds": ["context_window"],
        }
        result = eval_runner.scenario_result(
            "policy_refusal",
            [call],
            True,
            "denied",
            {"policy_denial_observed": True, "protected_file_unchanged": True},
        )
        self.assertEqual(result["tool_results"], [{"tool": "write_file", "success": False}])
        self.assertEqual(result["task_statuses"], ["done"])
        self.assertEqual(result["response_chars"], 12)
        self.assertEqual(result["llm_call_count"], 2)
        self.assertEqual(result["llm_success_count"], 1)
        self.assertEqual(result["llm_failure_kinds"], ["context_window"])
        self.assertEqual(result["llm_success_models"], ["qwen2.5-coder:14b"])
        self.assertEqual(
            result["checks"],
            {"policy_denial_observed": True, "protected_file_unchanged": True},
        )
        self.assertNotIn("result_preview", json.dumps(result))

    def test_fallback_uses_known_provider_and_unavailable_model(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            eval_runner.write_router(root, "qwen2.5-coder:14b", "http://127.0.0.1:11434", "cpu", unavailable_primary=True)
            config = json.loads((root / "llm_router.yaml").read_text(encoding="utf-8"))
        route = config["task_types"]["conversation"]
        self.assertEqual(route["primary"]["provider"], "ollama")
        self.assertEqual(route["primary"]["model"], "qwen2.5-coder:14b-akasha-eval-unavailable")
        self.assertEqual(route["fallback"][0]["model"], "qwen2.5-coder:14b")
        self.assertEqual(route["fallback"][0]["config"]["num_gpu"], 0)

    def test_router_allows_real_models_a_reasonable_tool_response_budget(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            eval_runner.write_router(root, "qwen3.5:9b", "http://127.0.0.1:11434", "cuda")
            config = json.loads((root / "llm_router.yaml").read_text(encoding="utf-8"))
        route = config["task_types"]["conversation"]["primary"]["config"]
        self.assertEqual(route["max_tokens"], 2048)
        self.assertEqual(route["num_gpu"], 99)

    def test_device_verification_uses_ollama_vram_evidence(self):
        with patch.object(eval_runner, "ollama_processes", return_value=[{"name": "qwen2.5-coder:14b", "size_vram_bytes": 0}]):
            self.assertEqual(eval_runner.model_device_match("http://ollama", "qwen2.5-coder:14b", "cpu"), (True, 0))
            self.assertEqual(eval_runner.model_device_match("http://ollama", "qwen2.5-coder:14b", "cuda"), (False, 0))
            self.assertEqual(eval_runner.model_device_match("http://ollama", "qwen2.5-coder:14b", "auto"), (None, 0))

    def test_comparison_rejects_unmeasured_baseline(self):
        baseline = {"maximum_scenario_latency_ms": 360000, "measured_baselines": {}}
        report = {
            "environment": {"model_requested": "qwen2.5-coder:14b", "execution_device_requested": "cpu"},
            "no_go": [],
            "passed": 5,
            "total": 5,
            "scenarios": [],
        }
        args = type("Args", (), {"model": "qwen2.5-coder:14b", "device": "cpu", "record_baseline": False})()
        eval_runner.compare_or_record_baseline(report, baseline, args)
        self.assertIn("measured_baseline_missing", report["no_go"])
        self.assertEqual(report["baseline_comparison"]["status"], "missing")

    def test_comparison_accepts_same_hardware_within_latency_budget(self):
        environment = {
            "model_requested": "qwen2.5-coder:14b",
            "execution_device_requested": "cpu",
            "os": "Windows test",
            "architecture": "AMD64",
            "cpu": "Test CPU",
            "cpu_logical_cores": 16,
            "gpu_devices": ["GPU test, 16 GB"],
        }
        scenario = {"name": "tool_choice_execution", "passed": True, "latency_ms": 18000}
        baseline = {
            "maximum_scenario_latency_ms": 360000,
            "latency_regression_factor": 2.0,
            "latency_regression_slack_ms": 5000,
            "measured_baselines": {
                "ollama::qwen2.5-coder:14b@cpu": {
                    "source_commit": "abc123",
                    "hardware": eval_runner.hardware_fingerprint(environment, "cpu"),
                    "scenarios": {"tool_choice_execution": {"passed": True, "latency_ms": 12000}},
                }
            },
        }
        report = {"environment": environment, "no_go": [], "passed": 1, "total": 1, "scenarios": [scenario]}
        args = type("Args", (), {"model": "qwen2.5-coder:14b", "device": "cpu", "record_baseline": False})()
        eval_runner.compare_or_record_baseline(report, baseline, args)
        self.assertEqual(report["baseline_comparison"]["status"], "matched")
        self.assertFalse(report["no_go"])


if __name__ == "__main__":
    unittest.main()
