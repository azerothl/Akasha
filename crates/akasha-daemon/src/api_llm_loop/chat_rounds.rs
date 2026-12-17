//! Bounded extensions for interactive chat. Studio and explicit budgets have their own rules.
use std::collections::{hash_map::DefaultHasher, HashSet};
use std::hash::{Hash, Hasher};

pub(super) const DEFAULT_ROUNDS: u32 = 10;
const MAX_AUTOMATIC_ROUNDS: u32 = 30;

// Keep only transient fingerprints, never copies of arguments or source documents.
fn fingerprint(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

#[derive(Default)]
pub(super) struct ChatRounds {
    calls: HashSet<u64>,
    results: HashSet<u64>,
    recent_progress: u8,
    repeated_effect: bool,
}

impl ChatRounds {
    pub(super) fn for_default_chat(ordinary_chat: bool, explicit_limit: bool) -> Option<Self> {
        (ordinary_chat && !explicit_limit).then(Self::default)
    }

    /// Do not replay an effect that already succeeded, even across a budget boundary.
    pub(super) fn would_replay(&self, round: u32, tool: &str, args: &[String]) -> bool {
        round > DEFAULT_ROUNDS && self.calls.contains(&fingerprint((tool, args)))
    }

    /// Called only on a successful invocation. An unchanged request with volatile
    /// output, a different request returning the same result, or bookkeeping
    /// alone cannot earn additional rounds.
    pub(super) fn observe_success(
        &mut self,
        tool: &str,
        args: &[String],
        result: &str,
        read_only: bool,
    ) -> bool {
        let fresh_call = self.calls.insert(fingerprint((tool, args)));
        if !fresh_call && !read_only {
            self.repeated_effect = true;
        }
        let result = result.trim();
        let fresh_result = self.results.insert(fingerprint(result));
        fresh_call
            && fresh_result
            && !result.is_empty()
            && !matches!(
                tool,
                "ask_user" | "read_todos" | "list_tools" | "list_skills" | "budget_status"
            )
            && (read_only
                || matches!(
                    tool,
                    "write_file" | "write_code" | "edit_file" | "apply_patch" | "search_replace"
                ))
    }

    /// One vote per round, including the boundary round itself. Require fresh
    /// progress now and in at least three of the last five completed rounds.
    pub(super) fn finish_round(&mut self, round: u32, limit: u32, progress: bool) -> Option<u32> {
        self.recent_progress = (self.recent_progress << 1 | u8::from(progress)) & 0b11111;
        if round != limit
            || limit >= MAX_AUTOMATIC_ROUNDS
            || self.repeated_effect
            || !progress
            || self.recent_progress.count_ones() < 3
        {
            return None;
        }
        Some((limit + DEFAULT_ROUNDS).min(MAX_AUTOMATIC_ROUNDS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ordinary_chat_without_a_configured_limit_can_extend() {
        assert!(ChatRounds::for_default_chat(false, false).is_none());
        assert!(ChatRounds::for_default_chat(true, true).is_none());
        assert!(ChatRounds::for_default_chat(true, false).is_some());
    }

    #[test]
    fn counts_the_last_round_once_and_requires_fresh_progress_for_each_extension() {
        let mut budget = ChatRounds::default();
        let mut limit = DEFAULT_ROUNDS;
        let mut extensions = vec![];
        for round in 1..=30 {
            let fresh = budget.observe_success(
                "read_file",
                &[format!("{round}.md")],
                &round.to_string(),
                true,
            );
            let progress = fresh && matches!(round % 10, 6 | 9 | 0);
            if let Some(next) = budget.finish_round(round, limit, progress) {
                extensions.push((round, next));
                limit = next;
            }
        }
        assert_eq!(extensions, [(10, 20), (20, 30)]);
    }

    #[test]
    fn stale_progress_a_failed_last_batch_or_bookkeeping_do_not_extend() {
        for productive in [vec![1, 2, 3, 10], vec![6, 7, 8, 9], vec![9, 10]] {
            let mut budget = ChatRounds::default();
            for round in 1..=10 {
                assert_eq!(
                    budget.finish_round(round, 10, productive.contains(&round)),
                    None
                );
            }
        }
        let mut budget = ChatRounds::default();
        assert!(!budget.observe_success("list_tools", &[], "catalogue", true));
        assert!(!budget.observe_success("read_todos", &[], "todo 1", true));
        assert!(!budget.observe_success("read_file", &["empty".into()], " ", true));
        assert!(budget.observe_success("read_file", &["a".into()], "content", true));
        assert!(!budget.observe_success("read_file", &["a".into()], "changed", true));
        assert!(!budget.observe_success("read_file", &["b".into()], "content", true));
    }

    #[test]
    fn repeated_effects_block_extensions_and_are_not_replayed_during_one() {
        let mut budget = ChatRounds::default();
        let args = ["a.txt".into(), "data".into()];
        assert!(budget.observe_success("write_file", &args, "saved", false));
        assert!(!budget.would_replay(10, "write_file", &args));
        assert!(budget.would_replay(11, "write_file", &args));
        assert!(!budget.would_replay(11, "write_file", &["b.txt".into(), "data".into()]));
        assert!(!budget.observe_success("write_file", &args, "saved again", false));
        for round in 1..=10 {
            assert_eq!(budget.finish_round(round, 10, true), None);
        }
    }
}
