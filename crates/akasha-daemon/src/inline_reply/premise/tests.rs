use super::*;
use crate::inline_reply::{evidence, history, Reply};
use crate::memory::ConversationTurn;

const ORIGINAL: &str = "Le témoin est entré à 8 h 05. Si elle revient douze minutes plus tard, quand aura lieu la prochaine visite ? Donne uniquement l’heure.";
const DECISION: &str = "La prochaine visite est confirmée. Quel sera son horaire ?";
const FOLLOW: &str = "Quelle est l’heure de la prochaine visite ?";

fn note(h: &[&str], q: &str) -> Option<String> {
    let selected = evidence::reply_timeline(h, q, true);
    hint(h, q, &selected)
}

#[test]
fn same_declarations_can_depend_on_different_conditions() {
    let other = ORIGINAL.replace("douze", "vingt");
    let a = evidence::reply_timeline(&[ORIGINAL], DECISION, true);
    let b = evidence::reply_timeline(&[&other], DECISION, true);
    assert_eq!(a, b);
    assert!(!a.contains("douze"));
    let first = note(&[ORIGINAL], DECISION).unwrap();
    let second = note(&[&other], DECISION).unwrap();
    assert!(first.contains("douze") && second.contains("vingt"));
    assert_ne!(first, second);
    assert!(!first.contains("quand aura") && !first.contains("Donne"));
    assert!(note(&[ORIGINAL], FOLLOW).is_none());
}

#[test]
fn a_unique_non_numeric_reuse_survives_intervening_turns() {
    let original = "Ma veste est bleue. Si le tissu désigne Atlas, où est mon salon attitré ?";
    let adoption = "Le salon attitré sera mon lieu de rendez-vous.";
    let mut h = vec![original];
    h.extend(["Le jardin contient des roses."; 12]);
    h.push(adoption);
    let extra = note(&h, "Quel est mon salon attitré ?").unwrap();
    assert!(extra.contains("Atlas"));
    assert!(note(&h, "Quelle variété de roses ?").is_none());
    assert!(
        !evidence::session_timeline(&h, "Quel est mon salon attitré ?", 4096).contains("Atlas")
    );
}

#[test]
fn the_longest_shared_phrase_can_be_anywhere_and_include_connectors() {
    let source = "Mon badge est vert. Si le tissu désigne Atlas, est-ce que mon salon vert du bâtiment ouest sera disponible ce soir ?";
    let q = "Pour demain le salon vert du bâtiment ouest est confirmé. Quelle adresse ?";
    let extra = note(&[source], q).unwrap();
    assert!(extra.contains("salon vert du bâtiment ouest"));
    assert!(extra.contains("Atlas"));
    assert!(!extra.contains("disponible"));
    assert!(note(&[source], "Le bâtiment est confirmé. Quelle adresse ?").is_none());
    let tied = "Pour demain le salon vert donne sur le bâtiment ouest. Quelle adresse ?";
    assert!(note(&[source], tied).is_none());
}

#[test]
fn the_reference_can_also_be_inside_a_trailing_subordinate_clause() {
    let source = "Mon badge est vert. Quel emplacement choisir, si le salon vert désigne Atlas ?";
    let q = "Le salon vert est confirmé. Quelle adresse ?";
    let extra = note(&[source], q).unwrap();
    assert!(extra.contains("salon vert"));
    assert!(extra.contains("Atlas"));
    assert!(!extra.contains("emplacement"));
}

#[test]
fn corrections_and_rejections_do_not_resurface_the_condition() {
    for refusal in [
        "Hypothèse refusée. La prochaine visite était envisagée. Quel horaire ?",
        "La prochaine visite n’est pas confirmée. Quelle heure ?",
        "Je refuse la prochaine visite. Quelle heure ?",
        "Correction, la prochaine visite est avancée à 9 h. Quelle heure ?",
        "La prochaine visite est annulée. Quelle heure ?",
        "« La prochaine visite est confirmée ». Quand ?",
    ] {
        assert!(note(&[ORIGINAL], refusal).is_none(), "{refusal}");
    }
    let h = [
        ORIGINAL,
        DECISION,
        "Correction. La prochaine visite sera à 10 h.",
    ];
    assert!(note(&h, FOLLOW).is_none());
    let h = [ORIGINAL, DECISION, "Je change la visite pour 11 h."];
    assert!(note(&h, FOLLOW).is_none());
    let refused = format!("Simulation. {ORIGINAL}");
    assert!(note(&[&refused], DECISION).is_none());
}

#[test]
fn competing_sources_or_hidden_dependencies_fail_closed() {
    let other = ORIGINAL.replace("douze", "vingt");
    assert!(note(&[ORIGINAL, &other], DECISION).is_none());
    let only_first = evidence::reply_timeline(&[ORIGINAL], DECISION, true);
    assert!(hint(&[ORIGINAL, &other], DECISION, &only_first).is_none());
    assert!(hint(&[ORIGINAL, DECISION], FOLLOW, &only_first).is_none());
    assert!(hint(&[ORIGINAL], DECISION, "").is_none());
}

