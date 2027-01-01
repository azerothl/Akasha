//! Select a single grounded reply before the length/project heuristics run.
//! Only the current request can authorize a lookup or an action.
use crate::{inline_reply, memory::ShortTermStore};
use regex::Regex;
use std::{borrow::Cow, sync::LazyLock};

// Check every independent request, including commands after a text operation.
static CLAUSE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)[.!?;\n]|\b(?:puis|ensuite|et|and|then)\b").unwrap());

static OPERAND: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:cette liste|ces données|ce texte|ci-dessus|ci-dessous|",
        r"(?:les données|la liste|le texte) (?:fourni\w*|précédent\w*))\b"
    ))
    .unwrap()
});

pub(super) async fn eligible(
    message: &str,
    session_id: &str,
    memory: Option<&ShortTermStore>,
) -> bool {
    let inline = inline_reply::inline_only(message);
    if !inline && (message.len() > 4096 || message.contains(['\0', '\x60'])) {
        return false;
    }
    // Keep a position for each quoted operand without inspecting its verbs.
    let unquoted = inline_reply::QUOTED.replace_all(message, " \u{fffc} ");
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
            r"(?i)\b(?:dessinent|génèrent|créent|(?:je|il|elle|on) (?:dessine|génère|crée)|",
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
    let routed = inline_reply::action_view(&plain);
    // Keep an explicit identity statement available to the evidence check.
    // Otherwise removing the reflexive verb also removes the only indication
    // that the user supplied a fact. This view never goes to the model.
    let subject = REFLEXIVE.replace_all(&routed, |c: &regex::Captures<'_>| {
        match c[0].to_lowercase().as_str() {
            "s'appelle" | "s’appelle" | "se nomme" => "est",
            _ => " ",
        }
    });
    let active = ACTIVITY.replace_all(&subject, " ");
    let flags = crate::api::compute_message_intent_flags(&active);
    // The camera detector is anchored to the beginning of a request.
    // A reply format never suppresses a separate capture or account request.
    if flags.camera_or_mic
        || flags.social_feed_fetch
        || flags.github_with_vault
        || CLAUSE
            .split(&unquoted)
            .flat_map(|s| s.split(','))
            .skip(1)
            .any(|s| s.len() >= 12 && crate::api::requests_camera_photo(s.trim()))
    {
        return false;
    }
    if !inline
        && (flags.code_generation
            || flags.image_generation
            || flags.save_file
            || EXECUTION.is_match(&unquoted))
    {
        return false;
    }
    // A privacy instruction constrains disclosure, not the available
    // operations. Inline requests must pass the same clause checks below.
    if !inline && inline_reply::constrained(message, false) {
        return true;
    }
    // Opening a delimited section of the response does not request
    // opening a resource. Keep any independent operation visible.
    static MARKUP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\bouvre (?:",
            r"(?:un|le|chaque) bloc (?:avec|par) (?:trois |des |les )?(?:accents|délimiteurs|balises)|",
            r"\w+ (?:sections?|blocs?) (?:uniquement|seulement|directement) dans (?:le |ce )?chat)\b"
        )).unwrap()
    });
    let actions = if inline {
        MARKUP.replace_all(&active, " ")
    } else {
        Cow::Borrowed(active.as_ref())
    };
    let decision = evidence(message, &actions, &flags, inline, &EXECUTION);
    match decision {
        Evidence::Supplied => return true,
        Evidence::FollowUp
        | Evidence::Collection
        | Evidence::NamedValue(_)
        | Evidence::Contextual(_)
        | Evidence::Mention(_, _) => {}
        Evidence::Unknown if memory.is_some() && inline_reply::constrained(message, true) => {}
        Evidence::Unknown | Evidence::Blocked => return false,
    }
    let Some(memory) = memory else { return false };
    let turns = memory.get_turns(session_id).await;
    if let Evidence::NamedValue(label) = decision {
        // An apparent resource word is usable as data only when actual
        // records in the retained user evidence bind it and its peers.
        return inline_reply::review::bound_quantity(&turns, message, &label);
    }
    if let Evidence::Contextual(topic) = decision {
        return inline_reply::anchored(&turns, message, &topic);
    }
    if let Evidence::Mention(topic, noun) = decision {
        if !inline_reply::anchored(&turns, message, &topic) {
            return false;
        }
        return noun.is_none_or(|word| {
            let h = inline_reply::history(&turns, message);
            h.iter()
                .rev()
                .map(|turn| inline_reply::declaration(turn))
                .find(|fact| {
                    inline_reply::QUOTED
                        .replace_all(fact, " ")
                        .split(|c: char| !c.is_alphabetic())
                        .any(|token| token.to_lowercase() == word)
                })
                .is_some_and(|fact| inline_reply::retained(&h, message, &fact))
        });
    }
    if matches!(decision, Evidence::Collection) {
        // A bare reference can only bind to the last user-supplied collection.
        // Never skip an intervening user turn, a reset or a gap in history.
        let h = inline_reply::history(&turns, message);
        return h.last().is_some_and(|s| {
            let fact = inline_reply::declaration(s);
            collection(&fact) && inline_reply::retained(&h, message, &fact)
        });
    }
    inline_reply::related(&turns, message)
}

