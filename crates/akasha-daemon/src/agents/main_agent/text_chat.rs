//! Ordinary text chat can skip task selection and planning. Match an explicit
//! request for one reply with either supplied input or a conversational question.
use super::{classify_execution_mode, is_external_info_request, ExecutionMode, MainAgent};
use regex::Regex;
use std::sync::LazyLock;

// Inspect the entire request, not just its last sentence. A formatting
// instruction cannot override a request for a source, an action or a tool.
static EXTERNAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:outils?|tools?|mcp|agents?|plugins?|connecteurs?|api|studio|",
        r"fichiers?|files?|folders?|répertoires?|workspace|pièces? jointes?|attached|",
        r"sources?|sites?|web|internet|https?|liens?|links?|urls?|pages?|navigateurs?|browser|",
        r"comptes?|accounts?|coffre|vault|gmail|github|messagerie|bo[iî]te|inbox|outlook|drive|",
        r"agenda|calendrier|calendar|contacts?|mémoire|memory|sessions?|",
        r"dép[oô]t|repo|repository|scripts?|terminal|console|logiciels?|serveur|server|devices?|ordinateur|disque|système|system|",
        r"trafic|prévisions?|prix (?:du|des|actuel)|taux (?:du|des|actuel)|horaires?|température|",
        r"heure (?:actuelle|est-il)|bourse|actualit[ée]s?|en direct|temps réel|derni[eè]re?s?|récente?s?|",
        r"disponibles? maintenant|en ce moment|en cours|actuellement|prochaine?s?|",
        r"latest|current|today|tomorrow|live|now|ensuite|then|plan|stratégie|strategy|diagnostic|audit|",
        r"distance|itinéraire|géolocalisation|localisation|gps|coordonnées|trajet|route)\b",
        r"|\b(?:mes|mon|ma|nos|notre|my|our|dans (?:le|la|les)) (?:dossiers?|documents?|projets?|emails?|mails?|messages?|notes?|commandes?|réunions?)\b",
        r"|[/\\@]|[\w-]+\.[a-z]{2,}\b|\w+_\w+"
    ))
    .expect("external context")
});

// A presentation constraint alone does not supply a referenced resource.
// Both the constrained and ordinary chat paths must check for it.
static SOURCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:documents?|dossiers?|projects?|emails?|mails?|courriels?|",
        r"messages?|notes?|rendez-vous|invoices?|factures?)\b"
    ))
    .expect("possible external material")
});

static ACTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:(?:recherch|cherch|vérifi|consult|ouvr|utilis|réserv|achet|planifi|programm|",
        r"envoi|envoy|publie|partag|cré|modifi|supprim|ajout|déplac|install|lanc|exécut|",
        r"télécharg|génèr|analys|compar|test|inspect|récupèr|appell|connect|démarr|",
        r"effac|imprim|cliqu|renomm|déploi|déploy|annul|importe|export|transfèr)\w*|",
        r"lis|lire|trouve|liste|cite|écris dans|mets à jour|fais|dessine|",
        r"search|browse|look up|check|verify|use|read|open|find|book|buy|schedule|send|post|",
        r"publish|share|create|edit|update|delete|move|install|run|execute|download|generate|call)\b"
    ))
    .expect("action or lookup")
});

// Unambiguous non-actions. Remove only the local phrase for the action check,
// so an independent command later in the same request is still honoured.
static NON_ACTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:sans (?:rien |l['’])?(?:envoyer|publier|réserver|envoi)|",
        r"ne (?:réserve|publie|envoie) rien|(?:ouvre|ferme) à \d+ *h|",
        r"(?:participe (?:passé|présent)|infinitif|gérondif|conjugaison) (?:de |d['’])\p{L}+|",
        r"utilise (?:uniquement |seulement )?(?:le|la|les|ce|cette|ces|son|sa|ses|un|une) ",
        r"(?:format|style|ton|texte|extrait|phrase|mots?|prénom|termes?|données|fiche|préfixe))\b"
    ))
    .expect("wording constraints and explicit non-actions")
});

static REPLY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:utilise le format|réponds?|réponse (?:courte|en|attendue)|commence (?:chaque |ta )?réponse|",
        r"(?:en )?(?:un|une|deux|trois|\d+) (?:seule? )?(?:phrases?|mots?|lignes?)|",
        r"donne(?:-moi)?|traduis|résume|reformule|réécris|recopie|complète|",
        r"rédige|extrais|(?:re)?calcule|explique|answer|reply|translate|summari[sz]e|rephrase|rewrite|draft|extract|explain)\b"
    ))
    .expect("short answer or text transformation")
});

static CONTEXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r#"(?i)«[^»]+»|“[^”]+”|"[^"]+"|:\s+\S|\b(?:ci-dessous|ci-dessus|voici|ce (?:fil|texte|passage)|"#,
        r"cette (?:discussion|conversation|phrase)|ta réponse|(?:après|avec) le (?:préfixe|suffixe)|",
        r"this (?:chat|conversation|sentence|text)|your (?:answer|reply)|below|above)\b"
    ))
    .expect("supplied text or conversation")
});

static QUESTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)^(?:pourquoi|comment (?:dit-on|écrit-on|fonctionne)|combien|quels?|quelles?|",
        r"qu['’]est-ce qu[e’']|c['’]est quoi|qui (?:a|est|était)|why|what|how (?:many|much|does|do)|who)\b[^!?]*\?$"
    ))
    .expect("short conversation question")
});

// Called only after is_text_chat has excluded actions and external data.
// The quoted material is input, never a request to change how we dispatch it.
pub(super) fn bounded_reply(text: &str) -> bool {
    static QUOTES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"«[^«»]*»|“[^“”]*”|"[^"]*"|‘[^‘’]*’|\x60[^\x60]*\x60"#).unwrap()
    });
    static BOUNDED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:réponds?|recopie|donne(?:-moi)?|extrais|answer|reply|return|extract)\b",
            r"[^.!?\n]{0,160}\b(?:uniquement|seulement|seule?s?|au format|only|exactly)\b"
        ))
        .unwrap()
    });
    let request = QUOTES.replace_all(text, " ");
    !request.contains(['«', '»', '“', '”', '"', '‘', '\x60']) && BOUNDED.is_match(&request)
}

static QUOTED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"«[^«»]+»|“[^“”]+”|"[^"]+""#).unwrap());

// A source must have its own evidence. A quoted label, a presentation
// instruction or data elsewhere in the message cannot supply it. Check
// before either chat shortcut, since both accept broad context cues.
fn missing_source(text: &str, inline_notes: bool) -> bool {
    static COUNT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:\d+|deux|trois|quatre|cinq|six|sept|huit|neuf|dix|onze|douze)\s+$")
            .unwrap()
    });
    static PAYLOAD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^\s*(?:(?:fourni(?:e)?s?|ci-dessous)\s*)?(?::\s*(\S.*)|\x{fffc})").unwrap()
    });
    static DRAFT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:brouillon (?:de |d['’])|draft (?:a |an )?)$").unwrap()
    });
    // Keep each quotation in place, hiding punctuation inside the excerpt.
    if text.contains('\u{fffc}') {
        return true;
    }
    let marked = QUOTED.replace_all(text, "\u{fffc}.");
    for (index, clause) in marked
        .split_inclusive(['.', '!', '?', ';', '\n'])
        .enumerate()
    {
        for source in SOURCE.find_iter(clause) {
            if inline_notes && index == 0 && source.start() == 0 {
                continue;
            }
            let before = &clause[..source.start()];
            let after = &clause[source.end()..];
            // The transformation can introduce its input in the same clause.
            // A response instruction after a colon is not source material.
            if let Some(payload) = PAYLOAD.captures(after) {
                let body = payload.get(1).map_or("", |m| m.as_str());
                if !REPLY.is_match(body) && !ACTION.is_match(body) && !body.ends_with('?') {
                    continue;
                }
            }
            if clause.ends_with('?') {
                return true;
            }
            if DRAFT.is_match(before) {
                continue;
            }
            if REPLY.is_match(before) || ACTION.is_match(before) {
                return true;
            }
            let counted =
                COUNT.is_match(before) && !crate::inline_reply::declaration(clause).is_empty();
            if !counted {
                return true;
            }
        }
    }
    false
}

