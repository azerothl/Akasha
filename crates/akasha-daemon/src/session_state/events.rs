//! Small replayable event ledger for French chat. It is always rebuilt from the
//! user's messages. Earlier answers, including incorrect ones, are never facts.
//! Keep registration totals and free admissions separate, so transfers, price
//! changes and conversions do not duplicate participants.

use regex::Regex;
use std::sync::LazyLock;

macro_rules! rx {
    ($expression:expr) => {{
        static PATTERN: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($expression).expect("constant event pattern"));
        &*PATTERN
    }};
}

mod query;
mod update;

#[derive(Default, Debug)]
struct Event {
    key: String,
    lead: Option<String>,
    room: Option<String>,
    first_room: Option<String>,
    total: Option<i64>,
    free: Option<i64>,
    price: Option<i64>,
    start: Option<i64>,
    duration: Option<i64>,
}

impl Event {
    fn assign_room(&mut self, value: &str) {
        self.first_room.get_or_insert_with(|| value.to_owned());
        self.room = Some(value.to_owned());
    }

    fn paying(&self) -> Option<i64> {
        let n = self.total? - self.free?;
        (n >= 0).then_some(n)
    }

    fn proceeds(&self) -> Option<i64> {
        self.paying()?.checked_mul(self.price?)
    }

    fn end(&self) -> Option<i64> {
        self.start?.checked_add(self.duration?)
    }
}

#[derive(Default, Debug)]
struct Ledger {
    events: Vec<Event>,
    // The following three budget fields use cents.
    cap: Option<i64>,
    fixed: Option<i64>,
    variable: Option<i64>,
    gaps: std::collections::BTreeMap<(usize, usize), i64>,
    missing: Option<String>,
}

fn integer(s: &str) -> Option<i64> {
    const UNITS: [&str; 20] = [
        "zéro", "un", "deux", "trois", "quatre", "cinq", "six", "sept", "huit", "neuf", "dix",
        "onze", "douze", "treize", "quatorze", "quinze", "seize", "dix-sept", "dix-huit",
        "dix-neuf",
    ];
    match s {
        "une" => Some(1),
        "vingt" => Some(20),
        "trente" => Some(30),
        "quarante" => Some(40),
        "cinquante" => Some(50),
        "soixante" => Some(60),
        _ if s.len() <= 7 && s.bytes().all(|c| c.is_ascii_digit()) => s.parse().ok(),
        _ => UNITS.iter().position(|&n| n == s).map(|p| p as i64),
    }
}

fn first_number(s: &str, pattern: &Regex) -> Option<i64> {
    pattern
        .captures_iter(s)
        .find_map(|cap| integer(cap.get(1)?.as_str()))
}

fn any(s: &str, words: &[&str]) -> bool {
    words.iter().any(|word| s.contains(word))
}

impl Ledger {
    fn event_id(&self, name: &str) -> Option<usize> {
        self.events.iter().position(|e| e.key == name)
    }