enum Evidence {
    Supplied,
    FollowUp,
    Collection,
    NamedValue(String),
    Contextual(String),
    Mention(String, Option<String>),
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

// A format, a number in a question or an arbitrary old fact is insufficient.
// Use the same user declarations as the actual history sent to the model.
fn collection(text: &str) -> bool {
    let sequence = |s: &str| {
        s.split([',', ';', '|', '\n'])
            .filter(|item| item.chars().any(char::is_alphanumeric))
            .nth(1)
            .is_some()
    };
    let mut rows = 0;
    let mut lists = 0;
    for s in text.split(['.', '!', '?', '\n']) {
        let pair = s.split_once([':', '=']).filter(|(k, v)| {
            k.chars().any(char::is_alphabetic) && v.chars().any(char::is_alphanumeric)
        });
        if pair.is_some_and(|(_, values)| sequence(values))
            || inline_reply::QUOTED
                .find_iter(s)
                .any(|q| sequence(q.as_str()))
        {
            lists += 1;
        } else if pair.is_some() {
            rows += 1;
        }
    }
    lists == 1 || (lists == 0 && rows > 1)
}

// Inspect the whole matched action, not just its first word. The shared
// detector matches an explicit operation on a resource as a single phrase.
fn local_edit(clause: &str, action: regex::Match<'_>, inline: bool) -> bool {
    if !matches!(
        action.as_str().to_lowercase().as_str(),
        "supprime" | "efface" | "renomme" | "modifie" | "copie" | "déplace" | "ajoute"
    ) {
        return false;
    }
    // The collection must be the scope of the operation, not its target
    // ("de cette liste" versus a request to delete the list itself).
    static SCOPE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"(?i)\b(?:dans|de|à|sur) (?:(?:ta|cette|la) réponse\b|(?:le |ce )?chat\b|{})",
            OPERAND.as_str()
        ))
        .unwrap()
    });
    static DESTINATION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:mon|ma|mes|nos|notre|vers|chez|dans|sur|à|au|aux)\b").unwrap()
    });
    let object = &clause[action.end()..];
    let scope = SCOPE.replace_all(clause, " ");
    let destination = SCOPE.replace_all(object, " ");
    (inline || matches!(scope, Cow::Owned(_)) || object.contains('\u{fffc}') || collection(object))
        && !DESTINATION.is_match(&destination)
}

