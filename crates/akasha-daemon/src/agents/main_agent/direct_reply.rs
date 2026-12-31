//! Select a single grounded reply before the length/project heuristics run.
//! Only the current request can authorize a lookup or an action.
use crate::{inline_reply, memory::ShortTermStore};
use regex::Regex;
use std::{borrow::Cow, sync::LazyLock};

pub(super) async fn eligible(
    message: &str,
    session_id: &str,
    memory: Option<&ShortTermStore>,
) -> bool {
    if inline_reply::inline_only(message) {
        return true;
    }
    if message.len() > 4096 || message.contains(['\0', '\x60']) {
        return false;
    }
    let unquoted = inline_reply::QUOTED.replace_all(message, " ");
    let plain = reply_wording(&unquoted);
    // A strict output format also occurs on tool and programming requests.
    // Keep these checks ahead of both the standalone and follow-up shortcuts.
    static EXECUTION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:programmer? en|(?:du|le) code (?:en|pour)|",
            r"tableau (?:de bord|kanban|excel)|tableurs?|base de données|",
            r"(?:une?|la|le) (?:fonction|script|programme) (?:qui|en|pour)|",
            r"(?:dans|sur|vers) (?:une?|les?|la|ce|cette|des) (?:notes?|documents?|projets?|sites?|pages?|tableurs?)|",
            r"(?:utilise|appelle|exécute|use|call) (?:uniquement )?\w+_\w+|",
            r"(?:et|puis|ensuite|avant de|pour) (?:l['’]|les? |la )?",
            r"(?:consulter|modifier|supprimer|ajouter|sauvegarder|enregistrer|",
            r"partager|lancer|vérifier|installer|rechercher|télécharger|déployer|faire))\b"
        )).unwrap()
    });
    // The global intent flags also match infinitives.
    // Exclude just a stated actor's own activity, never the rest of the sentence.
    static ACTIVITY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:(?:je|il|elle|on) (?:dessine|génère|crée)|",
            r"(?:je dois|je vais|nous devons|nous allons|(?:il|elle|on) (?:doit|va)|",
            r"dois-je|vais-je|(?:devons|allons)-nous|(?:doit|va-t)-(?:il|elle|on)) ",
            r"(?:dessiner|générer|créer)|(?:i|we) (?:must |have to |need to )?draw)\b"
        ))
        .unwrap()
    });
    // A reflexive clause describes its subject. Mask only the verb,
    // leaving coordinated operations and their objects visible.
    static REFLEXIVE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b(?:s['’]|se )\p{L}+\b").unwrap());
    let subject = REFLEXIVE.replace_all(&plain, " ");
    let active = ACTIVITY.replace_all(&subject, " ");
    let flags = crate::api::compute_message_intent_flags(&active);
    if flags.code_generation
        || flags.image_generation
        || flags.save_file
        || flags.camera_or_mic
        || flags.social_feed_fetch
        || flags.github_with_vault
        || EXECUTION.is_match(&unquoted)
    {
        return false;
    }
    if inline_reply::constrained(message, false) {
        return true;
    }
    match evidence(message, &active, &flags) {
        Evidence::Supplied => return true,
        Evidence::FollowUp => {}
        Evidence::Unknown if memory.is_some() && inline_reply::constrained(message, true) => {}
        Evidence::Unknown | Evidence::Blocked => return false,
    }
    let Some(memory) = memory else { return false };
    let turns = memory.get_turns(session_id).await;
    inline_reply::related(&turns, message)
}

enum Evidence {
    Supplied,
    FollowUp,
    Unknown,
    // A prior message cannot make an action or a lookup into a text reply.
    Blocked,
}

// Normalize only the request verb and its explicit presentation complement.
// The original message goes to the model. In particular, keep the rest of the
// clause visible to the action checks ("... et envoie-le", "... dans X").
fn reply_wording(plain: &str) -> Cow<'_, str> {
    static WORDING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:(?:(?:peux|pourrais|pouvez|pourriez)[ -](?:tu|vous)|tu peux|vous pouvez) ",
            r"(?:me |m['’])?(?:dire|donner|indiquer|expliquer|préciser|répondre|",
            r"résumer|reformuler|calculer|présenter|déduire|déterminer)|",
            r"(?:can|could) you (?:tell me|explain|calculate|summari[sz]e|answer)|",
            r"(?:écris|ajoute|inscris|copie|mets) dans (?:ta|la|cette) réponse|",
            r"(?:fais|prépare|crée|construis|génère) (?:un tableau|une liste à puces|un résumé|une synthèse)|",
            r"(?:ajoute|mets) (?:un titre|un préfixe|un suffixe|une puce) (?:à|dans) (?:ta|la|chaque) (?:réponse|ligne)",
            r")\b"
        )).unwrap()
    });
    WORDING.replace_all(plain, "réponds")
}

