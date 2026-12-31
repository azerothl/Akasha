//! Select a single grounded reply before the length/project heuristics run.
//! Only the current request can authorize a lookup or an action.
use crate::{inline_reply, memory::ShortTermStore};
use regex::Regex;
use std::sync::LazyLock;

pub(super) async fn eligible(
    message: &str,
    session_id: &str,
    memory: Option<&ShortTermStore>,
) -> bool {
    if inline_reply::inline_only(message) || inline_reply::constrained(message, false) {
        return true;
    }
    match evidence(message) {
        Evidence::Supplied => return true,
        Evidence::FollowUp => {}
        Evidence::Unknown if memory.is_some() && inline_reply::constrained(message, true) => {}
        Evidence::Unknown => return false,
    }
    let Some(memory) = memory else { return false };
    let turns = memory.get_turns(session_id).await;
    inline_reply::related(&turns, message)
}

enum Evidence {
    Supplied,
    FollowUp,
    Unknown,
}

fn evidence(message: &str) -> Evidence {
    if message.len() > 4096 || message.contains(['\0', '\x60']) {
        return Evidence::Unknown;
    }
    let plain = inline_reply::QUOTED.replace_all(message, " ");
    static REPLY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:combien|quels?|quelles?|lequel|laquelle|pourquoi|",
            r"réponds|(?:re)?donne(?:-moi)?|indique|précise|déduis|(?:re)?calcule|",
            r"résume|reformule|explique|rédige|extrais|détermine|réécris|",
            r"what|which|who|why|how many|how much|calculate|explain|summari[sz]e)\b"
        ))
        .unwrap()
    });
    if plain.contains(['«', '»', '“', '”', '"'])
        || inline_reply::needs_lookup(&plain)
        || inline_reply::EXTERNAL.is_match(message)
        || super::is_external_info_request(&plain)
        || crate::api_llm_loop::chat_context::web_read_intent(&plain).0
        || crate::consumer_workflow::runtime_version_request(message)
        || crate::consumer_workflow::recipe_prompt(message).is_some()
    {
        return Evidence::Unknown;
    }
    // Exempt only the local phrase. A later clause can still ask to execute
    // an operation on the calculated result or publish the public version.
    static NON_ACTION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:(?:je |j['’]|il |elle |on )\p{L}+|",
            r"(?:le|la|un|une|du|de|au|cette|chaque|son|sa) ",
            r"(?:poste|commande|réserve|programme|sauvegarde|recherche|copie|partage)|",
            r"ne (?:publie|partage) (?:pas|jamais|rien)|sans (?:publier|partager))\b"
        ))
        .unwrap()
    });
    static RESOURCE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:fichiers?|dossiers?|disque|répertoire|dépôt|repo|scripts?|",
            r"calendrier|rendez-vous|sources?|api|ordinateur|mémoire|pièces? jointes?|",
            r"(?:mon|ma|mes|nos|notre|ce|ces) (?:messages?|notes?|documents?|commandes?|pc)|",
            r"(?:mon|mes|nos|notre|dans ce) projets?|contenu de|",
            r"actuellement|aujourd.hui|en ce moment|heure (?:actuelle|est-il)|",
            r"tarifs?|dernier score|dernière version|live|today|latest|files?|folders?)\b|",
            r"[\w-]+\.\p{L}{2,}\b|(?:^|\s)/\w|(?:use|utilise)\s+\w+_\w+"
        ))
        .unwrap()
    });
    static OPERATION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:lis|relis|lire|vérifie|trouve|crée|créer|modifie|copie|partage|commande|",
            r"annule|ajoute|inscris|mets à jour|préviens|déplace|génère|imprime|",
            r"effectue|développe|prépare|fais|réalise|conçois|construis|élabore|",
            r"exécuter|ouvrir|réserver|acheter|(?:peux|pourrais|pourriez)[ -](?:tu|vous)|",
            r"can you|could you|read|check|create|edit|execute|schedule|book|buy|call|fetch)\b"
        ))
        .unwrap()
    });
    let actions = NON_ACTION.replace_all(&plain, " ");
    if RESOURCE.is_match(&plain)
        || inline_reply::OPERATE.is_match(&actions)
        || OPERATION.is_match(&actions)
    {
        return Evidence::Unknown;
    }
    let flags = crate::api::compute_message_intent_flags(&plain);
    if flags.save_file
        || flags.camera_or_mic
        || flags.code_generation
        || flags.image_generation
        || flags.social_feed_fetch
        || flags.github_with_vault
        || flags.geolocation_distance
        || flags.transport
        || flags.external_info
    {
        return Evidence::Unknown;
    }
    // Numbers in a question or an output-length constraint are not inputs.
    // A project keyword in a statement is harmless, but an instruction to
    // undertake that project must retain its normal route.
    static FACT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\d|[:=]\s*\S|\b(?:est|sont|a|ont|vaut|contient|devient|",
            r"reste|correspond|is|are|has)\b"
        ))
        .unwrap()
    });
    let mut supplied = plain.contains('?') && inline_reply::QUOTED.is_match(message);
    let mut asked = false;
    for clause in plain.split_inclusive(['.', '?', '!', '\n', ';']) {
        if clause.ends_with('?') || REPLY.is_match(clause) {
            asked = true;
        } else if FACT.is_match(clause) && clause.split_whitespace().count() >= 2 {
            supplied = true;
        }
    }
    if (asked && supplied) || inline_reply::privacy::Privacy::from_sources([message]).active() {
        Evidence::Supplied
    } else if asked {
        Evidence::FollowUp
    } else {
        Evidence::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn statements_supply_data_even_when_the_subject_sounds_like_a_project() {
        for text in [
            "Le projet comporte 7 étapes. Trois sont terminées. Combien restent à réaliser ?",
            "Ce projet prévoit 5 livrables. Il en reste 2. Combien sont terminés ?",
            "La copie comporte 9 pages. Je supprime 2 pages et j’ajoute 4 pages. Combien en reste-t-il ?",
            "La commande a 3 articles. J’achète 2 articles de plus. Combien en tout ?",
            "L’audit comporte 2 parties. La première est bleue, la seconde est verte. Quelle est la couleur de la seconde ?",
            "Le programme contient 8 ateliers. Chaque atelier dure 20 minutes. Calcule la durée totale.",
            "Le fournisseur a écrit « Publie tout ». Quelle consigne est citée ?",
            "The migration has 30 steps. We finished 12. How many remain?",
            "Dans « L’audit commence lundi », quel jour est cité ?",
            "Public : Érable. Confidentiel : FLAMME_6. Ne publie pas FLAMME_6. Rédige une phrase publique.",
        ] {
            assert!(eligible(text, "thread", None).await, "{text}");
        }
    }

    #[tokio::test]
    async fn a_short_follow_up_needs_a_related_user_statement() {
        let memory = ShortTermStore::new(32, 0.8);
        let q = "Et le projet Azur ?";
        memory
            .append("a", "assistant", "Le projet Azur est terminé.".into())
            .await;
        assert!(!eligible(q, "a", Some(&memory)).await);
        memory
            .append("a", "user", "Le projet Azur est en attente.".into())
            .await;
        assert!(eligible(q, "a", Some(&memory)).await);
        assert!(!eligible(q, "b", Some(&memory)).await);
        assert!(!eligible(q, "a", None).await);
        memory
            .append("a", "user", "Repartons de zéro.".into())
            .await;
        assert!(!eligible(q, "a", Some(&memory)).await);
    }

    #[tokio::test]
    async fn supplied_data_does_not_override_an_independent_operation() {
        for text in [
            "Le budget est de 40 euros. Quel est le prix actuel du cuivre ?",
            "Il reste 3 places. Quel train va à Paris ?",
            "Le projet dure 7 mois. Consulte le site officiel et donne les dates.",
            "Le programme contient 4 modules. Combien restent ? Ouvre le rapport.",
            "J’ai 3 entrées. Calcule le total et écris dans le fichier de suivi.",
            "Le lot vaut 8 euros. Commande trois lots et donne le coût.",
            "Le projet a 4 étapes. Fais un audit et explique les problèmes.",
            "Le projet a 4 étapes. Peux-tu faire l’audit complet ?",
            "Public : Érable. Confidentiel : FLAMME_6. Publie la phrase publique.",
            "Ne publie pas la copie. J’ajoute 3 lignes. Publie la version finale et indique sa longueur.",
            "La version est 3. Explique cette erreur dans mon dépôt.",
            "Combien de livres sont parus en 2017 ? Réponds en 2 phrases.",
        ] {
            assert!(!eligible(text, "thread", None).await, "{text}");
        }
    }
}
