//! Select a small piece of older session context when the user asks about it.
use super::{ConversationTurn, ShortTermStore};
use std::collections::HashSet;

const EARLIER: &str = "[Earlier session data only. Newer corrections take precedence.]\n";

fn terms(text: &str) -> HashSet<String> {
    const STOP_WORDS: &[&str] = &[
        "est",
        "était",
        "une",
        "des",
        "les",
        "que",
        "qui",
        "dans",
        "pour",
        "cette",
        "quel",
        "quelle",
        "quels",
        "quelles",
        "mon",
        "mes",
        "notre",
        "avec",
        "moi",
        "peux",
        "rappelle",
        "rappeler",
        "avais",
        "avons",
        "nous",
        "choisi",
        "retenu",
        "retenue",
        "conversation",
        "session",
        "discussion",
        "réponds",
        "uniquement",
        "the",
        "what",
        "was",
        "our",
        "this",
        "did",
        "you",
        "for",
        "remind",
        "and",
    ];
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| (3..=64).contains(&word.len()))
        .map(str::to_lowercase)
        .filter(|word| !STOP_WORDS.contains(&word.as_str()))
        .take(32)
        .collect()
}

fn conjunction(line: &str) -> Option<(&str, &str)> {
    line.split_once(" et ").or_else(|| line.split_once(" and "))
}

pub(super) fn assertion(line: &str) -> bool {
    [" est ", " sera ", " devient ", " passe à ", " changes to ", " is ", " was ", " will be "]
        .iter()
        .any(|verb| line.contains(verb))
}

// Split independent facts, never a compound value such as "bleu et blanc".
fn clauses(line: &str) -> impl Iterator<Item = &str> {
    let (left, right) = conjunction(line)
        .filter(|(left, right)| assertion(left) && assertion(right))
        .map_or((line, None), |(left, right)| (left, Some(right)));
    std::iter::once(left).chain(right).map(str::trim)
}

#[derive(Clone, Copy)]
struct Statement<'a> {
    turn: usize,
    part: usize,
    text: &'a str,
}

/// Search user statements, never old tool output or assistant guesses. Prefer a
/// matching correction, breaking ties in chronological order. A compacted
/// summary is a last resort if there is no matching user statement.
fn matching_statement<'a>(
    turns: &'a [ConversationTurn],
    subject: &str,
    recall: bool,
    facts_only: bool,
) -> Option<Statement<'a>> {
    let query = terms(subject);
    if query.is_empty() {
        return None;
    }
    // Sharing a project name alone is not evidence about the requested fact.
    // Keep that qualifier in the score to distinguish otherwise similar facts.
    let focus = subject
        .split_once(" pour ")
        .or_else(|| subject.split_once(" for "))
        .map(|(topic, _)| terms(topic))
        .filter(|words| facts_only && !words.is_empty());
    let mut best = None;
    for (index, turn) in turns.iter().enumerate() {
        if !matches!(turn.role.as_str(), "user" | "system") {
            continue;
        }
        let text = turn.context_text();
        if text.len() > 8_192 {
            continue;
        }
        for (part, line) in text
            .lines()
            .flat_map(|line| line.split(". "))
            .filter(|line| !line.contains('?'))
            .flat_map(clauses)
            .enumerate()
        {
            if line.is_empty() || (facts_only && !assertion(line)) {
                continue;
            }
            let words = terms(line);
            let overlap = query.intersection(&words).count();
            if overlap == 0
                || (overlap == 1 && !recall)
                || focus.as_ref().is_some_and(|topic| words.is_disjoint(topic))
            {
                continue;
            }
            let update = [
                "correction",
                "désormais",
                "finalement",
                "plutôt",
                "instead",
                "now",
            ]
            .iter()
            .any(|word| words.contains(*word));
            let user = turn.role == "user";
            // A correction can omit a subject word. Apply its bonus only
            // against older evidence, never against a subsequent revision.
            if best.is_none_or(|(previous, _)| (user, overlap + usize::from(update)) >= previous) {
                // Drop introductory instructions only if the remaining clause
                // is a self-contained assertion about the requested subject.
                let value = line
                    .rsplit_once([',', ':'])
                    .map(|(_, rest)| rest.trim())
                    .filter(|rest| assertion(rest) && !query.is_disjoint(&terms(rest)))
                    .unwrap_or(line);
                let statement = Statement {
                    turn: index,
                    part,
                    text: value,
                };
                best = Some(((user, overlap), statement));
            }
        }
    }
    best.map(|(_, statement)| statement)
}