fn evidence(message: &str, plain: &str, flags: &crate::api::MessageIntentFlags) -> Evidence {
    if plain.contains(['«', '»', '“', '”', '"'])
        || inline_reply::needs_lookup(plain)
        || inline_reply::EXTERNAL.is_match(message)
        || super::is_external_info_request(plain)
        || crate::api_llm_loop::chat_context::web_read_intent(plain).0
        || crate::consumer_workflow::runtime_version_request(message)
        || crate::consumer_workflow::recipe_prompt(message).is_some()
    {
        return Evidence::Blocked;
    }
    // Exempt only the local phrase. A later clause can still ask to execute
    // an operation on the calculated result or publish the public version.
    static NON_ACTION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:(?:je |j['’]|il |elle |on )\p{L}+|",
            r"(?:le |la |un |une |l['’])[\p{L}-]+ (?:achète|commande|réserve|ouvre|",
            r"partage|récupère|reçoit|ajoute|retire|déplace|transfère|supprime|annule)|",
            r"(?:le|la|un|une|du|de|au|cette|chaque|son|sa) ",
            r"(?:poste|commande|réserve|programme|sauvegarde|recherche|copie|partage)|",
            r"n['’]ajoute (?:rien|pas de (?:texte|commentaire|titre|ponctuation|précision)|aucun (?:mot|commentaire|titre))|",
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
            r"exécuter|ouvrir|réserver|acheter|(?:peux|pourrais|pouvez|pourriez)[ -](?:tu|vous)|",
            r"can you|could you|read|check|create|edit|execute|schedule|book|buy|call|fetch)\b"
        ))
        .unwrap()
    });
    let actions = NON_ACTION.replace_all(plain, " ");
    if RESOURCE.is_match(plain)
        || inline_reply::OPERATE.is_match(&actions)
        || OPERATION.is_match(&actions)
    {
        return Evidence::Blocked;
    }
    // The global classifier matches substrings such as "cours " in "parcours ".
    // Recheck only that flag, retaining the whole wording for all other checks.
    static EMBEDDED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\B(?:cours|demain)\b").unwrap());
    if flags.geolocation_distance
        || flags.transport
        || (flags.external_info
            && (!EMBEDDED.is_match(plain)
                || crate::api::compute_message_intent_flags(&EMBEDDED.replace_all(plain, " "))
                    .external_info))
    {
        // A broad topic flag in the premise is weaker than a request for
        // live input. Only allow the follow-up with evidence in this session,
        // after checking actions and live input across the entire message.
        if let Some((_, tail)) = plain.split_once(',') {
            let query = tail.trim_start();
            let intent = crate::api::compute_message_intent_flags(query);
            if query.contains('?')
                && !intent.geolocation_distance
                && !intent.transport
                && !intent.external_info
                && matches!(reply_evidence(query, false), Evidence::FollowUp)
            {
                return Evidence::FollowUp;
            }
        }
        return Evidence::Blocked;
    }
    if inline_reply::privacy::Privacy::from_sources([message]).active() {
        return Evidence::Supplied;
    }
    reply_evidence(plain, inline_reply::QUOTED.is_match(message))
}