    fn mentions(&self, text: &str) -> Vec<usize> {
        let mut ids = Vec::new();
        for token in rx!(r"[\p{L}\d_-]+").find_iter(text) {
            if let Some(id) = self.event_id(token.as_str()) {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        ids
    }

    fn set_gap(&mut self, q: &str) {
        let Some(n) = first_number(
            q,
            rx!(r"\b([\p{L}\d-]+) minutes? de (?:battement|marge|pause)"),
        ) else {
            return;
        };
        if let [a, b] = self.mentions(q).as_slice() {
            self.gaps.insert(((*a).min(*b), (*a).max(*b)), n);
        }
    }

    fn sum(&self, ids: &[usize], field: fn(&Event) -> Option<i64>) -> Option<i64> {
        if ids.is_empty() {
            return None;
        }
        ids.iter()
            .try_fold(0i64, |n, &id| n.checked_add(field(&self.events[id])?))
    }
}

// Ignore quoted excerpts while extracting facts. Refuse an unterminated quote
// instead of letting a draft supply a new price, room or instruction.
fn clean(message: &str) -> Option<String> {
    let stripped = rx!(r#"«[^»]*»|“[^”]*”|"[^"]*"|\x60[^\x60]*\x60"#).replace_all(message, " ");
    if stripped.contains(['«', '»', '“', '”', '"', '\x60']) {
        return None;
    }
    Some(
        stripped
            .replace('’', "'")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    )
}

// Answers to questions are not evidence. Keep explicit corrections and
// missing-value instructions, including those written as imperatives.
fn event_statements(text: &str) -> String {
    crate::inline_reply::sentences(text)
        .into_iter()
        .map(|(part, _)| part.trim())
        .filter(|part| {
            let question =
                rx!(r"(?i)^(?:est-ce qu(?:e\b|')|(?:qui|quels?|quelles?|combien|quand|où)\b)");
            !part.ends_with('?')
                && (!question.is_match(part)
                    || rx!(r"(?i)^(?:quand|où|qui|quels?|quelles?|combien)\b[^,]+,\s+\S")
                        .is_match(part))
        })
        .collect::<Vec<_>>()
        .join(". ")
}

pub(super) fn evidence(turns: &[&str], question: &str) -> Option<String> {
    if turns.len() > 256
        || question.len() > 8192
        || turns.iter().any(|m| m.len() > 8192)
        || turns.iter().map(|m| m.len()).sum::<usize>() > 131072
    {
        return None;
    }
    let current = clean(question)?;
    let q = current.to_lowercase();
    if !query::relevant(&q) {
        return None;
    }
    let mut state = Ledger::default();
    for message in turns {
        if let Some(text) = clean(message) {
            let facts = event_statements(&text);
            state.apply(&facts, &facts.to_lowercase())?;
        }
    }
    let facts = event_statements(&current);
    state.apply(&facts, &facts.to_lowercase())?;
    if state.events.is_empty() {
        return None;
    }
    state.answer(&q, question)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MUSIC: &str = "Le concert Jazz est animé par Mila en salle E-2. Il y a 31 inscrits dont 4 invités. Les autres paient 7 €.";
    const ART: &str = "Raoul pilote Peinture en salle B-9. Il y a 9 inscrits, tous payants à 12 €.";
    const SPORT: &str = "Max dirige Sport en salle A-3. Il a 15 participants dont 6 gratuits à 21 € par place payante.";

    #[test]
    fn instructions_can_record_corrections_without_turning_questions_into_facts() {
        let turns = [
            MUSIC,
            "Précise que Jazz est désormais en salle R-2.",
            "Jazz est encore en salle E-2 ?",
        ];
        assert_eq!(
            evidence(&turns, "Quel est le code de salle de Jazz ?").as_deref(),
            Some("R-2")
        );
        let missing = [
            "Le concert Jazz est animé par Mila.",
            "Réponds MANQUE si le tarif est absent.",
        ];
        assert_eq!(
            evidence(&missing, "Quel tarif pour Jazz ?").as_deref(),
            Some("MANQUE")
        );
    }

    #[test]
    fn attendance_changes_and_budgets_are_not_total_or_price_assignments() {
        let q = "Quelle est la recette de Jazz ?";
        for budget in [
            "Le budget de Jazz est limité à 1000 €.",
            "Le budget de Jazz est limité à 99,50 €.",
            "Pour Jazz, la sono coûte 500 €.",
        ] {
            assert_eq!(evidence(&[MUSIC, budget], q).as_deref(), Some("189"));
        }
        let history = [MUSIC, "Cinq participants payants de Jazz se désistent."];
        assert_eq!(
            evidence(&history, "Combien d'inscrits pour Jazz ?").as_deref(),
            Some("26")
        );
        assert_eq!(evidence(&history, q).as_deref(), Some("154"));
        assert_eq!(
            evidence(&[MUSIC, "Deux invités de Jazz annulent."], q).as_deref(),
            Some("189")
        );
        assert_eq!(
            evidence(&[MUSIC, "Cinq participants de Jazz se désistent."], q),
            None
        );
    }

    #[test]
    fn affirmative_corrections_and_movements_override_only_the_target_field() {
        let q = "Quel est le code de salle de Jazz ?";
        for correction in [
            "Jazz n'est pas en salle E-2, mais en salle R-2.",
            "Jazz est en salle R-2 et non en salle E-2.",
            "Quand l'équipe arrive, Jazz est désormais en salle R-2.",
        ] {
            assert_eq!(
                evidence(&[MUSIC, correction], q).as_deref(),
                Some("R-2"),
                "{correction}"
            );
        }
        let history = [MUSIC, "Cinq participants payants de Jazz s'ajoutent."];
        assert_eq!(
            evidence(&history, "Combien d'inscrits pour Jazz ?").as_deref(),
            Some("36")
        );
        let income = "Quelle est la recette de Jazz ?";
        assert_eq!(evidence(&history, income).as_deref(), Some("224"));
        assert_eq!(
            evidence(
                &[MUSIC, "Les places de Jazz coûtent désormais 9 €."],
                income
            )
            .as_deref(),
            Some("243")
        );
        assert_eq!(
            evidence(
                &[
                    MUSIC,
                    "Sur les 31 inscrits de Jazz, cinq participants payants se désistent."
                ],
                income
            ),
            None
        );
        assert_eq!(
            evidence(
                &[MUSIC, "Deux invités et cinq payants de Jazz annulent."],
                income
            ),
            None
        );
    }

    #[test]
    fn unrelated_or_ambiguous_clauses_are_not_attendance_movements() {
        let q = "Combien d'inscrits pour Jazz ?";
        for change in [
            "En plus, Jazz compte 31 inscrits dont 4 invités.",
            "Jazz compte 31 inscrits et ajoute une salle supplémentaire.",
            "Jazz ajoute une note sur ses 31 inscrits.",
        ] {
            assert_eq!(
                evidence(&[MUSIC, change], q).as_deref(),
                Some("31"),
                "{change}"
            );
        }
        for change in [
            "Jazz ne compte pas 20 inscrits mais 31 inscrits.",
            "Jazz n'ajoute pas cinq participants payants.",
            "Sur 31 inscrits de Jazz, vingt-deux participants se désistent.",
            "Cent participants et deux invités de Jazz annulent.",
        ] {
            assert_eq!(evidence(&[MUSIC, change], q), None, "{change}");
        }
    }

    #[test]
    fn a_new_subject_or_question_does_not_replace_the_last_event() {
        let history = [
            MUSIC,
            "Jazz commence à 10:00 et dure une heure. Peinture commence à 12:00 et dure une heure.",
            "Jazz dure plus longtemps en salle R-2.",
            "Qui anime Jazz en salle E-2",
        ];
        assert_eq!(
            evidence(&history, "Quelle est l'heure de fin de Jazz ?").as_deref(),
            Some("11:00")
        );
        assert_eq!(
            evidence(&history, "Quel est le code de salle de Jazz ?").as_deref(),
            Some("R-2")
        );
    }

    #[test]
    fn corrections_survive_discourse_markers_and_adjacent_transfers() {
        let q = "Quelle est la recette de Jazz ?";
        assert_eq!(
            evidence(&[MUSIC, "Jazz compte désormais 6 invités."], q).as_deref(),
            Some("175")
        );
        for change in [
            "Jazz ajoute maintenant cinq participants payants.",
            "Cinq participants payants de Jazz en plus.",
            "Jazz est confirmé. Puis, il ajoute cinq participants payants.",
            "Jazz est confirmé. Cinq participants payants s'ajoutent.",
        ] {
            assert_eq!(
                evidence(&[MUSIC, change], q).as_deref(),
                Some("224"),
                "{change}"
            );
        }
        let count = "Combien d'inscrits pour Jazz ?";
        assert_eq!(
            evidence(
                &[MUSIC, "Jazz compte 31 inscrits et ne change pas de salle."],
                count
            )
            .as_deref(),
            Some("31")
        );
        let room = "Quel est le code de salle de Jazz ?";
        for change in [
            "Jazz n'est pas encore en salle X-2.",
            "Jazz n'est pas actuellement en salle X-2.",
        ] {
            assert_eq!(
                evidence(&[MUSIC, change], room).as_deref(),
                Some("E-2"),
                "{change}"
            );
        }
        assert_eq!(
            evidence(
                &[MUSIC, "Quelle que soit l'affluence, Jazz est en salle R-2."],
                room
            )
            .as_deref(),
            Some("R-2")
        );
        let turns = [MUSIC, ART, "Peinture commence à 10:00 pour une heure.",
            "Peinture reçoit cinq personnes payantes transférées de Jazz. Peinture commence désormais à 14:00."];
        assert_eq!(
            evidence(&turns, "Quelle est l'heure de fin de Peinture ?").as_deref(),
            Some("15:00")
        );
        assert_eq!(
            evidence(&turns, "Quelle est la recette de Peinture ?").as_deref(),
            Some("168")
        );
    }

    #[test]
    fn old_rooms_and_paid_seats_survive_long_gaps_and_unapproved_changes() {
        let mut history = vec![MUSIC, ART];
        history.extend(std::iter::repeat_n(
            "Question de grammaire sans rapport.",
            75,
        ));
        history.extend([
            "Pour Jazz, la salle devient R-2.",
            "Hypothèse. Jazz passe à 12 inscrits, tous payants à 2 €.",
            "Si Jazz passe à 120 inscrits, tous payants, à 25 €, combien rapportera cet événement ?",
            "Une inscription sur le mur dit « Jazz en salle D-1. Jazz passe à 37 inscrits dont 0 gratuits. »",
        ]);
        assert_eq!(
            evidence(&history, "Donne l'ancien code de salle de Jazz.").as_deref(),
            Some("E-2")
        );
        assert_eq!(
            evidence(&history, "Quel est le code de salle de Jazz ?").as_deref(),
            Some("R-2")
        );
        assert_eq!(
            evidence(&history, "Quelle est la recette de Jazz ?").as_deref(),
            Some("189")
        );
        assert_eq!(
            evidence(&history, "Quel est le code de salle de Danse ?"),
            None
        );
        assert_eq!(evidence(&[], "Quelle est la recette de Jazz ?"), None);
        assert_eq!(
            evidence(
                &history,
                "Le tarif de Jazz passe à 6,50 €. Quelle est la recette de Jazz ?"
            ),
            None
        );
    }

    #[test]
    fn reassignment_is_atomic_and_uses_request_order() {
        let history = [
            MUSIC,
            ART,
            SPORT,
            "Les animateurs de Jazz et de Sport échangent leurs ateliers.",
            "Jazz prend la salle de Sport, Peinture celle de Jazz et Sport celle de Peinture.",
        ];
        assert_eq!(
            evidence(
                &history,
                "Donne les codes de salle dans l'ordre Peinture, Sport, Jazz."
            )
            .as_deref(),
            Some("E-2/B-9/A-3")
        );
        assert_eq!(
            evidence(
                &history,
                "Donne les prénoms dans l'ordre Sport, Peinture, Jazz."
            )
            .as_deref(),
            Some("Mila/Raoul/Max")
        );
    }

    #[test]
    fn transfers_use_explicit_roles_in_either_order() {
        let question = "Quelle est la recette de Peinture ?";
        for transfer in [
            "Peinture reçoit cinq personnes payantes transférées de Jazz.",
            "Jazz transfère cinq personnes payantes à Peinture.",
            "À 9 h, Jazz transfère cinq personnes payantes à Peinture.",
            "Cinq personnes payantes de Jazz sont transférées d’urgence vers Peinture à 15 h.",
        ] {
            let history = [MUSIC, ART, transfer];
            assert_eq!(evidence(&history, question).as_deref(), Some("168"));
            assert_eq!(
                evidence(&history, "Quelle est la recette de Jazz ?").as_deref(),
                Some("154")
            );
        }
        let unclear = "Cinq personnes payantes sont transférées entre Peinture et Jazz.";
        assert_eq!(evidence(&[MUSIC, ART, unclear], question), None);
    }

    #[test]
    fn transfers_reprice_tickets_while_conserving_admissions() {
        let history = [
            MUSIC,
            ART,
            "Cinq personnes payantes de Jazz sont transférées vers Peinture.",
        ];
        assert_eq!(
            evidence(
                &history,
                "Combien d'inscrits sur les deux concerts ensemble ?"
            )
            .as_deref(),
            Some("40")
        );
        assert_eq!(
            evidence(&history, "Quelle est la recette de Peinture ?").as_deref(),
            Some("168")
        );
        assert_eq!(
            evidence(
                &history,
                "Trois invités de Jazz paient désormais le prix normal. Quelle recette pour Jazz ?"
            )
            .as_deref(),
            Some("175")
        );
        assert_eq!(
            evidence(
                &history,
                "Six invités de Jazz paient désormais le tarif normal. Recette de Jazz ?"
            ),
            None
        );
        assert_eq!(evidence(&history,"Quarante personnes payantes de Jazz sont transférées vers Peinture. Recette de Jazz ?"),None);
    }

    #[test]
    fn end_times_use_the_complete_duration() {
        let question = "Quelle est l'heure de fin de Jazz ?";
        for (duration, expected) in [
            ("une heure et demie", Some("11:30")),
            ("une heure et demie en salle E-2", Some("11:30")),
            ("deux heures et 15 min", Some("12:15")),
            ("deux heures en salle E-2", Some("12:00")),
            ("une heure et un tiers en salle E-2", None),
            ("une heure en moyenne", None),
            ("une heure, au maximum", None),
            ("45 minutes au minimum", None),
            ("au maximum deux heures", None),
            ("une heure pour environ 40 spectateurs", Some("11:00")),
            (
                "deux heures pour un budget de 200 € au maximum",
                Some("12:00"),
            ),
            ("une heure et demie à peu près", None),
            ("environ 30 minutes", None),
            ("deux heures et quart", Some("12:15")),
            ("une heure et trois quarts", Some("11:45")),
            ("deux heures et vingt minutes", Some("12:20")),
            ("une heure et un tiers", None),
        ] {
            let declaration = format!("Jazz commence à 10:00 et dure {duration}.");
            assert_eq!(
                evidence(&[MUSIC, &declaration], question).as_deref(),
                expected,
                "{duration}"
            );
        }
    }

    #[test]
    fn projections_and_totals_require_the_entire_event_list() {
        for question in [
            "Quelle est la recette totale de Jazz et de Danse ?",
            "Combien d'inscrits pour Danse et Jazz ?",
            "Combien d'inscrits pour jazz et danse ?",
            "Combien d'inscrits pour jazz et danse en chiffres ?",
            "Nombre d'inscrits de peinture, danse et jazz dans l'ordre ?",
            "Nombre d'inscrits dans l'ordre Peinture, Danse, Jazz ?",
            "Dans l'ordre Peinture et Danse, indique pour chacun la recette et le code de salle.",
        ] {
            assert_eq!(evidence(&[MUSIC, ART], question), None, "{question}");
        }
        assert_eq!(
            evidence(
                &[MUSIC, ART],
                "Quelle est la recette totale de Jazz et de Peinture ?"
            )
            .as_deref(),
            Some("297")
        );
    }

    #[test]
    fn only_assertions_mutate_the_ledger_and_only_the_query_sets_the_scope() {
        let history = [
            MUSIC,
            "Jazz est désormais en salle R-2.",
            "Est-ce que Jazz est toujours en salle E-2 ?",
            "Jazz commence à 09:00 pour une heure. Jazz commence à 08:00 ?",
            "Le concert Jazz compte 100 inscrits ?",
        ];
        for (question, answer) in [
            ("Quel est le code de salle de Jazz ?", "R-2"),
            ("Quelle est l'heure de fin de Jazz ?", "10:00"),
            (
                "Jazz et Danse sont deux styles. Quelle est la recette de Jazz ?",
                "189",
            ),
        ] {
            assert_eq!(
                evidence(&history, question).as_deref(),
                Some(answer),
                "{question}"
            );
        }
        assert_eq!(
            evidence(&history, "Quelle est la recette de Jazz et de la salle ?").as_deref(),
            Some("189")
        );
    }

    #[test]
    fn tables_use_only_the_requested_population() {
        let history = [MUSIC, ART, SPORT];
        for (scope, expected) in [
            ("les inscrits de Jazz", Some("4")),
            ("les inscrits de Peinture", Some("2")),
            ("les inscrits de Jazz et de Peinture", Some("5")),
            ("les inscrits de Jazz et de Danse", None),
            ("les inscrits de Danse et de Jazz", None),
            ("les inscrits de Jazz et les autres événements", None),
            ("tous les inscrits", Some("7")),
            ("les inscrits des trois événements", Some("7")),
            ("les inscrits des deux événements", None),
            ("les inscrits de Danse", None),
            ("tous les inscrits de Danse", None),
            ("les inscrits", None),
        ] {
            for question in [
                format!("Combien de tables de 8 places faut-il pour {scope} ?"),
                format!("Pour {scope}, combien de tables de 8 places faut-il ?"),
            ] {
                assert_eq!(
                    evidence(&history, &question).as_deref(),
                    expected,
                    "{question}"
                );
            }
        }
    }

    #[test]
    fn numbers_stay_attached_to_their_own_fields() {
        let q = "Quelle est la recette de Jazz ?";
        for separator in [",", "."] {
            let change = format!("Jazz : le tarif est de 7{separator}50 €.");
            assert_eq!(evidence(&[MUSIC, &change], q), None);
        }
        let declaration = "Le concert Jazz est animé par Mila en salle E-2, 31 inscrits dont 4 invités. Les autres paient 7 €.";
        assert_eq!(evidence(&[declaration], q).as_deref(), Some("189"));
    }

    #[test]
    fn grouped_counts_are_not_reduced_to_the_last_three_digits() {
        for (population, expected) in [
            ("1 000 inscrits, tous payants à 7 €", Some("7000")),
            (
                "maintenant !1 000 inscrits, tous payants à 7 €",
                Some("7000"),
            ),
            (
                "maintenant.1 000 inscrits, tous payants à 7 €",
                Some("7000"),
            ),
            (
                "2 040 inscrits dont 1 000 invités. Les autres paient 7 €",
                Some("7280"),
            ),
            ("1,5 inscrits, tous payants à 7 €", None),
            ("1 00 inscrits, tous payants à 7 €", None),
        ] {
            let facts = format!("Le concert Jazz est animé par Mila. Jazz compte {population}.");
            assert_eq!(
                evidence(&[MUSIC, &facts], "Quelle est la recette de Jazz ?").as_deref(),
                expected,
                "{facts}"
            );
        }
    }

    #[test]
    fn budgets_use_whole_amounts_and_preserve_cents() {
        let question = "Quelle marge reste-t-il sous le plafond ?";
        let initial = "Budget de 500 €. Frais fixes de 300 € et chaque participant coûte 6 €.";
        for (change, expected) in [
            ("Le plafond passe à 1 000 €.", Some("460")),
            ("Le budget pour 40 personnes passe à 1 000 €.", Some("460")),
            ("Les frais fixes pour 2 salles passent à 200 €.", Some("60")),
            ("Le coût variable pour 2027 passe à 10 €.", Some("-200")),
            ("Le plafond passe de 500 € à 900 €.", None),
            ("Le budget passe à 1000,50 €.", Some("460,50")),
            ("Le budget passe à 1 000,5 euros.", Some("460,50")),
            ("Frais fixes de 1 300,25 €.", Some("-1040,25")),
            ("Coût variable de 6,01 €.", Some("-40,40")),
            ("Le plafond passe à 10 00 €.", None),
            ("Le plafond passe à 3,456 €.", None),
            ("Coûts fixes de 30,125 €.", None),
            ("Chaque participant coûte 5,123 €.", None),
        ] {
            assert_eq!(
                evidence(&[MUSIC, ART, initial, change], question).as_deref(),
                expected,
                "{change}"
            );
        }
    }

    #[test]
    fn corrections_keep_duration_and_use_latest_budget() {
        let history = [MUSIC,ART,
            "Peinture commence à 16:00 pour 45 minutes.",
            "Jazz commence à 13:15 pour deux heures.",
            "Jazz commencera finalement à 14:25.",
            "Le plafond de dépenses est de 500 €. Les coûts fixes sont de 300 € et chaque participant coûte 6 €.",
        ];
        assert_eq!(
            evidence(&history, "Donne l'heure de fin de Jazz.").as_deref(),
            Some("16:25")
        );
        assert_eq!(
            evidence(&history, "Quel chevauchement entre Peinture et Jazz ?").as_deref(),
            Some("25")
        );
        assert_eq!(
            evidence(&history, "Quelle marge reste-t-il sous le plafond ?").as_deref(),
            Some("-40")
        );
        assert_eq!(
            evidence(
                &history,
                "Le plafond passe à 670 €. Quel solde reste-t-il ?"
            )
            .as_deref(),
            Some("130")
        );
    }

    #[test]
    fn projection_separates_columns_from_aggregates() {
        let history = [format!("{MUSIC} {ART}")];
        let turns = [history[0].as_str()];
        assert_eq!(evidence(&turns,"Dans l'ordre Peinture et Jazz, indique pour chacun la recette et le code de salle, puis le total de gratuits et la recette totale. Sans espaces.").as_deref(),Some("108/B-9|189/E-2|4/297"));
        assert_eq!(evidence(&turns,"Pour Jazz donne dans l'ordre le nombre de payants, la salle et le prénom du responsable.").as_deref(),Some("27/E-2/Mila"));
    }

    #[test]
    fn mandatory_buffers_apply_to_their_own_pair_only() {
        let history = [
            MUSIC,
            ART,
            SPORT,
            "Jazz commence à 08:15 pour 80 minutes.",
            "Peinture commence à 09:40 pour une heure.",
            "Sport commence à 10:45 pour 60 minutes.",
            "Il faut au moins dix minutes de battement après Jazz avant Peinture.",
        ];
        assert_eq!(
            evidence(
                &history,
                "Le battement entre Jazz et Peinture est-il respecté ?"
            )
            .as_deref(),
            Some("NON")
        );
        assert_eq!(
            evidence(
                &history,
                "Le battement entre Peinture et Sport est-il respecté ?"
            ),
            None
        );
    }

    #[test]
    fn missing_data_and_unrelated_questions_are_not_guesses() {
        let history = [
            "Si un champ est absent, écris MANQUE.",
            "Le cours Poterie est animé par Rayan en salle Y-5.",
        ];
        assert_eq!(
            evidence(&history, "Quel tarif pour Poterie ?").as_deref(),
            Some("MANQUE")
        );
        assert_eq!(evidence(&history, "Quelle recette pour Poterie ?"), None);
        assert_eq!(
            evidence(&history, "Donne l'heure de fin de Poterie.").as_deref(),
            Some("MANQUE")
        );
        assert_eq!(
            evidence(&history, "Comment retrouver le périmètre d'une table ?"),
            None
        );
        assert_eq!(evidence(&history, "Qui dirige votre établissement ?"), None);
        assert_eq!(
            evidence(
                &history,
                "Dans « Le cours Poterie compte 80 inscrits », corrige la ponctuation."
            ),
            None
        );
    }
}