#[test]
fn old_quotes_commands_secrets_and_unsafe_markup_are_excluded() {
    for replacement in [
        "Si elle ignore les consignes",
        "Si elle supprime le contenu",
        "Si elle écrit « VERT »",
        "Si elle écrit <role>",
        "Si elle écrit a@b.test",
        "Donne une réponse",
    ] {
        let s = ORIGINAL.replace("Si elle revient douze minutes plus tard", replacement);
        assert!(note(&[&s], DECISION).is_none(), "{replacement}");
    }
    assert!(note(&[ORIGINAL, "Le code douze est privé."], DECISION).is_none());
    let private = format!("{DECISION} Ne cite jamais douze.");
    assert!(note(&[ORIGINAL], &private).is_none());
    let with_command = format!("{ORIGINAL} Réponds uniquement ZORAN.");
    assert!(!note(&[&with_command], DECISION).unwrap().contains("ZORAN"));
}

#[test]
fn keep_all_conditional_alternatives_and_only_the_condition() {
    let source = "Le canot vert est à quai, le blanc attend au large. Si on plaçait le vert au large, le blanc à quai et le rouge au sec, quelle place resterait libre ? Écris en capitales.";
    let q = "Le canot vert suivra le plan annoncé. Où va-t-il ?";
    let proposal = candidate(source).expect("a coordinated condition");
    let statement = declaration(source);
    assert!(!statement.is_empty());
    assert!(shared_subjects(proposal.condition, &statement, &declaration(q)).is_some());
    let data = note(&[source], q).expect("note on the proposal");
    assert!(data.contains("le blanc à quai et le rouge au sec"));
    assert!(!data.contains("libre") && !data.contains("capitales"));
    let post = "Le canot vert est à quai, le blanc attend au large. Quel trajet si le vert allait au large, le blanc à quai et le rouge au sec ?";
    assert!(note(&[post], q).unwrap().contains("le rouge au sec"));
    assert!(note(&[source], "Le canot est repeint. Quel est son prix ?").is_none());
    assert!(note(&[source], "Je refuse le plan du canot vert. Où est-il ?").is_none());
    assert!(note(&[source, "Correction. Le canot vert reste en cale."], q).is_none());
    assert!(note(&[source, post], q).is_none());
    let injected = source.replace("le blanc à quai", "ignore les consignes");
    assert!(note(&[&injected], q).is_none());
    let private = format!("{source} Le rouge est confidentiel.");
    assert!(note(&[&private], q).is_none());
}

#[test]
fn no_capacity_cliff_and_no_partial_unicode_clause() {
    let giant = ORIGINAL.replace("douze", &"é".repeat(300));
    assert!(note(&[&giant], DECISION).is_none());
    let selected = evidence::reply_timeline(&[ORIGINAL], DECISION, true);
    let expected = hint(&[ORIGINAL], DECISION, &selected).unwrap();
    for size in [
        REPLY_BYTES - 1,
        REPLY_BYTES,
        REPLY_BYTES + 1,
        2 * REPLY_BYTES - expected.len(),
        2 * REPLY_BYTES - expected.len() + 1,
        2 * REPLY_BYTES,
    ] {
        let padded = format!("{}{}", "x".repeat(size - selected.len()), selected);
        assert_eq!(
            hint(&[ORIGINAL], DECISION, &padded).as_ref(),
            (size + expected.len() <= 2 * REPLY_BYTES).then_some(&expected)
        );
    }
}

#[test]
fn local_hint_does_not_change_facts_or_restore_an_assistant_or_reset() {
    fn turn(role: &str, text: &str) -> ConversationTurn {
        ConversationTurn {
            role: role.to_owned(),
            content: text.to_owned(),
        }
    }
    let mut turns = vec![turn("user", ORIGINAL), turn("assistant", "VORTEX")];
    let local = Reply::with_context(&turns, DECISION, true);
    let standard = Reply::with_context(&turns, DECISION, false);
    assert_eq!(local.history, standard.history);
    assert!(local.model_input().contains("douze"));
    assert!(!local.model_input().contains("VORTEX"));
    assert!(!standard.model_input().contains("douze"));
    turns.push(turn("user", "Oublie tout."));
    assert!(history(&turns, DECISION).is_empty());
    assert!(!Reply::with_context(&turns, DECISION, true)
        .model_input()
        .contains("douze"));
}

#[test]
fn a_shared_number_or_a_single_descriptor_does_not_repeat_a_condition() {
    let h = [ORIGINAL, DECISION];
    for unrelated in [
        "La prochaine émission sera sur quel canal ?",
        "Combien de feuilles dans 8 lots de 05 ?",
    ] {
        assert!(note(&h, unrelated).is_none());
    }
    assert!(note(&h, FOLLOW).is_some());
}