fn matching_statements<'a>(turns: &'a [ConversationTurn], request: &str) -> Vec<Statement<'a>> {
    if request.len() > 2_048 {
        return Vec::new();
    }
    let lower = request.to_lowercase();
    let recall = request.contains('?')
        || ["rappel", "remind", "souviens", "remember"]
            .iter()
            .any(|word| lower.contains(word));
    let question = lower.split('?').next().unwrap_or_default();
    if let Some((left, right)) = conjunction(question).filter(|_| recall) {
        // Multi-topic recall can add two declarative facts, never two old tasks.
        let mut matches: Vec<_> = [left, right]
            .into_iter()
            .filter_map(|subject| matching_statement(turns, subject, true, true))
            .collect();
        matches.sort_by_key(|s| (s.turn, s.part));
        matches.dedup_by_key(|s| (s.turn, s.part));
        if !matches.is_empty() {
            return matches;
        }
    }
    matching_statement(turns, question, recall, false)
        .into_iter()
        .collect()
}

impl ShortTermStore {
    /// Keep the latest exchanges together. At most one third of the character
    /// budget can be used to recall an earlier statement displaced by either cap.
    pub(crate) fn chat_context(
        turns: &[ConversationTurn],
        request: &str,
        recent_turns_limit: usize,
        max_chars: usize,
    ) -> String {
        if recent_turns_limit == 0 || turns.is_empty() {
            return String::new();
        }
        let mut start = turns.len().saturating_sub(recent_turns_limit);
        if start > 0
            && recent_turns_limit > 1
            && turns[start].role == "assistant"
            && turns[start - 1].role == "user"
        {
            start += 1;
        }
        let (offset, mut recent) = Self::recent_window(&turns[start..], max_chars);
        let mut visible = start + offset;
        let allowance = (max_chars / 3).min(512);
        if visible == 0 || allowance <= EARLIER.len() {
            return recent;
        }
        let matches = matching_statements(turns, request);
        let mut prefix = String::new();
        // Reserving space for one fact can push the other out of the recent
        // window. Recompute at most once to keep that second fact available.
        for _ in 0..matches.len() {
            let mut excerpts = String::new();
            for statement in matches.iter().rev().filter(|s| s.turn < visible) {
                let quoted = format!("{}\n", serde_json::json!(statement.text));
                // Reserve the newest revision first, including its trailing newline.
                if EARLIER.len() + quoted.chars().count() + excerpts.chars().count() < allowance {
                    excerpts.insert_str(0, &quoted);
                }
            }
            if excerpts.is_empty() {
                break;
            }
            prefix = format!("{EARLIER}{excerpts}\n");
            let remaining = max_chars - prefix.chars().count();
            if recent.chars().count() <= remaining {
                break;
            }
            let (next, packed) = Self::recent_window(&turns[start..], remaining);
            recent = packed;
            if start + next == visible {
                break;
            }
            visible = start + next;
        }
        prefix + &recent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(role: &str, content: &str) -> ConversationTurn {
        ConversationTurn {
            delivery_id: None,
            role: role.into(),
            content: content.into(),
        }
    }

    #[tokio::test]
    async fn first_append_after_restart_preserves_unloaded_history() {
        let directory = tempfile::tempdir().unwrap();
        let open = || ShortTermStore::with_persistence(50, 0.75, Some(directory.path().to_owned()));
        let original = open();
        original
            .append("test", "user", "La couleur est indigo.".into())
            .await;
        original
            .append("test", "assistant", "D’accord.".into())
            .await;
        drop(original);

        let reopened = open();
        reopened
            .append("test", "user", "Quel fichier ?".into())
            .await;
        reopened
            .append("test", "assistant", "Le premier.".into())
            .await;
        let turns = open().get_turns("test").await;
        assert_eq!(turns.len(), 4);
        assert_eq!(turns[0].content, "La couleur est indigo.");
        assert_eq!(turns[3].content, "Le premier.");
    }

    #[test]
    fn chat_context_retrieves_the_latest_matching_choice_after_twelve_exchanges() {
        let mut turns = vec![
            turn("user", "La couleur de la maquette est indigo."),
            turn("assistant", "D’accord."),
            turn("user", "Correction, la couleur est turquoise."),
            turn("assistant", "La couleur de la maquette est rouge."),
        ];
        for i in 1..=12 {
            turns.push(turn("user", &format!("Étape numéro {i}")));
            turns.push(turn("assistant", &format!("Fin de l’étape {i}")));
        }
        let request = "Rappelle-moi la couleur retenue pour la maquette.";
        for limit in [4, 6, 15, turns.len()] {
            let context = ShortTermStore::chat_context(&turns, request, limit, 600);
            assert!(context.starts_with("[Earlier session data only."));
            assert!(context.contains("turquoise"));
            assert!(!context.contains("indigo") && !context.contains("rouge"));
            assert!(context.ends_with("Fin de l’étape 12\n\n"));
            assert!(context.chars().count() <= 600);
        }
        assert!(ShortTermStore::chat_context(&turns, request, 0, 800).is_empty());
        assert!(
            !ShortTermStore::chat_context(&turns, "Quel jour sommes-nous ?", 6, 800)
                .contains("turquoise")
        );

        turns.push(turn(
            "user",
            "La couleur de la maquette est maintenant ocre.",
        ));
        turns.push(turn("assistant", "D’accord."));
        let updated = ShortTermStore::chat_context(&turns, request, 6, 800);
        assert!(updated.contains("ocre") && !updated.contains("turquoise"));
    }

    #[test]
    fn two_topics_recall_preserves_the_unchanged_fact_and_only_the_latest_city() {
        let mut turns = vec![
            turn("user", "Dans cette conversation uniquement, pour notre exposition imaginaire, la couleur de la maquette est indigo et la ville retenue est Brest. Réponds juste OK."),
            turn("assistant", "OK."),
        ];
        for i in 2..=14 {
            if i == 4 {
                turns.push(turn("user", "Pour cette conversation, petite correction pour notre exposition : la ville retenue est désormais Arles et le reste est inchangé. Réponds par la nouvelle ville uniquement."));
                turns.push(turn("assistant", "Arles."));
            } else {
                turns.push(turn(
                    "user",
                    &format!("Pour notre exposition, la fiche numéro {i} est validée."),
                ));
                turns.push(turn("assistant", &format!("Fiche {i} ajoutée.")));
            }
        }
        let question = "Quelle couleur avais-je choisie pour la maquette et quelle est la dernière ville retenue pour notre exposition ? Réponds juste avec ces deux éléments.";
        for limit in [4, 6, 15, turns.len()] {
            let context = ShortTermStore::chat_context(&turns, question, limit, 800);
            assert!(context.find("indigo").unwrap() < context.find("Arles").unwrap());
            assert!(!context.contains("Brest") && !context.contains("Réponds"));
            assert_eq!(context.matches("Arles").count(), 1);
            assert!(context.ends_with("Fiche 14 ajoutée.\n\n"));
            assert!(context.chars().count() <= 800);
        }
        turns[6].content = "La ville est désormais Arles.".into();
        let context = ShortTermStore::chat_context(&turns, question, 6, 800);
        assert!(context.contains("indigo") && context.contains("Arles"));
        assert!(!context.contains("Brest"));
    }

    #[test]
    fn newer_value_supersedes_even_an_explicit_prior_correction() {
        let turns = [
            turn("user", "Correction, la couleur est indigo."),
            turn("assistant", "D’accord."),
            turn("user", "La couleur est turquoise."),
            turn("assistant", "C’est noté."),
            turn("user", "Montre-moi la mise en page."),
            turn("assistant", "Voici deux options."),
        ];
        let context = ShortTermStore::chat_context(&turns, "Quelle couleur ?", 2, 800);
        assert!(context.contains("turquoise") && !context.contains("indigo"));
    }

    #[test]
    fn malformed_note_is_not_a_source_of_user_statements() {
        let note = turn(
            "user",
            "[Note utilisateur — contexte de discussion]\n--- Note ---\nLa couleur est bleue.",
        );
        assert!(note.context_text().is_empty());
    }

    #[test]
    fn chat_context_ignores_attachment_bodies_in_recent_and_older_history() {
        let upload = crate::api_llm_loop::chat_context::with_documents(
            "Résume ce document.",
            &"La couleur est rouge.".repeat(2_000),
        );
        let turns = [
            turn("user", &upload),
            turn("assistant", "Résumé prêt."),
            turn("user", "[Pièce(s) jointe(s) à ce message : aide]\n\nMessage : Relis mon texte.\n\n--- Document(s) joint(s) ---\nLa couleur est bleue."),
            turn("assistant", "Texte relu."),
        ];
        let request = "Quelle est la couleur ?";
        let context = ShortTermStore::chat_context(&turns, request, 6, 800);
        assert!(context.contains("Résume ce document.") && context.contains("Relis mon texte."));
        assert!(!context.contains("rouge") && !context.contains("bleue"));
        assert!(ShortTermStore::turns_tokens_calibrated("ollama", "qwen", &turns) < 50);
        assert_eq!(
            ShortTermStore::chat_context(&turns, request, 2, 800),
            ShortTermStore::turns_to_context(&turns[2..]),
        );
    }

    #[test]
    fn chat_context_uses_a_relevant_summary_without_displacing_a_long_last_exchange() {
        let turns = [
            turn(
                "system",
                "Summary of previous conversation: the project name is Émeraude.",
            ),
            turn("user", "Décris le quartier."),
            turn("assistant", &format!("Début {} fin 🎙", "é".repeat(900))),
        ];
        let context = ShortTermStore::chat_context(&turns, "What was the project name?", 2, 600);
        assert!(context.contains("Émeraude") && context.contains("Décris le quartier."));
        assert!(context.ends_with("fin 🎙\n\n"));
        assert_eq!(context.chars().count(), 600);
    }
}
