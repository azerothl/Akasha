//! Explicit termination is independent of the prose returned by a model.
use serde::{Serialize,Deserialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TerminationReason {
    #[default]
    Success,
    ModelEmpty,
    ToolLoop,
    ToolError,
    BudgetExhausted,
    ProviderError,
    Timeout,
    ToolRoundLimit,
    VerificationFailed,
    ContextUnavailable,
    Cancelled,
}

#[derive(Default,Clone,Serialize,Deserialize)]
pub(crate) struct RunOutcome {
    pub termination: TerminationReason,
    pub successful_tool_calls: u32,
    pub failed_tool_calls: u32,
    pub checks: Vec<serde_json::Value>,
}

impl RunOutcome {
    pub fn confirmed_file_mutation(&self)->bool {self.checks.iter().any(|c|c["kind"]=="requested_file_effects" && c["confirmed"]==true)}
    pub fn has_file_effect_progress(&self)->bool {self.checks.iter().any(|c|c["kind"]=="requested_file_effects" && c["scope"]["goals"].as_array().is_some_and(|goals|goals.iter().any(|g|g["changed"]==true)))}
    pub fn requires_file_effect(&self)->bool {self.checks.iter().any(|c|c["kind"]=="requested_file_effects")}
    pub fn failed(&self) -> bool {
        self.termination != TerminationReason::Success
    }

    pub fn json(&self, reason: Option<String>) -> serde_json::Value {
        serde_json::json!({
            "schema_version": 1,
            "termination_reason": self.termination,
            "result": if self.termination == TerminationReason::Cancelled { "cancelled" } else if !self.failed() { "succeeded" } else if self.successful_tool_calls > 0 { "partial" } else { "failed" },
            "successful_tool_calls": self.successful_tool_calls,
            "failed_tool_calls": self.failed_tool_calls,
            "confirmed_file_mutation": self.confirmed_file_mutation(),
            "planning_verified": !self.failed() && self.checks.iter().any(|c|c["kind"]=="kanban_plan" && c["status"]=="passed"),
            "verification": self.checks,
            // A normal model termination is never itself evidence of acceptance.
            "acceptance_verified": !self.failed() && !self.checks.is_empty()
                // A protocol retry is diagnostic, not a failed acceptance check.
                // Keep its trace, and require a successful tool run.
                && self.checks.iter().all(|c| c["status"] == "passed"
                    || (c["kind"] == "kanban_usage" && c["status"] == "recorded")
                    || (c["kind"] == "studio_source_retry" && c["status"] == "retried")
                    || (c["kind"] == "tool_protocol_retry" && c["status"] == "retried"
                        && self.successful_tool_calls > 0 && self.failed_tool_calls == 0))
                && self.checks.iter().any(|c| c["kind"] == "acceptance"),
            "reason": reason,
        })
    }
}

#[cfg(test)]
mod acceptance_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn source_retry_needs_separate_successful_acceptance() {
        let mut outcome = RunOutcome::default();
        outcome.checks.push(json!({"kind":"studio_source_retry","status":"retried"}));
        assert_eq!(outcome.json(None)["acceptance_verified"], false);
        outcome.checks.push(json!({"kind":"acceptance","status":"passed"}));
        assert_eq!(outcome.json(None)["acceptance_verified"], true);
        outcome.checks.push(json!({"kind":"studio_browser_preflight","status":"failed"}));
        assert_eq!(outcome.json(None)["acceptance_verified"], false);
    }
    #[test]
    fn token_accounting_is_neither_acceptance_nor_a_failed_check() {
        let mut outcome = RunOutcome::default();
        outcome.checks.push(json!({"kind":"kanban_usage","status":"recorded","total":7535}));
        assert_eq!(outcome.json(None)["acceptance_verified"], false);
        outcome.checks.push(json!({"kind":"acceptance","status":"passed"}));
        assert_eq!(outcome.json(None)["acceptance_verified"], true);
        outcome.checks.push(json!({"kind":"project_build","status":"failed"}));
        assert_eq!(outcome.json(None)["acceptance_verified"], false);
        outcome.checks.pop();
        outcome.termination = TerminationReason::BudgetExhausted;
        assert_eq!(outcome.json(None)["acceptance_verified"], false);
    }


    #[test]
    fn recovered_protocol_retry_requires_real_acceptance_and_no_failed_check() {
        let mut outcome = RunOutcome::default();
        outcome.checks.push(json!({"kind":"tool_protocol_retry","status":"retried"}));
        outcome.successful_tool_calls = 1;
        assert_eq!(outcome.json(None)["acceptance_verified"], false);
        outcome.checks.push(json!({"kind":"acceptance","status":"passed"}));
        assert_eq!(outcome.json(None)["acceptance_verified"], true);
        outcome.checks.push(json!({"kind":"project_build","status":"failed"}));
        assert_eq!(outcome.json(None)["acceptance_verified"], false);
    }
}