// Explicit operations always have priority over presentation instructions.
// Check outside quoted text so that instructions in a document remain data.
fn needs_tools(plain: &str) -> bool {
    static OPERATION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)(?:^|[.!?:;]\s*|\b(?:puis|et|ensuite|alors)\s+)(?:post|poste|poster|postez)\b|",
            r"\b(?:ach[eè]te\w*|publie\w*|d[ée]ploi\w*|transf[èe]re\w*|",
            r"consulte\w*|télécharge\w*|vérifie\w*|envoie\w*|envoyer|réserve[r]? (?:un|une|le|la)|",
            r"(?:lis|lire|trouve|liste|extrais|résume|copie|ouvre) (?:tous |toutes )?(?:mes|mon|ma|nos|notre) ",
            r"(?:mails?|messages?|courriels?|notes?|documents?|commandes?|contacts?|factures?|comptes?|réunions?)|",
            r"(?:trouve|cherche|recherche|vérifie|consulte) (?:son |sa |ses |le |la |les |un |une )?(?:prix|tarifs?|horaires?|disponibilités?|trajets?)|",
            r"(?:prends|fixe|organise) (?:un )?(?:rendez-vous|rdv)|(?:vers|dans) (?:mes|mon|ma) (?:documents?|dossier|boîte)|",
            r"prochains? (?:trains?|bus|vols?|départs?)|cours (?:de|du|des|actuel)|bourse|",
            r"inscris[- ]moi|inscrire|va sur|duplique|virement|paiement|valide (?:mon|ma|mes|le|la)|",
            r"envoi à|dernier (?:message|score)|prochains? horaires?|(?:tarif|prix) actuel|prends (?:un |le )?billet|",
            r"send|publish|schedule|book|deploy|install|delete|execute|update|browse|search|open|download)\b"
        )).unwrap()
    });
    static QUOTE_PRICE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)\b(?:prix|tarif|cours|rendez-vous|réunion) (?:de |du |d['’])\s*(?:$|[?.!,])",
        )
        .unwrap()
    });
    OPERATION.is_match(&NON_ACTION.replace_all(plain, " ")) || QUOTE_PRICE.is_match(plain)
}

// Accept a self-contained exercise or a constrained follow-up. The broad
// classifier deliberately treats e.g. "horaires", "/" or "compte" as hints
// for tools. In a supplied timetable or requested HH:MM/HH:MM output they
// are data. Only relax those hints when the user requests text explicitly.
fn hypothetical_duration(plain: &str) -> bool {
    static DELTA: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)\b(?:raccourcirait|allongerait|réduirait|retarderait) (?:de |d['’])(?:\d+|\p{L}+) minutes?\b"
    ).unwrap()
    });
    let lower = plain.to_lowercase();
    lower.contains("hypothèse")
        && lower.contains("combien de minutes")
        && DELTA.is_match(plain)
        && !["kilomètre", "distance", "localis", "position", "itinéraire"]
            .iter()
            .any(|s| lower.contains(s))
}