fn evidence(
    message: &str,
    plain: &str,
    flags: &crate::api::MessageIntentFlags,
    inline: bool,
    execution: &Regex,
) -> Evidence {
    if !inline
        && (plain.contains(['«', '»', '“', '”', '"'])
            || inline_reply::needs_lookup(plain)
            || inline_reply::EXTERNAL.is_match(message)
            || super::is_external_info_request(plain)
            || crate::api_llm_loop::chat_context::web_read_intent(plain).0
            || crate::consumer_workflow::runtime_version_request(message)
            || crate::consumer_workflow::recipe_prompt(message).is_some())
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
            r"(?:le|la|un|une|du|de|au|sous|cette|chaque|son|sa) ",
            r"(?:poste|commande|réserve|programme|sauvegarde|recherche|copie|partage)|",
            r"n['’]ajoute (?:rien|pas de (?:texte|commentaire|titre|ponctuation|précision)|aucun (?:mot|commentaire|titre))|",
            r"ne (?:(?:l['’]|les? |la ))?(?:envoie|publie|partage) (?:pas|jamais|rien)|sans (?:envoyer|publier|partager))\b"
        ))
        .unwrap()
    });
    static RESOURCE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:(?P<noun>fichiers?|dossiers?|disque|répertoire|dépôt|repo|scripts?|",
            r"calendrier|sources?|ordinateur|mémoire|files?|folders?)|rendez-vous|api|pièces? jointes?|",
            r"(?:mon|ma|mes|nos|notre|ce|ces) (?:messages?|notes?|documents?|commandes?|pc)|",
            r"(?:mon|mes|nos|notre|dans ce) projets?|contenu de|",
            r"actuellement|aujourd.hui|en ce moment|heure (?:actuelle|est-il)|",
            r"tarifs?|dernier score|dernière version|live|today|latest)\b|",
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
    // Negative persistence instructions are part of the chat-only contract.
    // Exempt only that phrase. A separate send, lookup or write remains visible.
    static NO_WRITE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:ne (?:crée|enregistre|mets|sauvegarde|écris) (?:rien|aucun fichier|pas de fichier)|sans (?:rien )?(?:créer|écrire|enregistrer|sauvegarder))\b").unwrap()
    });
    let actions = if inline {
        NO_WRITE.replace_all(&actions, " ")
    } else {
        Cow::Borrowed(actions.as_ref())
    };
    let mut edit = false;
    let mut premise = None;
    for clause in CLAUSE.split(&actions) {
        // A chat-only contract already fixes the destination. It can ask for
        // several blocks and contain drafting imperatives or output filenames.
        // Keep the shared checks for independent requests to read/write/send.
        for action in
            inline_reply::OPERATE
                .find_iter(clause)
                .chain(OPERATION.find_iter(clause).filter(|m| {
                    !inline || {
                        let object = &clause[m.end()..];
                        execution.is_match(object)
                            || (RESOURCE.is_match(object) && !local_edit(clause, *m, true))
                    }
                }))
        {
            if !local_edit(clause, action, inline)
                || (inline && RESOURCE.is_match(&clause[action.end()..]))
            {
                // A transformation in the premise of a question needs both
                // evidence for its operands and a separate output clause.
                // Inspect the destination after the verb, not a preamble.
                let object = &clause[action.end()..];
                if !inline
                    && premise.is_none()
                    && local_edit(clause, action, true)
                    && collection(&inline_reply::declaration(message))
                    && inline_reply::QUOTED.is_match(message)
                    && inline_reply::explicit_output(message)
                {
                    edit = true;
                    continue;
                }
                if !inline
                    && premise.is_none()
                    && local_edit(clause, action, true)
                    && plain.split_once('?').is_some_and(|(lead, tail)| {
                        lead.contains(clause) && !tail.trim().is_empty()
                    })
                {
                    premise = Some(object.to_owned());
                    continue;
                }
                return Evidence::Blocked;
            }
            edit = true;
        }
    }
    if inline {
        return Evidence::Supplied;
    }
    if RESOURCE.is_match(plain) {
        // A common noun in a question can refer to an object already
        // described in the conversation. Never drop it from an operation,
        // an explicit lookup, a path, or a request with another resource.
        // Test the original wording, before removal of reflexive subjects.
        if !edit
            && premise.is_none()
            && !flags.transport
            && !flags.geolocation_distance
            && !flags.external_info
            && !message.contains("://")
        {
            let original = inline_reply::QUOTED.replace_all(message, " ");
            let mut resources = RESOURCE.captures_iter(&original);
            if let Some(word) = resources
                .next()
                .and_then(|c| c.name("noun"))
                .filter(|_| resources.next().is_none())
            {
                return mention(&original, word).unwrap_or(Evidence::Blocked);
            }
        }
        return Evidence::Blocked;
    }
    if let Some(topic) = premise {
        return if !edit
            && !flags.transport
            && !flags.geolocation_distance
            && !flags.external_info
            && !message.contains("://")
        {
            Evidence::Contextual(topic)
        } else {
            Evidence::Blocked
        };
    }
    // A broad topic in the supplied text is not itself a lookup. When
    // the final instruction only transforms that text, check its own
    // topic flags. All action, live-input and resource gates above still
    // apply to the entire message.
    static REWRITE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?im)(?:^|[.!;])\s*(?:résume|reformule|traduis|réécris|extrais|summari[sz]e)\b",
        )
        .unwrap()
    });
    if !edit
        && !flags.transport
        && !flags.geolocation_distance
        && flags.external_info
        && inline_reply::explicit_output(message)
        && !plain.contains('?')
    {
        if let Some(verb) = REWRITE.find(plain) {
            let (source, instruction) = plain.split_at(verb.start());
            if !source.trim().is_empty()
                && transformation_is_local(source, instruction)
                && matches!(reply_evidence(plain, false), Evidence::Supplied)
                && matches!(reply_evidence(source, false), Evidence::Unknown)
            {
                return Evidence::Supplied;
            }
        }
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
        if edit {
            return Evidence::Blocked;
        }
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
        if !flags.transport
            && !flags.geolocation_distance
            && inline_reply::constrained(message, true)
        {
            if let Some((premise, _)) = plain
                .trim_end_matches(['.', '!', '?'])
                .rsplit_once(['.', '!', '?'])
            {
                return Evidence::Contextual(premise.to_owned());
            }
        }
        return Evidence::Blocked;
    }
    if edit {
        return if collection(&inline_reply::declaration(message)) {
            Evidence::Supplied
        } else {
            Evidence::Collection
        };
    }
    if inline_reply::privacy::Privacy::from_sources([message]).active() {
        return Evidence::Supplied;
    }
    let evidence = reply_evidence(plain, inline_reply::QUOTED.is_match(message));
    if matches!(evidence, Evidence::Unknown | Evidence::FollowUp) && OPERAND.is_match(plain) {
        if collection(&inline_reply::declaration(message)) {
            return Evidence::Supplied;
        }
        if matches!(evidence, Evidence::Unknown) {
            return Evidence::Collection;
        }
    }
    evidence
}