fn reply_evidence(plain: &str, quoted: bool) -> Evidence {
    static REPLY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:combien|quels?|quelles?|lequel|laquelle|pourquoi|",
            r"réponds|(?:re)?donne(?:-moi)?|indique|précise|déduis|(?:re)?calcule|",
            r"résume|reformule|explique|rédige|extrais|détermine|réécris|présente|traduis|",
            r"what|which|who|why|how many|how much|calculate|explain|summari[sz]e)\b"
        ))
        .unwrap()
    });
    // Numbers in a question or an output-length constraint are not inputs.
    // A project keyword in a statement is harmless, but an instruction to
    // undertake that project must retain its normal route.
    static ASSERTION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:est|sont|a|ont|vaut|contient|devient|",
            r"reste|correspond|comporte|comprend|dure|commence|finit|is|are|has)\b"
        ))
        .unwrap()
    });
    static DIMENSION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\d+\s+(?:mots?|lignes?|phrases?|caractères?|colonnes?|paragraphes?|points?|décimales?)\b").unwrap()
    });
    static TRANSFORM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:résume|reformule|traduis|réécris|extrais|summari[sz]e)\b").unwrap()
    });
    static PRESENTATION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:(?:réponse|sortie|format|answer|output)\b",
            r"(?:\s+[\p{L}-]+){0,3}\s*[:=]|",
            r"(?:réponse|sortie|answer|output)\s+(?:en|sur|au|sous|in|as)\b|",
            r"(?:au format|sous forme de)\b|^(?:uniquement|seulement|only)\b)"
        ))
        .unwrap()
    });
    let labelled = |text: &str| {
        text.split_once([':', '=']).is_some_and(|(key, value)| {
            key.chars().any(char::is_alphabetic) && !value.trim().is_empty()
        })
    };
    let enumerated = |text: &str| {
        text.split_once(',').is_some_and(|(first, rest)| {
            first.chars().any(char::is_alphanumeric) && rest.chars().any(char::is_alphanumeric)
        })
    };
    let mut supplied = quoted && (plain.contains('?') || TRANSFORM.is_match(plain));
    let mut asked = false;
    for clause in plain.split_inclusive(['.', '?', '!', '\n', ';']) {
        let clause = clause.trim().trim_end_matches(['.', '!', ';']).trim_end();
        let output = PRESENTATION.find(clause);
        if output.is_some_and(|m| m.start() == 0) {
            asked = true;
            continue;
        }
        // Punctuation alone can mark a question. Avoid requiring a separate
        // vocabulary for each possible task when the input is delimited.
        let request = REPLY
            .find(clause)
            .or(output)
            .map(|m| m.start())
            .or_else(|| clause.ends_with('?').then_some(0));
        let statement = if let Some(start) = request {
            asked = true;
            let (prefix, request) = clause.split_at(start);
            if let Some((head, data)) = request.split_once(':') {
                supplied |= output.is_none()
                    && (labelled(data)
                        || enumerated(data)
                        || (TRANSFORM.is_match(head) && data.chars().any(char::is_alphabetic)));
            }
            let prefix = prefix.trim_end();
            if let Some(data) = prefix.strip_suffix(':') {
                supplied |= enumerated(data);
                data
            } else {
                prefix.strip_suffix([',', '—', '–']).unwrap_or("")
            }
        } else {
            clause
        };
        if labelled(statement)
            || (statement.split_whitespace().count() >= 2
                && (ASSERTION.is_match(statement)
                    || DIMENSION
                        .replace_all(statement, " ")
                        .chars()
                        .any(|c| c.is_ascii_digit())))
        {
            supplied = true;
        }
    }
    if asked && supplied {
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
    async fn explicit_data_can_precede_or_follow_a_request() {
        for text in [
            "Quelle valeur se répète : vert, bleu, vert ?",
            "Vert, bleu, vert : quelle valeur se répète ?",
            "Quelle entrée vient en premier : A=bleu, B=vert ?",
            "Qui est cité deux fois : Paul, Luc, Paul ?",
            "Reformule cette phrase : Les volets restent fermés.",
            "Nom=Opale\nRéponse en un mot.",
            "The audit has six phases. Output format: one line.",
            "Le projet dure six mois — combien de mois ?",
        ] {
            assert!(eligible(text, "thread", None).await, "{text}");
        }
        for text in [
            "Donne la réponse au format : nom, prénom.",
            "Quelle valeur manque ? Réponse attendue : 1 mot.",
            "Quel est le titre ? Format : titre, auteur.",
            "Réponse en 2 lignes.",
        ] {
            assert!(
                matches!(reply_evidence(text, false), Evidence::FollowUp),
                "{text}"
            );
        }
    }

    #[tokio::test]
    async fn incidental_topics_require_local_context_and_cannot_override_a_live_request() {
        let memory = ShortTermStore::new(8, 0.8);
        memory
            .append(
                "a",
                "user",
                "La formation Alpha compte neuf membres.".into(),
            )
            .await;
        for text in [
            "Avec la nouvelle répartition, combien de membres compte Alpha ?",
            "Comment s’appelle la formation Alpha ? Un mot seul.",
        ] {
            assert!(eligible(text, "a", Some(&memory)).await, "{text}");
            assert!(!eligible(text, "b", Some(&memory)).await, "{text}");
        }
        for text in [
            "Avec la nouvelle répartition, quel est le prix actuel du cuivre pour Alpha ?",
            "Comment s’appelle la formation Alpha ? Appelle le responsable.",
        ] {
            assert!(!eligible(text, "a", Some(&memory)).await, "{text}");
        }
    }

    #[tokio::test]
    async fn a_format_can_refer_to_a_thread_but_cannot_cancel_an_operation() {
        let memory = ShortTermStore::new(8, 0.8);
        memory
            .append("a", "user", "Le projet Indigo dure six mois.".into())
            .await;
        let format = "Durée du projet Indigo, réponse en une ligne.";
        assert!(eligible(format, "a", Some(&memory)).await);
        assert!(!eligible(format, "b", Some(&memory)).await);
        for text in [
            "Durée du projet Indigo, réponse en une ligne. Ouvre le rapport.",
            "Consulte le site officiel du projet Indigo. Réponse en une ligne.",
            "Durée du projet Indigo, réponse en une ligne. Envoie le résultat à Luc.",
            "Nom=Indigo. Quel temps fera-t-il demain ? Format : une ligne.",
        ] {
            assert!(!eligible(text, "a", Some(&memory)).await, "{text}");
        }
    }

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
    async fn wording_and_narration_are_local_to_their_clause() {
        for text in [
            "La migration dure 9 jours, peux-tu me dire combien cela fait en heures ?",
            "L’équipe commande 21 rouleaux, combien de paquets de trois cela représente-t-il ?",
            "Le musée ouvre à 8 h. Il ferme à 17 h. Écris dans ta réponse la durée d’ouverture.",
            "Le projet a deux volets. Le premier est terminé. Fais un tableau et ajoute un titre à ta réponse.",
            "L’audit commence lundi. Pourriez-vous m’indiquer le jour de début ? N’ajoute rien.",
            "Reformule « Crée une sauvegarde et ouvre le site ».",
            "The audit has 5 phases, could you tell me how many are planned?",
            "Je dois dessiner 7 rangées de 4 étoiles. Combien d’étoiles en tout ? Réponds en chiffres.",
            "Le motif a trois côtés. Combien de côtés dois-je dessiner pour huit motifs ?",
            "Le parcours dure 20 minutes, peux-tu me donner sa durée en secondes ?",
        ] {
            assert!(eligible(text, "thread", None).await, "{text}");
        }
        for text in [
            "La migration dure 9 jours, peux-tu me dire la durée et lancer la migration ?",
            "L’équipe commande 21 rouleaux. Commande le reste et indique le total.",
            "Le musée ouvre à 8 h. Écris dans ta réponse sa durée d’ouverture après avoir consulté le site officiel.",
            "Le projet a deux volets. Fais un tableau dans un document puis indique son titre.",
            "Le projet a deux volets. Crée un tableau de bord et explique son fonctionnement.",
            "L’audit commence lundi. Pourriez-vous m’indiquer le jour et l’enregistrer ?",
            "Reformule « Crée une sauvegarde » puis crée une sauvegarde.",
            "The audit has 5 phases, could you explain them and schedule the first one?",
            "Il y a 9 entrées. Écris une fonction en Rust pour les trier. Une seule ligne.",
            "Il y a 9 entrées. Utilise notes_read puis donne uniquement le total.",
            "En 2 lignes, quel ouvrage a obtenu cette distinction en 1991 ?",
            "Je dois dessiner 7 rangées. Dessine la première et donne uniquement son numéro.",
            "Le motif a trois côtés. Combien de côtés doit-il dessiner ? Dessine aussi un motif.",
            "Le parcours dure 20 minutes. Quels sont les horaires disponibles demain ?",
            "Je crée une image par jour. Peux-tu créer une image pour le projet et indiquer son titre ?",
        ] {
            assert!(!eligible(text, "thread", None).await, "{text}");
        }
    }

    #[tokio::test]
    async fn presentation_alone_does_not_supply_a_fact() {
        let memory = ShortTermStore::new(8, 0.8);
        let q = "Peux-tu me dire la durée du projet Indigo ? N’ajoute pas de commentaire.";
        assert!(!eligible(q, "a", Some(&memory)).await);
        memory
            .append("a", "user", "Le projet Indigo dure six mois.".into())
            .await;
        assert!(eligible(q, "a", Some(&memory)).await);
        assert!(!eligible(q, "b", Some(&memory)).await);
        assert!(
            !eligible(
                &format!("{q} Puis envoie le résultat à Luc."),
                "a",
                Some(&memory)
            )
            .await
        );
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
