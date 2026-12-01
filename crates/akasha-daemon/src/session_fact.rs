//! Exact recall for explicitly stated identifiers in the current conversation.
use crate::memory::ConversationTurn;
use regex::Regex;
use std::collections::BTreeSet;
use std::sync::LazyLock;

pub(crate) fn is_query(message: &str) -> bool {
    let text = crate::consumer_workflow::user_text(message).trim().to_lowercase();
    if text.len() > 600 || !text.contains('?') {
        return false;
    }
    let question = text.split('?').next().unwrap_or_default();
    let lead_question = question.strip_prefix("after the restart, ").unwrap_or(question);
    let recall = [
        "cette conversation", "cette discussion", "en vigueur", "t'ai donné", "t’ai donné",
        "t’ai-je donné", "t'ai-je donné", "as-tu retenu", "this conversation", "after the restart",
        "did i give", "i gave you", "i ask you to remember",
    ];
    let lead = ["quel ", "quelle ", "what ", "rappelle", "remind"];
    let key = ["code", "référence", "repère", "passphrase", "reference", "identifier", "label"];
    lead.iter().any(|word| lead_question.starts_with(word))
        && recall.iter().any(|word| question.contains(word))
        && key.iter().any(|word| question.contains(word))
}

fn words(text: &str) -> BTreeSet<String> {
    text.to_lowercase().split(|ch: char| !ch.is_alphanumeric()).filter(|word| word.len() > 2)
        .filter(|word| !matches!(*word, "for" | "the" | "you" | "this" | "what" | "only" | "ask" | "remember"
            | "est" | "cette" | "quel" | "quelle" | "dans" | "pour" | "pas" | "toi" | "moi" | "donne" | "donné"
            | "conversation" | "discussion" | "after" | "restart" | "specific" | "reply" | "avec" | "uniquement"))
        .map(str::to_owned).collect()
}

pub(crate) fn resolve<'a>(message: &str, turns: &'a [ConversationTurn]) -> Option<&'a str> {
    if !is_query(message) {
        return None;
    }
    static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r"(?m)^\s*(?P<key>[^\n.!?]{4,150}?)(?:\s+(?i:est(?: désormais)?|is(?: now)?|devient|now is)\s+|\s*:\s*|\s*,\s+)(?P<value>[A-Z][A-Z0-9]{1,23}-[0-9]{2,16})\b"
    ).unwrap());
    static REMEMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r"(?m)^\s*(?P<key>(?i:remember|retiens|garde|note)\s+[^\n.!?]{4,150}?)\s+(?P<value>[A-Z][A-Z0-9]{1,23}-[0-9]{2,16})\b"
    ).unwrap());
    let keys = words(message.split('?').next().unwrap_or_default());
    for turn in turns.iter().rev().filter(|turn| turn.role == "user") {
        let text = crate::consumer_workflow::user_text(&turn.content);
        for part in text.split(['\n', '.', '!', '?']).rev() {
            let statement = part.split_once(',').filter(|(_, suffix)| {
                let suffix = suffix.trim_start().to_lowercase();
                ["remember ", "retiens ", "garde ", "note "].iter().any(|lead| suffix.starts_with(lead))
            }).map_or(part, |(_, suffix)| suffix);
            if let Some(entry) = ASSIGNMENT.captures(part).or_else(|| REMEMBER.captures(statement)) {
                let label = words(&entry["key"]);
                let hits = label.intersection(&keys).count();
                let short_passphrase = keys.contains("passphrase") && label.contains("passphrase")
                    && (label.len() == 1 || keys.len() == 1);
                if hits >= 2 || short_passphrase {
                    // A more verbose historical label must not override a newer applicable value.
                    return entry.name("value").map(|value| value.as_str());
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    fn turn(content: &str) -> ConversationTurn {
        ConversationTurn { role: "user".into(), content: content.into() }
    }

    #[test]
    fn short_correction_overrides_a_more_verbose_assignment() {
        let turns = [
            turn("The project passphrase for this conversation is PINE-674."),
            turn("The passphrase is now FIR-6891."),
            turn("The network passphrase is now OAK-531."),
        ];
        assert_eq!(
            resolve("What is the project passphrase for this conversation?", &turns),
            Some("FIR-6891")
        );
    }

    #[tokio::test]
    async fn recalls_latest_value_in_its_session_after_reopening_history() {
        let profile = tempfile::tempdir().unwrap();
        let store = crate::memory::ShortTermStore::with_persistence(20, 0.9, Some(profile.path().to_path_buf()));
        for (session, line) in [
            ("a", "Pour cette conversation, le code du dossier courant est LUCIOLE-391."),
            ("b", "The project passphrase for this conversation is PINE-674."),
            ("a", "Le code du dossier courant est désormais LUCIOLE-492."),
        ] {
            store.append(session, "user", line.into()).await;
        }
        let reopened = crate::memory::ShortTermStore::with_persistence(20, 0.9, Some(profile.path().to_path_buf()));
        let a = reopened.get_turns("a").await;
        let b = reopened.get_turns("b").await;
        assert_eq!(resolve("Quel est le code en vigueur du dossier courant ?", &a), Some("LUCIOLE-492"));
        assert_eq!(resolve("After the restart, what is the passphrase for this specific conversation?", &b), Some("PINE-674"));
        assert_eq!(resolve("Quel est le code en vigueur du dossier courant ?", &b), None);
        assert!(resolve("List a deployment label?", &[turn("The deployment label is FIR-6891.")]).is_none());
    }
}