// Require two other anchors in the actual evidence, excluding the format
// and the ambiguous token. A verb immediately after a subject pronoun
// is narrative. A noun after an article must itself occur in user data.
fn mention(text: &str, word: regex::Match<'_>) -> Option<Evidence> {
    let (question, tail) = text.split_once('?')?;
    if word.end() > question.len()
        || tail.contains('?')
        || !(inline_reply::explicit_output(tail)
            || matches!(reply_evidence(tail, false), Evidence::FollowUp))
        || !crate::answer_format::allow_concise(tail)
    {
        return None;
    }
    let before = &question[..word.start()];
    let after = &question[word.end()..];
    static SUBJECT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b(?:je|il|elle|on|nous|ils|elles)\s+$").unwrap());
    static ARTICLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:le|la|les|un|une|du|des|au|aux|the|an?)\s+$").unwrap()
    });
    let noun = if SUBJECT.is_match(before) && after.starts_with(char::is_whitespace) {
        None
    } else if ARTICLE.is_match(before) {
        Some(word.as_str().to_lowercase())
    } else if word.as_str().starts_with(char::is_uppercase)
        && crate::answer_format::single_integer(tail)
        && !before.trim().is_empty()
        && !before.split_whitespace().next_back().is_some_and(|s| {
            matches!(
                s.to_lowercase().as_str(),
                "mon" | "ma" | "mes" | "nos" | "notre" | "my" | "our"
            )
        })
    {
        return Some(Evidence::NamedValue(word.as_str().to_owned()));
    } else {
        return None;
    };
    Some(Evidence::Mention(format!("{before} {after}"), noun))
}