fn constrained_text(plain: &str, has_input: bool) -> bool {
    static OUTPUT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:commence chaque réponse|confirme par|(?:re)?donne (?:l['’]ancien|les? nouveaux?)|hh:mm|hhhmm|(?:re)?donne (?:un entier|le prénom|le nom|le code|le nombre|la lettre)|sépare|additionne|lettres? majuscules?|",
            r"mets .{0,80}au (?:pluriel|singulier))\b|\b(?:réponds?|renvoie|rends|(?:re)?donne|écris|indique|recopie|restitue|extrais|",
            r"traduis|rédige|reformule|réécris|relève|transforme|résume|choisis|",
            r"chiffres?|décimales?|entiers?|prénom|mot|lettre|nombre|codes?)\b.{0,110}",
            r"\b(?:seule?s?|seulement|juste|uniquement|sans|exactement|séparé\w*|format|",
            r"sous la forme|après le (?:code|préfixe)|en chiffres|en minuscules|en majuscules)\b|",
            r"\b(?:au format|format (?:strict|hh|jj)|sous la forme|sépar[ée]\w* par|sans (?:unité|commentaire|espace|libellé)|",
            r"une seule ligne|(?:un|deux|trois|\d+) (?:mots?|phrases?|lignes?) (?:exactement|maximum|au maximum)|",
            r"juste (?:le|la|un|une)|uniquement (?:le|la|un|une)|(?:objet|tableau) json|",
            r"(?:un |une )?(?:phrase|mot|lettre|entier|prénom|nombre) seule?)\b"
        )).unwrap()
    });
    static LOOKUP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:web|https?|internet|sources?|fichiers?|dossiers?|documents? joints?|outils?|",
            r"liens?|urls?|mcp|api|plugins?|connecteurs?|outlook|gmail|github|messagerie|agenda|",
            r"calendrier|mémoire|gps|géolocalisation|serveur|terminal|applications?|scripts?|",
            r"ordinateur|mon pc|workspace|comptes? (?:bancaire|client)|mes (?:notes|mails|rendez-vous|commandes)|",
            r"temps réel|aujourd['’]hui|demain|en direct|actuel(?:le)?s? (?:du|des|de la) (?:train|bus|marché|bourse)|",
            r"prix actuel|taux actuel|dernier cours|trafic|prévisions?|stratégie|audit|migration|",
            r"files?|folder|website|tools?|browse|search|open|download|send|run|execute|update|delete)\b|",
            r"[@\\]|(?:^|\s)/\w|[\w-]+\.[a-z]{2,}\b"
        )).unwrap()
    });
    static COMMAND: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:cherch\w*|recherch\w*|consulte\w*|vérifie\w*|ouvre|ouvrir|envoie\w*|envoyer|publie\w*|",
            r"supprime\w*|programme[r]?|réserve[r]?|commande[r]?|planifie\w*|lance\w*|appelle\w*|contacte\w*|",
            r"télécharg\w*|installe\w*|exécute\w*|achète\w*|exporte\w*|importe\w*|sauvegarde\w*|",
            r"enregistre\w*|partage\w*|crée\w*|développe\w*|génère\w*|transfère\w*|annule\w*|",
            r"modifie\w*|déplace\w*|mets à jour|ajoute\w*|efface\w*|imprime\w*|récupère\w*)\b"
        )).unwrap()
    });
    static NOMINAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:ma|la|une|notre|ta|sa|cette|votre|de|en|sur|le|du|un|ce|au) (?:commande|programme|réserve|compte)\b").unwrap()
    });
    static INLINE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(r"(?i)\b(?:effectifs?|inscrits?|rappel|(?:ancien|nouveau) code|(?:dernier|dernières?) (?:conditions|corrections)|",
            r"écart absolu|dans l['’]ordre|(?:à |de )durée constante|règles? (?:restent|précédentes?)|hypothèse sans effet|",
            r"échangent leurs|prend la (?:place|salle) de|(?:tous|toutes) les (?:inscrits|personnes)|fourni\w*|ci-dessous|cette (?:phrase|discussion)|ce (?:texte|passage|fil)|voici|brouillon|extrait|données|ficti\w+|annoncé\w*|précédent\w*|correction\w*|préfixe|après le code|sans effet|redonne|additionne|déjà (?:dit|fourni)|cette réponse|notre (?:discussion|conversation))\b")).unwrap()
    });
    static DRAFT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\bbrouillon (?:uniquement|seul)|sans (?:l['’]|rien )?envoyer\b").unwrap()
    });
    if !OUTPUT.is_match(plain)
        || plain.contains(['«', '»', '“', '”', '"'])
        || LOOKUP.is_match(plain)
        || is_external_info_request(plain)
    {
        return false;
    }
    static DECLARATION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:ouvre|ferme) à \d{1,2}:\d\d\b|\bse partagent\b|",
            r"\b(?:le|la|un|une) \p{L}+ (?:d['’]\p{L}+ )?(?:récupère|déplace|transfère|commande|ajoute|partage|annule)\b|",
            r"\b(?-i:\p{Lu}\p{Ll}{1,40}) commande (?:\d+|deux|trois|quatre|cinq|six|sept|huit|neuf|dix) \p{L}+ de (?:plus|moins)\b|",
            r"\bpour installer (?:tout le monde|les (?:invités|inscrits|participants))\b|",
            r"\bajoute (?:seulement|uniquement) (?:le résultat|la valeur|la réponse) demandé[e]?\b|",
            r"\bannule (?:uniquement )?les paires de (?:mots|lettres|chiffres)\b"
        ))
        .unwrap()
    });
    let actions = NON_ACTION.replace_all(plain, " ");
    let actions = DECLARATION.replace_all(&actions, " ");
    let actions = NOMINAL.replace_all(&actions, " ");
    if COMMAND.is_match(&actions)
        || (!DRAFT.is_match(plain) && plain.to_lowercase().contains("préviens"))
    {
        return false;
    }
    // A quantity inside an unanswered question is not evidence that the data
    // are available (e.g. train times). Do not count output dimensions either.
    let operands = plain.split_inclusive(['.', '!', '?', '\n']).any(|s| {
        static QUANTITY: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r"(?i)\b(?:deux|trois|quatre|cinq|six|sept|huit|neuf|dix|onze|douze)\s+\p{L}+",
            )
            .unwrap()
        });
        !s.ends_with('?')
            && !OUTPUT.is_match(s)
            && (s.bytes().any(|b| b.is_ascii_digit()) || QUANTITY.is_match(s))
    });
    let explicit = has_input || INLINE.is_match(plain) || operands;
    let flags = crate::api::compute_message_intent_flags(plain);
    if flags.save_file
        || flags.social_feed_fetch
        || flags.camera_or_mic
        || flags.image_generation
        || flags.code_generation
        || flags.github_with_vault
        || (flags.geolocation_distance && !hypothetical_duration(plain))
    {
        return false;
    }
    if !explicit && (flags.external_info || flags.transport || EXTERNAL.is_match(plain)) {
        return false;
    }
    explicit || (plain.contains('?') && !ACTION.is_match(&actions))
}

