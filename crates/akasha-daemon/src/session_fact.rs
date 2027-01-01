//! Exact recall for explicitly stated identifiers in the current conversation.
use crate::memory::ConversationTurn;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

pub(crate) fn is_session_scoped(message: &str) -> bool {
    let text = crate::consumer_workflow::user_text(message).to_lowercase();
    ["cette conversation", "cette discussion", "cette session", "ce chat",
     "this conversation", "this discussion", "this session", "this chat"]
        .iter().any(|phrase| text.contains(phrase))
}

pub(crate) fn unavailable(message: &str) -> &'static str {
    let text = crate::consumer_workflow::user_text(message).trim().to_lowercase();
    if text.starts_with("what ") || text.starts_with("remind") || text.starts_with("after the restart, ") {
        "I cannot identify a unique matching value in this conversation."
    } else {
        "Je ne trouve pas de valeur unique pour cet identifiant dans cette conversation."
    }
}

pub(crate) fn is_query(message: &str) -> bool {
    is_chat_query(message, false)
}

pub(crate) fn is_chat_query(message: &str, personal: bool) -> bool {
    let text = crate::consumer_workflow::user_text(message).trim().to_lowercase();
    if text.len() > 600 || !text.contains('?') {
        return false;
    }
    let question = text.split('?').next().unwrap_or_default();
    let lead_question = question.strip_prefix("after the restart, ").unwrap_or(question);
    let recall = [
        "t'ai donné", "t’ai donné",
        "t’ai-je donné", "t'ai-je donné", "as-tu retenu", "after the restart",
        "did i give", "i gave you", "i ask you to remember",
    ];
    let lead = ["quel ", "quelle ", "what ", "rappelle", "remind"];
    let key = ["code", "référence", "repère", "passphrase", "reference", "identifier", "label"];
    lead.iter().any(|word| lead_question.starts_with(word))
        // "En vigueur" alone can refer to the current contents of an agent's
        // workspace. Only explicit conversation recall bypasses a personal agent.
        && (is_session_scoped(question) || recall.iter().any(|word| question.contains(word))
            || (!personal && question.contains("en vigueur")))
        && question.split(|ch: char| !ch.is_alphanumeric()).any(|word| key.contains(&word))
}

fn words(text: &str) -> BTreeSet<String> {
    text.to_lowercase().split(|ch: char| !ch.is_alphanumeric()).filter(|word| !word.is_empty())
        .filter(|word| !matches!(*word, "for" | "the" | "you" | "this" | "what" | "only" | "ask" | "remember"
            | "est" | "cette" | "quel" | "quelle" | "dans" | "pour" | "pas" | "toi" | "moi" | "donne" | "donné"
            | "conversation" | "discussion" | "session" | "chat" | "after" | "restart" | "specific" | "reply" | "avec" | "uniquement"
            | "did" | "give" | "gave" | "remind" | "retiens" | "garde" | "note" | "rappelle" | "donnée"
            | "retenu" | "vigueur" | "désormais" | "now" | "is" | "in" | "on" | "of" | "to" | "my" | "me"
            | "i" | "an" | "as" | "it" | "le" | "la" | "les" | "du" | "des" | "de" | "en" | "ce" | "cet"
            | "un" | "une" | "t" | "ai" | "je" | "qu" | "d" | "l"))
        .map(str::to_owned).collect()
}