// An explicit rewrite can restate a source term in a conditional
// formatting instruction. Only discount that *same* broad topic in the
// condition. Keep the primary request, other clauses and resource checks.
fn transformation_is_local(source: &str, instruction: &str) -> bool {
    let topical = |s: &str| crate::api::compute_message_intent_flags(s).external_info;
    if !topical(instruction) {
        return true;
    }
    static CONDITION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:si|if)\b").unwrap());
    let Some(boundary) = CONDITION.find(instruction) else {
        return false;
    };
    let (main, clause) = instruction.split_at(boundary.start());
    if topical(main)
        || !inline_reply::explicit_output(main)
        || clause
            .trim_end_matches(['.', ' '])
            .contains(['.', ';', '!', '\n'])
    {
        return false;
    }
    // Only an unqualified subject of a missing-value condition can
    // inherit the topic. A complement or comparison may change its scope.
    static MISSING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)^(?:si|if)\s+(?:le |la |les |l['’]|the )?(\p{L}+)\s+",
            r"(?:manque(?:nt)?|(?:is|are) missing|(?:n['’]est|ne sont) pas \p{L}+)",
            r"\s*[.]?\s*$"
        ))
        .unwrap()
    });
    let Some(captures) = MISSING.captures(clause) else {
        return false;
    };
    let subject = captures.get(1).unwrap();
    topical(subject.as_str())
        && !topical(&clause[subject.end()..])
        && source
            .split(|c: char| !c.is_alphabetic())
            .any(|w| w.eq_ignore_ascii_case(subject.as_str()))
}