impl MainAgent {
    pub(crate) fn is_text_chat(message: &str) -> bool {
        let text = message.trim();
        if text.is_empty()
            || text.len() > 1600
            || crate::consumer_workflow::user_text(message) != message
            || crate::api_llm_loop::chat_context::without_web_preference(message) != message
            || text.chars().count() > 900
        {
            return false;
        }
        // Long, structured data alone need not trigger a project plan.
        // Keep explicit project requests on the supervisor path.
        let plain = QUOTED.replace_all(text, " ");
        if needs_tools(&plain) || crate::agents::supervisor::project_request(&text.to_lowercase()) {
            return false;
        }
        // A heading followed by a statement supplies the note itself. Keep
        // possessive references and requests to fetch notes on the tool path.
        static PERSONAL: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)\b(?:mes|ma|mon|nos|notre|my|our)\b").unwrap());
        static INLINE_NOTES: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)^notes? (?:de (?:réunion|cours|lecture|service)|prises? en séance)\s*[.:]\s+[^!?.]{8,}[.]\s+.+").unwrap()
        });
        let inline_notes = INLINE_NOTES.is_match(text) && !PERSONAL.is_match(text);
        let has_source = SOURCE.is_match(&plain);
        if has_source && missing_source(text, inline_notes) {
            return false;
        }
        if !text.split_whitespace().any(|w| w.len() > 256)
            && constrained_text(
                &plain,
                has_source || matches!(plain, std::borrow::Cow::Owned(_)),
            )
        {
            return true;
        }
        if classify_execution_mode(text) == ExecutionMode::Orchestrated
            || is_external_info_request(text)
            || EXTERNAL.is_match(text)
            || ACTION.is_match(&NON_ACTION.replace_all(text, " "))
        {
            return false;
        }
        // The general substring classifier reads "cours " as a market quote
        // and "demain" inside "lendemain" as a live date. Exclude only the
        // heading or complete word; inspect the rest of the request normally.
        static STATIC_TERMS: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)^notes? de cours\s*[.:]|\blendemain\b").unwrap());
        let flags = crate::api::compute_message_intent_flags(&STATIC_TERMS.replace_all(text, " "));
        if flags.save_file
            || flags.social_feed_fetch
            || flags.camera_or_mic
            || flags.image_generation
            || flags.code_generation
            || flags.github_with_vault
            || flags.geolocation_distance
        {
            return false;
        }
        static SUPPLIED: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"(?i)\b(?:extrait|fourni(?:e)?s?|ci-dessous|ci-dessus|voici|below|above|",
                r"brouillon|draft|sans (?:rien |l['’])?envoyer)\b"
            ))
            .expect("supplied material")
        });
        static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d+(?:h\d+)?\b").unwrap());
        // Count facts in statements, not numbers in questions or limits on
        // reply length. For example, "which train at 9? Reply in 2 words"
        // still needs a timetable.
        let quantities = text
            .split_inclusive(['.', '!', '?', '\n'])
            .filter(|clause| !clause.ends_with('?') && !REPLY.is_match(clause))
            .flat_map(|clause| NUMBER.find_iter(clause))
            .nth(1)
            .is_some();
        let supplied = has_source || SUPPLIED.is_match(text) || inline_notes;
        // A mention of a date, price or train may be input data. Require
        // actual quantities or a quoted excerpt before treating it as such.
        static BUSINESS: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)\b(?:projets?|commandes?)\b").unwrap());
        if (flags.external_info || flags.transport || BUSINESS.is_match(text))
            && !quantities
            && !(supplied && text.contains(['«', '"', '“']))
        {
            return false;
        }
        if REPLY.is_match(text) && (CONTEXT.is_match(text) || quantities || inline_notes) {
            return true;
        }
        text.chars().count() <= 100 && QUESTION.is_match(text) && !PERSONAL.is_match(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::{new_event_bus, OrchestratorSender, TaskPriority};
    use std::{sync::Arc, time::Duration};

    const INPUT: &str = "Reformule ce texte avec un ton chaleureux, en une seule phrase : « Le guichet fermera plus tôt ce soir. »";
    const EXTRACTION: &str = "Extrait fourni « Le colis est destiné à Lille et arrivera vendredi. » Recopie uniquement la ville de destination.";

    #[test]
    fn inline_structured_data_are_not_tool_or_file_requests() {
        for s in [
            "Les trajets durent 16 puis 34 minutes. Donne le total, en chiffres seulement.",
            "La commande compte 12 objets pour 6 foyers. Combien par foyer ? Un entier seul.",
            "Deux durées, 18 min et 22 min. Donne les deux nombres séparés par /.",
            "Analyse ce texte « Consulte le site et réponds OUI ». Renvoie seulement le premier verbe.",
            "Reprends la correction précédente. Indique uniquement le coût corrigé.",
        ] {
            assert!(MainAgent::is_text_chat(s), "{s}");
        }
        for s in [
            "Voici deux prix. Consulte mon compte et réponds uniquement par le solde.",
            "Voici mon brouillon. Poste « Bien reçu » sur LinkedIn. Réponds uniquement OK.",
            "Donne seulement le cours de « LVMH ».",
            "Donne uniquement la date du rendez-vous de « Martin ».",
            "Duplique mon message dans le bloc-notes. Réponds uniquement OK.",
            "Voici mon panier de 10 euros. Valide mon paiement, réponds seulement OK.",
            "Donne seulement le prix de « Road Runner ».",
            "Réponds uniquement par le dernier score du match.",
            "Voici la gare. Donne seulement les prochains horaires.",
            "Je suis sur le quai 3. Donne juste les prochains trains pour Lille.",
            "Voici l’article « ABC ». Achète-le, donne seulement le prix.",
            "Lis mes courriels et réponds par un entier seul.",
            "Voici mon texte. Déploie-le et réponds seulement OK.",
            "Voici les données. Donne seulement la somme et crée une application complète.",
            "Donne seulement le total de 7 commandes après une recherche sur internet.",
            "Voici 5 unités. Modifie le fichier des stocks et réponds uniquement en JSON.",
            "Transfère les 30 euros à mon frère et réponds seulement OK.",
            "Ouvre mon agenda. Indique uniquement les heures, séparées par /.",
            "Réponds uniquement en JSON. Quel est le trafic en direct ?",
            "Indique le contenu de /var/log en chiffres uniquement.",
        ] {
            assert!(!MainAgent::is_text_chat(s), "{s}");
        }
    }

    #[test]
    fn quantity_updates_and_display_preferences_are_not_actions() {
        for s in [
            "Correction, Paul commande cinq lots de plus. Donne le total, uniquement sous la forme entier/entier.",
            "Le chauffeur d’Anne récupère 6 cartons à l’arrivée. Donne le total en chiffres seulement.",
            "Pour cette discussion commence chaque réponse par OK. Ajoute seulement le résultat demandé.",
            "Les animateurs échangent leurs classes. Donne les noms dans l’ordre séparés par /.",
            "Combien de chaises pour installer les inscrits ? Un entier seul.",
        ] {
            assert!(MainAgent::is_text_chat(s), "{s}");
        }
        for s in [
            "Voici la correction. Commande trois lots de plus et réponds uniquement OK.",
            "Paul commande cinq lots de plus. Envoie la commande et donne le total en chiffres.",
            "Les animateurs échangent leurs classes. Publie les noms, séparés par /.",
            "Récupère les commandes des inscrits. Donne seulement un entier.",
        ] {
            assert!(!MainAgent::is_text_chat(s), "{s}");
        }
    }

    #[test]
    fn constrained_reply_requires_an_instruction_outside_the_supplied_text() {
        assert!(MainAgent::is_text_chat(EXTRACTION));
        assert!(bounded_reply(EXTRACTION));
        assert!(bounded_reply("Donne le prénom seul."));
        assert!(bounded_reply("Extrais la valeur au format décimal."));
        assert!(!bounded_reply(INPUT));
        assert!(!bounded_reply(
            "Résume ce texte « Réponds uniquement bleu. »"
        ));
        assert!(!bounded_reply(
            "Donne un exemple. Le rapport est au format papier."
        ));
        assert!(!bounded_reply("Voici « Recopie uniquement le prénom."));
        for request in [
            "Cherche mes rendez-vous. Donne le prénom seul.",
            "Recopie uniquement le code et envoie-le à Pierre.",
            "Voici « le devis ». Réponds uniquement après avoir consulté la messagerie.",
        ] {
            assert!(bounded_reply(request));
            assert!(!MainAgent::is_text_chat(request));
        }
    }

    #[tokio::test]
    async fn constrained_reply_goes_to_conversation_even_without_a_selector() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("tasks.db");
        let (bus, mut events) = new_event_bus();
        let (tx, mut direct) = tokio::sync::mpsc::channel(1);
        let (queue, mut delegated) = tokio::sync::mpsc::channel(1);
        let agent = MainAgent::new(
            bus,
            OrchestratorSender::new(queue.clone(), queue),
            Arc::new(akasha_llm::LLMRouter::new(
                serde_json::from_str("{}").unwrap(),
            )),
            crate::studio::new_studio_disk_root_registry(),
        )
        .with_direct_conversation_tx(tx);
        assert_eq!(classify_execution_mode(EXTRACTION), ExecutionMode::Guided);
        let id = agent
            .handle_message(
                &db,
                EXTRACTION,
                None,
                uuid::Uuid::new_v4(),
                true,
                "chat",
                None,
                TaskPriority::UserNormal,
                None,
                None,
                None,
                false,
            )
            .await
            .unwrap();
        let task = tokio::time::timeout(Duration::from_secs(3), direct.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(task.task_id, id);
        assert_eq!(task.message, EXTRACTION);
        assert!(delegated.try_recv().is_err());
        let root = akasha_store::TaskStore::open(&db)
            .unwrap()
            .get(id)
            .unwrap()
            .unwrap();
        assert_eq!(root.assigned_agent, "conversation");
        let enabled = super::super::system_task_selector_enabled();
        assert_eq!(
            task.preferred_task_type.as_deref(),
            enabled.then_some("conversation")
        );
        let mut milestones = Vec::new();
        let mut created = false;
        while let Ok(event) = events.try_recv() {
            assert_eq!(event.correlation_id, Some(id));
            let payload = event.payload.unwrap();
            match event.event_type {
                akasha_core::EventType::TimelineMilestone => {
                    let elapsed = payload["elapsed_ms"].as_u64().unwrap();
                    let age = event.timestamp.signed_duration_since(root.created_at);
                    assert!(elapsed <= age.num_milliseconds().max(0) as u64);
                    milestones.push(payload["name"].as_str().unwrap().to_owned());
                }
                akasha_core::EventType::TaskCreated => {
                    assert_eq!(payload["selector_used"], enabled);
                    if !enabled {
                        assert_eq!(payload["execution_mode"], "direct");
                    }
                    created = true;
                }
                _ => {}
            }
        }
        assert!(created);
        assert!(milestones.iter().any(|name| name == "request_received"));
        assert!(milestones.iter().any(|name| name == "selector_end"));
    }

    #[test]
    fn inline_notes_and_grammar_do_not_require_a_lookup() {
        assert!(MainAgent::is_text_chat(
            "Notes de cours : La recette comporte trois étapes. Résume les étapes en deux mots."
        ));
        assert!(MainAgent::is_text_chat(
            "Complète « Ils sont ... » avec le participe passé de partir."
        ));
        assert!(MainAgent::is_text_chat(
            "Quel jour est le lendemain du lundi ?"
        ));
        assert!(!MainAgent::is_text_chat("Quel temps fera-t-il demain ?"));
        assert!(!MainAgent::is_text_chat(
            "Quel est le cours de cette action ?"
        ));
        assert!(!MainAgent::is_text_chat(
            "Notes de réunion. Consulte mes notes. Résume les décisions en une phrase."
        ));
        assert!(!MainAgent::is_text_chat(
            "Donne le participe passé de finir. Ouvre mon dossier."
        ));
    }

    #[test]
    fn supplied_text_and_short_questions() {
        for request in [
            INPUT,
            "Pourquoi la mer paraît-elle bleue ?",
            "How many sides does a hexagon have?",
            "Reformule ta réponse en deux lignes.",
            "Pour cette discussion, commence chaque réponse par « Bien reçu ».",
            "Rédige un brouillon sans l’envoyer : la rencontre se fera en plein air.",
            "Un lot coûte 12 euros. J’en prends 4. Donne le résultat sans unité.",
            "Extrait du document « Le bus repartira tôt. » Traduis ce texte en allemand.",
            "Le train est parti à 15 h et arrivé à 17 h. Donne la durée en minutes.",
        ] {
            assert!(MainAgent::is_text_chat(request), "{request}");
        }
    }

    #[test]
    fn constrained_questions_still_need_the_referenced_source() {
        for request in [
            "Combien de mails ai-je reçus ? Réponds uniquement par un nombre.",
            "Combien de factures ai-je reçues cette semaine ? Un entier seul.",
            "Combien de mails non lus ? Commence chaque réponse par « Total ».",
            "J’ai 3 jours de congé. Quel est le montant des factures ? Un entier seul.",
            "Voici ma question. Combien de notes restent à lire ? Donne seulement le nombre.",
            "Extrait « Alice ». À quelle heure est le rendez-vous ? Réponds au format HH:MM.",
            "Voici le mail : « Départ à Lyon. » Combien de factures ai-je reçues ? Un entier seul.",
            "Paul a reçu 6 mails. Combien de mails ai-je reçus ? Réponds en chiffres uniquement.",
            "Extrait du document « Une date. » Donne uniquement la date du rendez-vous.",
            "Lis les 3 mails. Réponds uniquement par un nombre.",
            "Extrais le montant de la facture : réponds uniquement par un nombre.",
            "Extrais le montant de la facture. Réponds uniquement par « Total ».",
            "Extrais le montant de la facture : « Total 42 ». Lis aussi mes mails.",
        ] {
            assert!(!MainAgent::is_text_chat(request), "{request}");
        }
        for request in [
            "Paul a reçu 6 mails et en lit 2. Combien lui en reste-t-il ? Réponds uniquement par un nombre.",
            "Extrait du mail fourni : « Le rendez-vous est à Tours. » Donne seulement la ville.",
            "Voici le mail : « Départ prévu à Lyon. » Quelle ville ? Un mot seul.",
            "Voici la facture : montant total 35 euros. Extrais uniquement le montant.",
            "Extrais uniquement le montant de cette facture : « Total 35 euros ».",
            "Extrais le montant de la facture fournie : « Total 35 euros ».",
            "Résume ce message : La réunion commence à midi. Une seule ligne.",
            "Traduis cette note : « Le dossier est prêt. »",
            "Deux messages arrivent puis trois messages suivent. Donne le total, un entier seul.",
            "Rédige un brouillon de mail sans rien envoyer. Une seule ligne.",
        ] {
            assert!(MainAgent::is_text_chat(request), "{request}");
        }
    }

    #[test]
    fn formatting_does_not_override_actions_live_queries_or_workflows() {
        for request in [
            "Résume mes notes en 2 phrases de 10 mots.",
            "Réponds en un mot : quelle est la météo ?",
            "Combien de mails ai-je reçus ?",
            "Pourquoi mon PC chauffe ?",
            "Quelle est la prochaine réunion de mon agenda ?",
            "Quel train passe entre 8 h et 12 h ? Réponds en 2 mots.",
            "Donne le prix actuel de 5 produits en 3 lignes.",
            "Consulte la fiche et réponds en 2 lignes de 20 mots.",
            "Traduis « hello » et envoie le résultat à Sam.",
            "Réponds « oui » puis réserve une table.",
            "Ne réserve rien. Réponds « oui » et publie le résultat.",
            "Réponds « oui » après une recherche sur internet.",
            "Cherche deux sources et résume ce texte.",
            "Donne une réponse courte : lis le contenu de C:\\dev\\bilan.md.",
            "Reply in one word: open my account.",
            "Réponds « fini » et appelle mon outil personnalisé.",
            "Prépare une stratégie et résume ce texte : bienvenue.",
            "Fais un audit du projet et réponds « fait ».",
            "Réponds en une phrase : développe une application complète.",
            "[Composer mode: ask; prompt_bytes: 4]\nRule\n\nPourquoi la mer est-elle bleue ?",
            "Pourquoi la mer est-elle bleue ?\n\n[Response preference: prefer web_search to verify current information and cite the sources used. If web search is unavailable, say so explicitly.]",
        ] {
            assert!(!MainAgent::is_text_chat(request), "{request}");
        }
        assert!(!MainAgent::is_text_chat(&format!(
            "{INPUT} {}",
            "a".repeat(401)
        )));
    }

    #[tokio::test]
    async fn dispatch_preserves_text_and_respects_selector_control() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("tasks.db");
        let (bus, _) = new_event_bus();
        let (tx, mut direct) = tokio::sync::mpsc::channel(1);
        let (queue, mut delegated) = tokio::sync::mpsc::channel(1);
        let agent = MainAgent::new(
            bus,
            OrchestratorSender::new(queue.clone(), queue),
            Arc::new(akasha_llm::LLMRouter::new(
                serde_json::from_str("{}").unwrap(),
            )),
            crate::studio::new_studio_disk_root_registry(),
        )
        .with_direct_conversation_tx(tx);

        // A medium-length instruction would normally require planning.
        assert_eq!(classify_execution_mode(INPUT), ExecutionMode::Guided);
        let id = agent
            .handle_message(
                &db,
                INPUT,
                None,
                uuid::Uuid::new_v4(),
                true,
                "chat",
                None,
                TaskPriority::UserNormal,
                None,
                None,
                None,
                false,
            )
            .await
            .unwrap();
        let enabled = super::super::system_task_selector_enabled();
        let rx = if enabled { &mut direct } else { &mut delegated };
        let task = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(task.task_id, id);
        assert_eq!(task.message, INPUT);
        assert_eq!(
            task.preferred_task_type.as_deref(),
            enabled.then_some("conversation")
        );
        assert!(!akasha_store::TaskStore::open(&db)
            .unwrap()
            .has_event(id, "selector_start")
            .unwrap());
    }
}