fn subject(mut words: BTreeSet<String>) -> Option<(&'static str, BTreeSet<String>)> {
    let mut kind = None;
    for name in ["code", "référence", "repère", "passphrase", "reference", "identifier", "label"] {
        if words.remove(name) {
            if kind.is_some() {
                return None;
            }
            kind = Some(name);
        }
    }
    Some((kind?, words))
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
    let question = crate::consumer_workflow::user_text(message)
        .split('?').next().unwrap_or_default().to_lowercase().replace('’', "'");
    let question = question
        .replace("que je t'ai donné", "")
        .replace("que je t'ai donne", "")
        .replace("au début de cette conversation", "")
        .replace("au début de cette discussion", "")
        .replace("at the start of this conversation", "");
    let (kind, requested) = subject(words(&question))?;
    let mut subjects = BTreeSet::new();
    let mut values = BTreeMap::new();
    for turn in turns.iter().filter(|turn| turn.role == "user") {
        let text = turn.context_text();
        for part in text.split(['\n', '.', '!', '?']) {
            let statement = part.split_once(',').filter(|(_, suffix)| {
                let suffix = suffix.trim_start().to_lowercase();
                ["remember ", "retiens ", "garde ", "note "].iter().any(|lead| suffix.starts_with(lead))
            }).map_or(part, |(_, suffix)| suffix);
            if let Some(entry) = ASSIGNMENT.captures(part).or_else(|| REMEMBER.captures(statement)) {
                let Some((statement_kind, label)) = subject(words(&entry["key"])) else {
                    continue;
                };
                if statement_kind != kind {
                    continue;
                }
                let label = if label.is_empty() {
                    // A correction without a subject is only safe if there is at most one.
                    if subjects.len() > 1 {
                        values.clear();
                        continue;
                    }
                    subjects.first().cloned().unwrap_or_default()
                } else {
                    subjects.insert(label.clone());
                    label
                };
                values.insert(label, entry.name("value")?.as_str());
            }
        }
    }
    if requested.is_empty() && subjects.len() <= 1 && values.len() == 1 {
        return values.into_values().next();
    }
    if requested.is_empty() {
        return None;
    }
    values.remove(&requested)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn turn(content: &str) -> ConversationTurn {
        ConversationTurn { delivery_id: None, role: "user".into(), content: content.into() }
    }

    #[test]
    fn personal_agent_keeps_file_questions_but_recalls_explicit_session_identifiers() {
        assert!(!is_chat_query("Quel est le code en vigueur dans le fichier projet.txt ?", true));
        assert!(is_chat_query("Quel est le code en vigueur dans cette discussion ?", true));
        assert!(is_chat_query("Quel code t’ai-je donné ?", true));
        assert!(is_chat_query("What code did I give you?", true));
    }

    #[test]
    fn scoped_recall_is_distinct_from_general_questions_and_global_preferences() {
        for text in ["Pour cette conversation, je suis Alex.", "Only in THIS CHAT, call me Sam."] {
            assert!(is_session_scoped(text));
        }
        assert!(!is_session_scoped("My name is Alex."));
        assert!(!is_query("Quel codec est en vigueur ?"));
        for text in ["Quel est le code en vigueur du dossier courant ?", "What is the code in this chat?"] {
            assert!(is_query(text));
            assert_eq!(resolve(text, &[]), None);
            assert!(unavailable(text).contains("conversation"));
        }
    }

    #[test]
    fn attached_identifiers_never_override_a_user_statement() {
        let question = "Quel est le code en vigueur du dossier courant ?";
        let upload = turn(&crate::api_llm_loop::chat_context::with_documents(
            "Résume la pièce jointe.",
            "Le code du dossier courant est FAUX-111.",
        ));
        let note = turn("[Note utilisateur — contexte de discussion]\nTitre : suivi\n--- Note ---\nLe code du dossier courant est FAUX-222.\n--- Fin note ---\n\nMessage : Fais une synthèse.");
        let turns = [turn("Le code du dossier courant est JADE-391."), upload, note];
        assert_eq!(resolve(question, &turns), Some("JADE-391"));
        assert_eq!(resolve(question, &turns[1..]), None);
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

    #[test]
    fn recall_requires_the_same_subject_and_rejects_an_ambiguous_query() {
        let turns = [
            turn("The project alpha code is ALPHA-111."),
            turn("The project beta code is BETA-222."),
            turn("The project beta code is now BETA-333."),
        ];
        assert_eq!(
            resolve("What is the project alpha code for this conversation?", &turns),
            Some("ALPHA-111")
        );
        assert_eq!(
            resolve("What is the project beta code for this conversation?", &turns),
            Some("BETA-333")
        );
        assert_eq!(resolve("What is the code for this conversation?", &turns), None);
        assert_eq!(resolve("What is the project gamma code for this conversation?", &turns), None);
        let mut turns = Vec::from(turns);
        turns.push(turn("The code is now OTHER-444."));
        assert_eq!(resolve("What is the project alpha code for this conversation?", &turns), None);

        let short = [
            turn("The project A code is ALPHA-111."),
            turn("The project B code is BETA-222."),
        ];
        assert_eq!(resolve("What is the project A code for this conversation?", &short), Some("ALPHA-111"));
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
        assert_eq!(
            resolve("Quel est le code du dossier courant que je t’ai donné au début de cette conversation ?",
                &a[..1]), Some("LUCIOLE-391")
        );
        assert_eq!(resolve("After the restart, what is the passphrase for this specific conversation?", &b), Some("PINE-674"));
        assert_eq!(resolve("Quel est le code en vigueur du dossier courant ?", &b), None);
        assert!(resolve("List a deployment label?", &[turn("The deployment label is FIR-6891.")]).is_none());
    }
}