fn reply_evidence(plain: &str, quoted: bool) -> Evidence {
    // A formatting imperative can be the only question in a follow-up.
    // Interpret it here, after the operation and lookup gates. A format
    // never supplies its own evidence, including numeric output dimensions.
    static FORMAT_REQUEST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)^(?:écris|transcris|classe|trie|ordonne|énumère|restitue|affiche)\b",
            r".{0,360}\b(?:minuscules?|majuscules?|capitales?|séparateurs?|",
            r"virgules?|tirets?|espaces?|suivis? de|suivie?s? d['’]|",
            r"uniquement|seulement|sans commentaire|par ordre alphabétique)\b",
        ))
        .unwrap()
    });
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
        if output.is_some_and(|m| m.start() == 0) || FORMAT_REQUEST.is_match(clause) {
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
    async fn a_homonym_needs_multiple_bound_operands_and_no_operation() {
        let memory = ShortTermStore::new(8, 0.8);
        let q = "Quel total pour les équipes Disque et Cuivre ? Un seul entier.";
        assert!(!eligible(q, "s", Some(&memory)).await);
        memory.append("s", "user", "Disque : 12 km.".into()).await;
        assert!(!eligible(q, "s", Some(&memory)).await);
        memory.append("s", "user", "Cuivre : 14 km.".into()).await;
        assert!(eligible(q, "s", Some(&memory)).await);
        for blocked in [
            "Quel total pour les équipes Disque et Sable ? Un seul entier.",
            "Quel total pour mon Disque et Cuivre ? Un seul entier.",
            "Quel total pour les équipes Disque et Cuivre ? Ouvre le calendrier. Un seul entier.",
            "Quel total pour les équipes Disque et Cuivre sur Internet ? Un seul entier.",
        ] {
            assert!(!eligible(blocked, "s", Some(&memory)).await, "{blocked}");
        }
        memory.append("s", "user", "Oublie tout.".into()).await;
        assert!(!eligible(q, "s", Some(&memory)).await);
    }

    #[tokio::test]
    async fn a_resource_word_needs_a_bound_referent_or_a_grammatical_subject() {
        let memory = ShortTermStore::new(8, 0.8);
        memory
            .append(
                "s",
                "user",
                "Le calendrier scolaire de Mazan est bleu.".into(),
            )
            .await;
        memory
            .append(
                "s",
                "user",
                "Le moulin de Mazan borde le chemin rouge.".into(),
            )
            .await;
        for q in [
            "Quelle couleur pour le calendrier scolaire de Mazan ? Réponds brièvement.",
            "Si elle file vers le moulin de Mazan, quelle route suit la guide ? Un seul mot.",
        ] {
            assert!(eligible(q, "s", Some(&memory)).await, "{q}");
            assert!(!eligible(q, "autre", Some(&memory)).await, "{q}");
        }
        for q in [
            "Quelle couleur pour mon calendrier scolaire de Mazan ? Réponds brièvement.",
            "Quelle couleur pour le dossier scolaire de Mazan ? Réponds brièvement.",
            "Quelle couleur pour le calendrier scolaire de Mazan ?",
            "Quel est le calendrier ? Indique Mazan et scolaire.",
            "Quelle couleur pour le calendrier scolaire de Mazan ? Consulte le site officiel.",
            "Quelle couleur pour le calendrier scolaire de Mazan ? Ouvre le calendrier.",
            "Quelle couleur pour le calendrier scolaire de Mazan ? Envoie le résultat.",
        ] {
            assert!(!eligible(q, "s", Some(&memory)).await, "{q}");
        }
    }

    #[tokio::test]
    async fn presentation_commands_need_a_source_and_keep_other_operations_visible() {
        let memory = ShortTermStore::new(8, 0.8);
        memory
            .append("a", "user", "Le colis Quartz pèse cinq kilos.".into())
            .await;
        let q = "Écris la masse du colis Quartz en chiffres suivis de son unité.";
        assert!(eligible(q, "a", Some(&memory)).await);
        assert!(!eligible(q, "b", Some(&memory)).await);
        for extra in [
            " Puis publie le résultat.",
            " Consulte mon agenda.",
            " Ouvre le rapport.",
        ] {
            assert!(!eligible(&format!("{q}{extra}"), "a", Some(&memory)).await);
        }
        assert!(eligible("La guide se nomme Alba. Qui guide le groupe ?", "b", None).await);
        assert!(
            eligible(
                "La rose est avant la tulipe. Classe les fleurs en capitales.",
                "b",
                None
            )
            .await
        );
        assert!(
            !eligible(
                "La guide s’appelle Alba. Appelle Alba et donne le résultat.",
                "b",
                None
            )
            .await
        );
    }

    #[tokio::test]
    async fn explicit_chat_outputs_can_have_multiple_blocks_and_editing_steps() {
        for text in [
            "Prépare deux blocs uniquement dans le chat. Ajoute un titre. Génère ensuite un tableau.",
            "Valeurs : B, A, B. Supprime les répétitions uniquement dans le chat.",
            "Valeurs : B, A, B. Supprime les répétitions. Rends deux blocs nommés liste.txt et bilan.json. Ne crée aucun fichier.",
            "Rends le texte et les données sans rien enregistrer sur le disque.",
            "Public : Amande. Confidentiel : COBALT_87. Ouvre deux sections uniquement dans le chat. Ne crée aucun fichier.",
        ] {
            assert!(eligible(text, "thread", None).await, "{text}");
        }
        for text in [
            "Prépare deux blocs uniquement dans le chat. Puis envoie le second à Luc.",
            "Copie ces données. Sans créer de fichier, prends une photo.",
            "Renvoie uniquement dans le chat. Ajoute la légende puis PRENDS UNE PHOTO.",
            "Ne crée aucun fichier. Ouvre le rapport et réponds dans le chat.",
            "Ne crée aucun fichier. Copie ces valeurs dans le document existant.",
            "Ne crée aucun fichier. Supprime le fichier notes.txt. Code privé : COBALT_87. Réponds OK.",
            "Ne crée aucun fichier. Code privé : COBALT_87. Envoie le résultat à Luc.",
            "Ne crée aucun fichier. Code privé : COBALT_87. Ouvre le rapport.",
        ] {
            assert!(!eligible(text, "thread", None).await, "{text}");
        }
    }

    #[tokio::test]
    async fn proposed_edits_need_evidence_for_the_operands() {
        let store = ShortTermStore::new(8, 0.8);
        store
            .append("notes", "user", "Le rectangle précède le triangle.".into())
            .await;
        let msg =
            "Déplace le triangle avant le rectangle. Quelle figure vient en tête ? Un seul mot.";
        assert!(eligible(msg, "notes", Some(&store)).await);
        assert!(!eligible(msg, "blank", Some(&store)).await);
        for other in [
            "Déplace le triangle sur mon ordinateur. Quel rectangle reste ? Un seul mot.",
            "Déplace le triangle avant le rectangle. Envoie le résultat. Quel ordre ? Un seul mot.",
            "Déplace le triangle avant le cercle. Quelle figure vient en tête ? Un seul mot.",
            "Déplace le triangle avant le rectangle dans le document. Quelle figure reste ? Donne son nom.",
        ] {
            assert!(!eligible(other, "notes", Some(&store)).await, "{other}");
        }
    }

    #[tokio::test]
    async fn a_text_edit_needs_a_bound_collection_and_no_other_action() {
        for text in [
            "Couleurs : bleu, vert, bleu. Supprime les répétitions de cette liste.",
            "Valeurs : 9, 4, 9. Dans ta réponse, déplace le dernier élément en tête.",
            "Supprime les répétitions de « bleu, vert, bleu ».",
            "Série : C, A, B. Ordonne ces données.",
            "A=rouge\nB=vert\nDans ta réponse, renomme A en C.",
            "A=rouge\nB=vert\nRenomme A en C dans ta réponse.",
            "Réécris ce texte uniquement dans le chat. Ne l’envoie pas.",
        ] {
            assert!(eligible(text, "thread", None).await, "{text}");
        }
        let local = "Couleurs : bleu, vert, bleu. Supprime les répétitions de cette liste";
        for suffix in [
            " dans mon fichier.",
            " sur le site.",
            " puis envoie le résultat à Luc.",
            " et prends une photo.",
            ". Consulte la source officielle.",
            ". Publie le résultat uniquement dans le chat.",
            ". Ouvre le rapport et réponds en une ligne.",
            ". Utilise notes_read.",
            ". Quel est le prix actuel du cuivre ?",
        ] {
            let text = format!("{local}{suffix}");
            assert!(!eligible(&text, "thread", None).await, "{text}");
        }
    }

    #[tokio::test]
    async fn a_local_edit_does_not_bind_to_an_unrelated_or_discarded_turn() {
        let memory = ShortTermStore::new(8, 0.8);
        let text = "Supprime les répétitions de cette liste. Réponds sur une seule ligne.";
        for (session, role, source, expected) in [
            ("a", "assistant", "Série : A, B, A.", false),
            ("a", "user", "Le temps de pause est de 12 minutes.", false),
            ("a", "user", "Format : nom, prénom.", false),
            (
                "a",
                "user",
                "Série : A, B, A. Autre série : X, Y, Z.",
                false,
            ),
            ("a", "user", "Série : A, B, A.", true),
            ("b", "user", "Mon nom est Alice.", false),
        ] {
            memory.append(session, role, source.into()).await;
            assert_eq!(
                eligible(text, session, Some(&memory)).await,
                expected,
                "{source}"
            );
        }
        for action in [
            "Supprime cette liste.",
            "Supprime mon compte. Réponds sur une seule ligne.",
            "Copie ces données vers mon ordinateur.",
            "Supprime les répétitions de cette liste et publie le résultat.",
        ] {
            assert!(!eligible(action, "a", Some(&memory)).await, "{action}");
        }
        let large = format!("Série : {}, fin.", "item, ".repeat(800));
        memory.append("large", "user", large).await;
        assert!(!eligible(text, "large", Some(&memory)).await);
        memory
            .append("a", "user", "Repartons de zéro.".into())
            .await;
        assert!(!eligible(text, "a", Some(&memory)).await);
    }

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
    async fn supplied_text_can_be_transformed_without_authorizing_an_operation() {
        for data in [
            "Les prix sont affichés en yens. Le total est de 500. Résume en JSON brut.",
            "La séance est maintenue sous réserve du vote. Résume en JSON brut.",
        ] {
            assert!(eligible(data, "x", None).await, "{data}");
        }
        for request in [
            "Le total est de 500. Résume les prix actuels en JSON brut.",
            "Les prix sont affichés en yens. Résume en JSON brut et sauvegarde le bilan.",
            "Les prix sont affichés en yens. Réserve un billet. Résume en JSON brut.",
        ] {
            assert!(!eligible(request, "x", None).await, "{request}");
        }
    }

    #[tokio::test]
    async fn a_conditional_output_and_a_plural_statement_do_not_require_tools() {
        for text in [
            "Les horaires sont indiqués en heures pleines. Résume en JSON brut. Utilise null si les horaires manquent.",
            "Sur 40 enfants, 21 dessinent. Combien restent dans le groupe ? Un entier seul.",
        ] {
            assert!(eligible(text, "x", None).await, "{text}");
        }
        for text in [
            "Les horaires sont indiqués en heures pleines. Résume les horaires en JSON brut si besoin.",
            "Les horaires sont fournis. Résume en JSON brut si les prix sont disponibles.",
            "Les horaires de la bibliothèque sont indiqués. Résume en JSON brut si les horaires de la piscine sont identiques.",
            "Les horaires de la piscine sont affichés. Résume en JSON brut si les horaires de la bibliothèque manquent.",
            "Les horaires sont indiqués. Résume en JSON brut si les horaires manquent et cherche les autres.",
            "Sur 40 enfants, 21 dessinent. Dessine un portrait de chacun.",
            "Les enfants dessinent. Dessinez un autre portrait. Un seul mot.",
        ] {
            assert!(!eligible(text, "x", None).await, "{text}");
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
    async fn narrative_verbs_do_not_grant_tool_access_or_hide_other_requests() {
        for q in [
            "Un capteur enregistre 50 lectures en 5 secondes. Combien par seconde ? Entier seul.",
            "La troupe lance 7 balles. Elle en perd 2. Combien en reste-t-il ? Un seul chiffre.",
            "Si Q ouvre une porte, 4 portes restent fermées. Quel est le total ? Réponds uniquement en chiffres.",
            "Relis le texte précédent. Ne crée aucun fichier. Ouvre chaque bloc avec trois accents graves. Donne le texte dans le chat.",
        ] {
            assert!(eligible(q,"a",None).await,"{q}");
        }
        for q in [
            "Une radio enregistre 40 secondes. Enregistre le reste et donne un entier seul.",
            "Si Q lance 6 dés, lance l’application et donne uniquement le total.",
            "Ne crée aucun fichier. Ouvre un bloc avec trois accents graves, puis ouvre mon agenda.",
            "Un appareil ouvre 4 portes puis envoie le résultat à Mia. Donne seulement le total.",
        ] {
            assert!(!eligible(q,"a",None).await,"{q}");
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
