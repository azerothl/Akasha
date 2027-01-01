//! Tool-free answers on the ordinary conversation worker.
mod document;
mod stages;

use std::{
    path::Path,
    sync::{LazyLock, Mutex},
    time::Duration,
};

use akasha_core::{EventEnvelope, EventType};
use akasha_llm::{CompletionRequest, ConversationMessage, LLMRouter};
use akasha_store::{TaskStatus, TaskStore};
use chrono::Utc;
use regex::Regex;
use serde_json::json;
use uuid::Uuid;

use crate::{agents::EventBus, memory::ShortTermStore};

pub(crate) const ROUTE_EVENT: &str = "short_answer_route";

static DISCOUNT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)^\s*(?:(?:un abonnement|un article|un produit)\s+coûte|le prix initial est de)\s+",
        r"(?P<price>[0-9]{1,9}(?:[,.][0-9]{1,2})?)\s*(?:€|euros?)\.\s*",
        r"(?:une (?:remise|réduction) de\s+(?P<discount>[0-9]{1,3}(?:[,.][0-9]{1,2})?)\s*%\s+s.applique|une (?:remise|réduction) s.applique)",
        r",\s*puis\s+on ajoute\s+(?P<fee>[0-9]{1,9}(?:[,.][0-9]{1,2})?)\s*",
        r"(?:€|euros?)\s+de frais\.\s*quel est le total\s*\?",
        r"(?:\s*réponds en une seule phrase en français avec le calcul\.)?\s*$",
    )).expect("valid discount pattern")
});
static AUTONOMOUS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:qu['’]est-ce qu[e'’]|c['’]est quoi\s+|définis\s+|explique brièvement\s+|what is an?\s+|define\s+)[\p{L}\p{N} '’()-]{2,100}[?.!]?$").expect("valid question pattern")
});
static EXCLUSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:fichier|file|dossier|folder|répertoire|directory|contenu|contents?|inside|dans|inspecte?|list|liste|joint|pièce|document|dépôt|repo|workspace|projet|project|mon|ma|mes|notre|my|our|actualité|actuel|actuelle|dernier|dernière|aujourd.hui|current|latest|today|agenda|météo|web|cherche|recherche|vérifie|crée|ouvre|écris|envoie|puis|ensuite|compare|search|find|open|send|create|then|and|et)\b").expect("valid exclusion pattern")
});

// A folder or project can be the subject of a definition, not an instruction
// to inspect the workspace. Keep this grammar separate from general exclusions.
static CONCEPT_QUESTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)^(?:",
        r"(?:(?:peux-tu|pourrais-tu)\s+)?(?:m['’])?explique(?:r|-moi)?\s+",
        r"(?:brièvement\s+|en\s+(?:une|deux|trois|quelques|[1-3])\s+phrases?\s+)?",
        r"(?:le\s+(?:rôle|role|principe|fonctionnement)|la\s+notion)\s+|",
        r"quel\s+est\s+le\s+r[oô]le\s+|[àa]\s+quoi\s+sert\s+|",
        r"(?:(?:can\s+you\s+|please\s+)?explain\s+|what\s+is\s+)the\s+(?:role|purpose|concept)\s+of\s+",
        r")[\p{L}\p{N} '’()-]{2,150}[?.!]?",
        r"(?:\s+(?:inclus\s+le\s+mot|include\s+the\s+word)\s+[\p{L}\p{N}-]{1,40}[.!]?)?$",
    ))
    .expect("valid conceptual question")
});

static CONCRETE_CONTEXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:mon|ma|mes|notre|nos|ce|cette|ces|ici|joint|jointe|actuel|actuelle|",
        r"my|our|this|these|here|attached|below|workspace|repo|repository|dépôt|",
        r"contenu|contents?|fichiers?|files?|documents?|sources?|agenda|web|internet|",
        r"puis|ensuite|et|lis|ouvre|consulte|utilise|cherche|recherche|vérifie|liste|écris|crée|",
        r"and|then|read|open|check|inspect|use|search|list|write|create)\b",
    ))
    .expect("valid concrete context")
});

// Only an instruction in its own clause qualifies. Quoted examples, explanations
// and explicit objects ("modifie le premier") keep the ordinary route.
fn singular_action(message: &str) -> Option<(&str, &'static str)> {
    static ACTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r"(?i)(?:^|[,.!?;\n])\s*(?:(?<fr>(?:modifie|efface|supprime|remplace|publie|envoie|corrige|renomme|déplace|mets)-(?:le|la)(?:\s+à jour)?|(?:peux-tu|tu peux|pourrais-tu)\s+(?:le|la)\s+(?:modifier|supprimer|remplacer|publier|envoyer|corriger|renommer|déplacer|mettre à jour))|(?:(?:can you|please)\s+)?(?:delete|remove|update|edit|publish|send|rename|move|replace)\s+it)\b"
    ).expect("singular action"));
    if message.len() > 4096 {
        return None;
    }
    let action = ACTION.captures(message)?;
    let span = action.get(0)?;
    let before = message[..span.start()].trim();
    let after = message[span.end()..].trim_start();
    if before.matches('"').count() % 2 != 0 || before.matches('«').count() != before.matches('»').count()
        || before.matches('`').count() % 2 != 0
        || !(after.trim_matches(['.', '!', '?']).is_empty()
            || ["avec ", "par ", "en ", "with ", "to "].iter().any(|prefix| after.starts_with(prefix)))
    {
        return None;
    }
    Some((before, if action.name("fr").is_some() {
        "Quel élément est concerné parmi ceux que tu as mentionnés ? Indique son nom ou son chemin. Aucune action n’a été effectuée."
    } else {
        "Which of the items you mentioned should I act on? Please give its name or path. No action has been taken."
    }))
}

fn multiple_targets(subject: &str) -> bool {
    // Neither a conversation scope nor a simple acknowledgement selects a
    // target. A subsequent choice, including one in the same turn, still does.
    static SCOPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r"(?i)^(?:(?:pour|dans) cette (?:conversation|session|discussion) uniquement|(?:in|for) this (?:chat|session) only)\s*[,.:]\s*"
    ).expect("conversation scope"));
    static ACK: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r#"(?i)[.!?]\s*(?:réponds|reply|answer)(?:\s+(?:simplement|uniquement|juste|just|only))?\s+["«]?ok["»]?(?:\s+(?:sans les ouvrir|without opening them))?[.!]?\s*$"#
    ).expect("acknowledgement"));
    let subject = SCOPE.replace(subject, "");
    let subject = ACK.replace(&subject, "");
    let subject = subject.trim();
    static TARGETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r"(?i)\b(?:deux|trois|plusieurs|two|three|several|2|3)\s+(?:fichiers|dossiers|projets|documents|comptes|versions|branches|messages|files|folders|projects|accounts)\b"
    ).expect("multiple possible targets"));
    static CHOICE: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r"(?i)\b(?:(?:le|la)\s+(?:premi[eè]re?|deuxi[eè]me|seconde?|derni[eè]re?)|the (?:first|second|last)|je choisis|je préfère|uniquement|seulement|i choose|only)\b"
    ).expect("explicit target choice"));
    static PAIR: LazyLock<Regex> = LazyLock::new(|| {
        // Match two distinct paths or filenames at the end of the subject.
        // A later reference to just one file supersedes the earlier list.
        let file = r#"(?:"[^"\n]+"|«[^»\n]+»|`[^`\n]+`|(?:[A-Za-z]:)?[^\s,;:"«»`]+[./\\][\p{L}_-][\p{L}\d_-]*)"#;
        Regex::new(&format!(r"(?i)(?:^|\s)({file})(?:\s+(?:et|ou|and|or)\s+|,\s*)({file})$"))
            .expect("named targets")
    });
    static NAMES: LazyLock<Regex> = LazyLock::new(|| {
        let name = r"(?:[\p{L}\d_-]+\s+){0,2}[\p{L}\d_-]+";
        Regex::new(&format!(
            r"(?i)^(?:j['’]ai|voici|les projets|les fichiers|i have|here are)\s+({name})\s+(?:et|ou|and|or)\s+({name})$"
        )).expect("named project pair")
    });
    if subject.len() > 4096 || CHOICE.is_match(subject) {
        return false;
    }
    if let Some(pair) = PAIR.captures(subject).or_else(|| NAMES.captures(subject)) {
        return pair[1] != pair[2];
    }
    TARGETS.find(subject).is_some_and(|targets| {
        let rest = &subject[targets.end()..];
        !rest.contains(". ") && !rest.contains(['?', '!', '\n'])
    })
}

fn missing_target(message: &str) -> Option<&'static str> {
    let (subject, question) = singular_action(message)?;
    multiple_targets(subject).then_some(question)
}

static EXACT_CHOICE: LazyLock<Regex> = LazyLock::new(|| Regex::new(
    r#"(?i)^le (premier|second|deuxième|dernier)(?: fichier)?\s*[:,]?\s+([\p{L}\d_.-]+\.[\p{L}\d_-]+)[.,:]\s*(?:écris|ecris)(?:-y)? exactement («[^«»\r\n]+»|"[^"\r\n]+"|\x60[^\x60\r\n]+\x60)\.?$"#
).expect("named file choice"));

// Resolve at dispatch, before another turn can change the list. Only a fresh
// explicit literal instruction can authorize a write. Neither the previous
// payload nor a file suggested by the assistant can supply it.
pub(crate) async fn exact_file_choice(
    message: &str,
    session_id: &str,
    memory: Option<&ShortTermStore>,
) -> Option<Result<String, ()>> {
    let choice = EXACT_CHOICE.captures(message.trim())?;
    let resolve = async {
        let turns = memory?.get_turns(session_id).await;
        let [.., previous, reply] = turns.as_slice() else { return None };
        let (subject, question) = singular_action(&previous.content)?;
        if previous.role != "user" || reply.role != "assistant" || reply.content != question
            || !multiple_targets(subject)
        {
            return None;
        }
        static PAIR: LazyLock<Regex> = LazyLock::new(|| {
            // Windows can return an 8.3 directory component (e.g. RUNNER~1)
            // even for an absolute path. Keep it literal, without expanding ~.
            let file = r#"(?:"([^"\r\n]+)"|((?:[a-z]:)?[/\\][\p{L}\d_./\\~-]+))"#;
            Regex::new(&format!(r"(?i)^(?:(?:j['’]ai|voici)\s+(?:deux fichiers[^:/\\\r\n]*:\s*)?)?{file}\s+(?:et|ou)\s+{file}$"))
                .expect("absolute file pair")
        });
        let pair = PAIR.captures(subject)?;
        let paths = [pair.get(1).or_else(|| pair.get(2))?.as_str(),
                     pair.get(3).or_else(|| pair.get(4))?.as_str()];
        let mut names = Vec::new();
        for path in paths {
            let path = Path::new(path);
            if !path.is_absolute() || path.components().any(|c| c == std::path::Component::ParentDir) {
                return None;
            }
            names.push(path.file_name()?.to_str()?);
        }
        let index = usize::from(!choice[1].eq_ignore_ascii_case("premier"));
        if names[index] != &choice[2] || names[0].to_lowercase() == names[1].to_lowercase() {
            return None;
        }
        let command = format!("Écris exactement {} dans le fichier \"{}\".", &choice[3], paths[index]);
        crate::direct_tool_task::LiteralFileTask::parse(&command)?;
        Some(command)
    }.await;
    Some(resolve.ok_or(()))
}

// Decide before the selector can expand "modify it" into edits to both items.
// Only the latest user turn can supply an omitted subject. Never infer targets
// from an assistant suggestion, another session, or a stale list before a choice.
pub(crate) async fn session_route_reason(
    message: &str,
    session_id: &str,
    memory: Option<&ShortTermStore>,
) -> Option<&'static str> {
    if let Some(reason) = route_reason(message) {
        return Some(reason);
    }
    if !singular_action(message)?.0.is_empty() {
        return None;
    }
    let turns = memory?.get_turns(session_id).await;
    let previous = turns.iter().rev().find(|turn| turn.role == "user")?;
    let previous = crate::api_llm_loop::chat_context::split_input(&previous.content, true).request;
    let subject = singular_action(previous).map_or(previous, |(subject, _)| subject);
    multiple_targets(subject.trim().trim_end_matches(['.', '?', '!'])).then_some("clarify_target")
}

// Constrain local arithmetic to one unambiguous operation. Never evaluate
// arbitrary input or silently change precision, units or formatting requests.
fn arithmetic(message: &str) -> Option<String> {
    static BINARY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"(?i)^(?:(?:combien (?:font|fait|vaut)|calcule|quel est le résultat de|what is|how much is|calculate)\s+)?",
        r"(-?[0-9]{1,12})\s*([+*×x/÷−-])\s*(-?[0-9]{1,12})\s*[=?!.]?",
        r"(?:\s*(?:donne|réponds|affiche|give|answer|reply|return)\s+(?:juste|uniquement|seulement|just|only)",
        r"\s+(?:(?:par|avec|with)\s+)?(?:(?:le|la|the)\s+)?(?:nombre|résultat|réponse|number|result|answer)[.!]?)?$"
    )).expect("one integer operation")
    });
    let c = BINARY.captures(message.trim())?;
    let a = c[1].parse::<i128>().ok()?;
    let b = c[3].parse::<i128>().ok()?;
    let result = match &c[2] {
        "+" => a + b,
        "-" | "−" => a - b,
        "*" | "×" | "x" | "X" => a * b,
        "/" | "÷" if b != 0 && a % b == 0 => a / b,
        _ => return None,
    };
    Some(result.to_string())
}

fn simple_question(message: &str) -> bool {
    static GREETING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^(?:bonjour|bonsoir|salut|coucou|hello|hi|merci(?: beaucoup)?|thank you|thanks|ça va|comment vas-tu|how are you)[ !?.]*$"
    ).unwrap()
    });
    static QUESTION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"(?i)^(?:quelle est la capitale (?:de |du |des |d['’])|what is the capital of |",
        r"qui (?:a inventé|a écrit|était) |who (?:wrote|invented|was) |",
        r"comment (?:dit-on|écrit-on) |traduis en \p{L}{2,20}\s*[: ]\s*|translate (?:into|to) \p{L}{2,20}\s*[: ]\s*|",
        r"explique(?:-moi)? (?:simplement |en une phrase )?|explain (?:briefly )?)",
        r"[\p{L}\p{N} '’«»()-]{2,130}[?.!]?$"
    )).unwrap()
    });
    static NEEDS_CONTEXT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)\b(?:ça|cela|celui|celle|lui|précédent|précédente|modifier|supprimer|remplacer|corriger|ouvrir|lire|écrire|fais|recommence|renommer|déplacer|ci-dessus|mémoire|note|notes|code|script|it|that|previous|repeat|again|modify|delete|edit|run)\b"
    ).unwrap()
    });
    let text = message.trim();
    // A standalone inflection request needs no note or journal tools.
    static INFLECTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r"(?i)^(?:donne|quel est) le (?:pluriel|féminin|masculin|singulier) de [\p{L}-]{1,40}\s*[?.!]?$"
    ).unwrap());
    static SHORT_FORMAT: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r"(?i)\s+(?:réponse courte|en un mot|un seul mot)(?: en un mot ou un chiffre)?[.!]?$"
    ).unwrap());
    let subject = SHORT_FORMAT.replace(text, "");
    GREETING.is_match(text)
        || ((QUESTION.is_match(&subject) || INFLECTION.is_match(&subject))
            && !EXCLUSION.is_match(text)
            && !CONCRETE_CONTEXT.is_match(text)
            && !NEEDS_CONTEXT.is_match(text))
}

// Keep non-default composer instructions on the full path, even if the user's
// last sentence looks like a standalone question.
pub(crate) fn plain_chat(message: &str, mode: Option<&str>, request: &str) -> bool {
    let raw = crate::api_llm_loop::chat_context::without_web_preference(message);
    if raw == request {
        return true;
    }
    if mode != Some("ask") {
        return false;
    }
    [
        crate::agent_profiles::ASK_DEFAULT,
        crate::api::agent_role_system_prompt("ask").unwrap_or_default(),
    ]
    .iter()
    .any(|prompt| {
        raw == format!(
            "[Composer mode: ask; prompt_bytes: {}]\n{prompt}\n\n{request}",
            prompt.len()
        )
    })
}

pub(crate) fn route_reason(message: &str) -> Option<&'static str> {
    if crate::memory::continuity::cancel_prefix(message) {
        Some("chat_format_reset")
    } else if missing_target(message).is_some() {
        Some("clarify_target")
    } else if arithmetic(message).is_some() {
        Some("local_arithmetic")
    } else if DISCOUNT.is_match(message) {
        Some("local_discount_calculation")
    } else if CONCEPT_QUESTION.is_match(message.trim()) && !CONCRETE_CONTEXT.is_match(message) {
        Some("general_explanation")
    } else if simple_question(message) || (AUTONOMOUS.is_match(message.trim()) && !EXCLUSION.is_match(message)) {
        Some("autonomous_conversation")
    } else {
        None
    }
}

fn hundredths(value: &str) -> Option<u64> {
    let (whole, fraction) = value.split_once([',', '.']).unwrap_or((value, ""));
    let fraction = match fraction.len() {
        0 => 0,
        1 => fraction.parse::<u64>().ok()? * 10,
        2 => fraction.parse::<u64>().ok()?,
        _ => return None,
    };
    whole
        .parse::<u64>()
        .ok()?
        .checked_mul(100)?
        .checked_add(fraction)
}

fn decimal(value: u64, scale: u64, places: usize) -> String {
    if value % scale == 0 {
        return (value / scale).to_string();
    }
    let fraction = format!("{:0places$}", value % scale);
    format!("{},{}", value / scale, fraction.trim_end_matches('0'))
}

fn local_answer(message: &str) -> Option<(String, bool)> {
    if crate::memory::continuity::cancel_prefix(message) {
        return Some(("OK".to_owned(), false));
    }
    // The short-answer route was persisted before dispatch. Do not re-read
    // mutable session history here, as another message could have arrived.
    if EXACT_CHOICE.is_match(message.trim()) {
        return Some(("Peux-tu préciser le chemin complet du fichier et le texte exact à écrire ? Aucun fichier n’a été modifié.".into(), false));
    }
    if let Some((_, question)) = singular_action(crate::api_llm_loop::chat_context::without_web_preference(message)) {
        return Some((question.to_owned(), false));
    }
    if let Some(value) = arithmetic(message) {
        return Some((value,true));
    }
    let captures = DISCOUNT.captures(message)?;
    let Some(discount) = captures
        .name("discount")
        .and_then(|value| hundredths(value.as_str()))
    else {
        return Some((
            "Quel pourcentage de remise faut-il appliquer ?".into(),
            false,
        ));
    };
    if discount > 10_000 {
        return Some((
            "Quel pourcentage de remise compris entre 0 et 100 % faut-il appliquer ?".into(),
            false,
        ));
    }
    let price = hundredths(&captures["price"])?;
    let fee = hundredths(&captures["fee"])?;
    // Preserve fractional cents during the percentage calculation, then round half up.
    let multiplier = 10_000 - discount;
    let discounted_cents = (price * multiplier + 5_000) / 10_000;
    let total = discounted_cents + fee;
    Some((
        format!(
            "Le total est de {} € ({} € × {}, arrondi au centime, puis + {} € de frais).",
            decimal(total, 100, 2),
            decimal(price, 100, 2),
            decimal(multiplier, 10_000, 4),
            decimal(fee, 100, 2),
        ),
        true,
    ))
}

#[cfg(test)]
pub(crate) fn selected(store_path: &Path, task_id: Uuid) -> bool {
    TaskStore::open(store_path)
        .and_then(|store| store.has_event(task_id, ROUTE_EVENT))
        .unwrap_or(false)
}

fn stream_delta(bus: &EventBus, path: &Path, task_id: Uuid, delta: &str, text: &str) {
    if delta.is_empty() {
        return;
    }
    if let Ok(store) = TaskStore::for_task(path, task_id) {
        let _ = store.insert_event(
            task_id,
            "assistant_text_delta",
            Some(&json!({"delta":delta,"schema_version":1})),
            &Utc::now().to_rfc3339(),
        );
    }
    let _ = bus.send(
        EventEnvelope::new(
            EventType::ProgressUpdate,
            Some(json!({"task_id":task_id,"progress_pct":50,"message":text})),
        )
        .with_correlation(task_id),
    );
}

enum Review {
    Disabled,
    Standard,
    PrivateDraft,
}

/// Reuse the same routing, cancellation and accounting for each inference.
/// None indicates a cancelled task. No draft bytes reach the event bus.
#[allow(clippy::too_many_arguments)]
async fn generate(
    bus: &EventBus,
    router: &LLMRouter,
    path: &Path,
    task_id: Uuid,
    session_id: &str,
    usage_store: Option<&crate::api::TaskUsageStore>,
    plan: &crate::usage_routing::Plan,
    request: &CompletionRequest,
    prefix: Option<&str>,
    buffer: bool,
    review: Review,
    round: u32,
    mut document: Option<&mut document::Budget>,
) -> Option<Result<String, String>> {
    let reviewable = !matches!(review, Review::Disabled);
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let rx = Mutex::new(rx);
    let mut text = String::new();
    let mut visible_bytes = 0;
    let call_started = std::time::Instant::now();
    let mut first_visible_text_ms = None;
    let watch = document.is_some();
    let mut drain = || {
        let before = text.len();
        for chunk in rx.lock().expect("stream receiver").try_iter() {
            text.push_str(&chunk);
        }
        // Inline replies are checked before display. Do not stream a draft
        // that can disagree with the final table or disclose internal fields.
        if buffer {
            return watch && text.len() != before && document::stalled(&text);
        }
        let visible = crate::chat_contract::visible_stream_prefix(&text);
        let formatted = crate::memory::continuity::stream_prefix(prefix, visible);
        let visible = formatted.as_ref();
        if let Some(delta) = visible.get(visible_bytes..) {
            if !delta.trim().is_empty() && first_visible_text_ms.is_none() {
                first_visible_text_ms = Some(call_started.elapsed().as_millis() as u64);
            }
            stream_delta(bus, path, task_id, delta, visible);
        }
        visible_bytes = visible.len();
        false
    };

    let pinned = document.as_ref().map(|budget| budget.route.clone());
    if let Ok(store) = TaskStore::for_task(path, task_id) {
        let _ = store.insert_event(
            task_id,
            "llm_call_started",
            Some(
                &json!({"route":"short_answer","round":round,"usage":plan.usage,
                "manual":plan.manual,"model":pinned.as_ref().or(plan.preference.as_ref()).map(|r|&r.model)}),
            ),
            &Utc::now().to_rfc3339(),
        );
    }
    let route = pinned
        .as_ref()
        .map(|r| (r.provider.clone(), r.model.clone()))
        .or_else(|| plan.target())
        .or_else(|| router.primary_route_for_task_type("conversation"));
    let startup = if watch && round > 1 {
        Duration::ZERO
    } else {
        crate::consumer_workflow::stream_startup(router, bus, path, task_id, route.as_ref()).await
    };
    let timeout = if let Some(budget) = document.as_deref_mut() {
        budget.allow_startup(startup);
        budget.time_left()
    } else {
        Duration::from_secs(router.default_timeout_secs().max(1)).saturating_add(startup)
    };
    let completion = tokio::time::timeout(timeout, async {
        if let Some(entry) = &pinned {
            if timeout.is_zero() {
                return Err("Le délai de réponse du modèle est dépassé.".to_owned());
            }
            router
                .complete_stream_once(request, entry, tx, timeout)
                .await
                .map(|reply| (reply, false))
        } else if matches!(review, Review::PrivateDraft) {
            router
                .complete_private_draft(request, startup, plan.preference.as_ref())
                .await
                .map(|reply| (reply, false))
        } else {
            router
                .complete_stream_for_usage(request, tx, startup, None, plan.preference.as_ref())
                .await
        }
    });
    tokio::pin!(completion);
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    let mut stalled = false;
    let response = loop {
        tokio::select! {
            result = &mut completion => {
                // A completed call is billable even if the answer is unusable
                // or cancellation arrived while the provider was finishing.
                if let (Some(store), Ok(Ok((reply, _)))) = (usage_store, &result) {
                    store.record_completion(task_id, session_id, reply).await;
                }
                if !crate::document_import::active(path, task_id) { return None; }
                drain();
                break result;
            }
            _ = tick.tick() => {
                if !crate::document_import::active(path, task_id) { return None; }
                if drain() {
                    stalled = true;
                    break Ok(Err("La génération des documents se répète.".to_owned()));
                }
            }
        }
    };
    let finished = response
        .as_ref()
        .ok()
        .and_then(|result| result.as_ref().ok())
        .map(|r| &r.0);
    if let Some(budget) = document.as_deref_mut() {
        // A provider can finish before the next polling tick. Its final
        // answer is authoritative, and its actual usage is still charged.
        if stalled || response.is_err() {
            router.metrics().record_failure(&budget.route.provider, &budget.route.model);
        }
        stalled |= finished.is_some_and(|r| document::stalled(&r.text));
        budget.charge(request, finished);
        budget.interrupted = stalled
            || finished.is_some_and(|r| r.done_reason.as_deref() == Some("length"))
            || matches!(&response, Ok(Err(e)) if crate::inline_reply::review::incomplete_text(request, e));
    }
    if let Ok(store) = TaskStore::for_task(path, task_id) {
        let performance = finished.map(akasha_llm::CompletionResponse::performance);
        let usage = finished.and_then(|r| r.usage.as_ref());
        let mut event = json!({
            "route": "short_answer", "round":round, "success": performance.is_some(),
            "model_used": finished.map(|r|&r.model_used).or_else(|| pinned.as_ref().map(|r| &r.model)),
            "provider_used":finished.and_then(|r|r.provider_used.as_ref()).or_else(|| pinned.as_ref().map(|r| &r.provider)),
            "prompt_tokens": usage.map(|u| u.prompt_tokens),
            "completion_tokens": usage.map(|u| u.completion_tokens),
            "cost_usd": finished.and_then(|r| r.cost_usd),
            "latency_ms": finished.and_then(|r| r.total_duration_ns).map(|t| t / 1_000_000),
            "wall_ms": call_started.elapsed().as_millis() as u64,
            "first_visible_text_ms": first_visible_text_ms, "performance": performance,
        });
        if let Some(budget) = &document {
            event["max_tokens"] = json!(request.max_tokens);
            event["timeout_ms"] = json!(timeout.as_millis());
            event["interrupted"] = json!(budget.interrupted);
            event["stalled"] = json!(stalled);
        }
        let _ = store.insert_event(task_id, "llm_call_finished", Some(&event), &Utc::now().to_rfc3339());
    }
    if document.is_some_and(|budget| budget.interrupted) {
        return Some(if reviewable {
            Ok(document::closed_prefix(finished.map_or(&text, |r| &r.text)))
        } else {
            Err("Le modèle n’a pas terminé la correction des documents.".to_owned())
        });
    }
    Some(match response {
        // Truncated candidates are not answers. Use an absent candidate so the
        // final pass can still run on the original, already-redacted request.
        Ok(Ok((response, _)))
            if reviewable && response.done_reason.as_deref() == Some("length") =>
        {
            Ok(String::new())
        }
        Ok(Err(error))
            if reviewable && crate::inline_reply::review::incomplete_text(request, &error) =>
        {
            Ok(String::new())
        }
        Ok(Ok((response, _))) => {
            let text = crate::api_tool_parser::strip_redacted_reasoning_blocks(&response.text);
            Ok(text.trim().to_owned())
        }
        Ok(Err(error)) => {
            Err(crate::api_llm_loop::chat_context::provider_message(&error).to_owned())
        }
        Err(_) => Err("Le délai de réponse du modèle est dépassé.".to_owned()),
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run(
    bus: &EventBus,
    router: &LLMRouter,
    path: &Path,
    task_id: Uuid,
    message: &str,
    session_id: &str,
    memory: Option<&ShortTermStore>,
    usage_store: Option<&crate::api::TaskUsageStore>,
    inline_contract: bool,
    dispatch_ms: Option<u64>,
    dispatch_omissions: crate::inline_reply::privacy::Privacy,
) {
    let mut stages = stages::Stages::start();
    if !crate::document_import::active(path, task_id) {
        return;
    }
    let original = message;
    let message = crate::consumer_workflow::user_text(original);
    let question = crate::api_llm_loop::chat_context::without_web_preference(message);
    let data = path.parent().unwrap_or(path);
    // A user-selected model can still be evaluated on simple calculations.
    // Deterministic clarification and write guards always take precedence.
    let local = local_answer(question).filter(|_| {
        arithmetic(question).is_none() || crate::usage_models::selection(data, "quick").is_none()
    });
    let turns = match memory {
        Some(memory) => memory.get_turns(session_id).await,
        None => Vec::new(),
    };
    let privacy = dispatch_omissions.including(crate::inline_reply::privacy::Privacy::from_sources(
        crate::inline_reply::history(&turns, question)
            .into_iter()
            .chain([question]),
    ));
    let protected = crate::inline_reply::privacy::resume::require(path, task_id, &privacy).is_ok();
    let local = protected.then(|| crate::temporal_chat::reply(path, task_id, session_id, question, &privacy)).flatten()
        .map(|answer| (answer, false))
        .or(local);
    let prefix = crate::memory::continuity::prefix(&turns, question);
    let verified = local.as_ref().is_some_and(|(_, verified)| *verified);
    let mut model_turns = 0;
    // Local answers consume no model budget. Check before even probing a route.
    let mut budget_error = match (local.is_none(), usage_store) {
        (true, Some(store)) => store.session_budget_error(session_id).await,
        _ => None,
    };
    let mut rejected_source = None;
    let result = if !protected {
        Err("Impossible de préserver les consignes de confidentialité.".to_owned())
    } else if let Some((answer, _)) = local {
        let answer = match &prefix {
            Some(tag) if verified => crate::memory::continuity::render_prefix(Some(tag), &answer),
            _ => answer,
        };
        let safe = privacy.redact(&answer);
        stream_delta(bus, path, task_id, &safe, &safe);
        Ok(safe)
    } else if let Some(reason) = budget_error {
        Err(reason.to_owned())
    } else {
        let usage = if inline_contract {
            crate::usage_routing::classify("conversation", "conversation", question, false, false)
        } else {
            "quick"
        };
        let plan = crate::usage_routing::plan(router, data, usage, "conversation").await;
        // A review is an extra generation. Keep it on a local route with no
        // remote fallback. A selected remote model must not incur extra calls.
        let target = plan
            .target()
            .or_else(|| router.primary_route_for_task_type("conversation"));
        let local_route = target
            .as_ref()
            .is_some_and(|(provider, model)| {
                router.supports_private_drafts(provider, model)
            })
            && !router.free_mode_enabled()
            && (!router.fallback_enabled()
                || router
                    .routes_by_category()
                    .get("conversation")
                    .is_some_and(|routes| routes.fallback.is_empty()));
        let inline = inline_contract.then(|| {
            // Reserve room for instructions and the reply. Do not query
            // providers, change the window or send extra history remotely.
            let extra = local_route && target.as_ref().is_some_and(|(_, selected)| {
                let configured = plan.preference.as_ref()
                    .and_then(|route| route.config.as_ref())
                    .and_then(|cfg| cfg["num_ctx"].as_u64());
                configured.or_else(|| {
                    router.ollama_windows_for_task("conversation").into_iter()
                        .find(|(model, _)| model == selected)
                        .and_then(|(_, ctx)| ctx.map(u64::from))
                }).is_some_and(|n| n >= 16_384)
            });
            crate::inline_reply::Reply::with_context(&turns, question, extra)
        });
        let profile = inline_contract.then(|| crate::agent_profile::AgentProfile::load(data));
        let (history, instruction) = match &inline {
            Some(reply) => (
                String::new(),
                reply.model_input(),
            ),
            None => (
                crate::memory::continuity::context(&turns, message, 16, 4000),
                original.to_owned(),
            ),
        };
        let request = CompletionRequest {
            require_tool: false,
            conversation: (!history.is_empty())
                .then(|| vec![ConversationMessage::context_data(history)]),
            tools: None,
            prompt: format!(
                "{}{}{instruction}",
                crate::memory::continuity::guidance(prefix.as_deref()),
                crate::memory::continuity::preferences(&turns, question)
            ),
            max_tokens: Some(inline.as_ref().map_or(256, |p| p.limit)),
            temperature: profile
                .as_ref()
                .and_then(|p| p.temperature)
                .filter(|t| (0.0..=2.0).contains(t))
                .map(|t| t as f32),
            top_p: None,
            top_k: None,
            frequency_penalty: None,
            presence_penalty: None,
            repeat_penalty: None,
            num_ctx: None,
            num_gpu: None,
            thinking_level: Some("off".into()),
            preferred_task_type: Some("conversation".into()),
            system_prompt: Some(if let Some(p) = &profile {
                format!("{}\nRéponds dans la langue et au format demandés. Aucun outil, fichier ou action externe.{}",p.format_for_prompt(),crate::inline_reply::CHECK)
            } else {
                concat!(
                "Answer the request directly in the user's language. For a simple fact, give only ",
                "the requested fact. Keep explanations brief, omit speculation and unrelated details. ",
                "Follow any specific language or format requested by the user."
            ).into()
            }),
            image_data_urls: None,
        };
        let mut request = request;
        privacy.mask_request(&mut request);
        let buffer = inline_contract || privacy.active();
        let review = inline
            .as_ref()
            .filter(|reply| local_route && reply.reviewable());
        let private = review.filter(|_| !privacy.active() && buffer && prefix.is_none());
        let calculation = private.and_then(|reply| reply.calculation_input(question, &request));
        stages.calculation = calculation.is_some();
        stages.source_count = calculation.as_ref().map(|(_, calc)| calc.source_count());
        let checked_input = private
            .filter(|_| calculation.is_none())
            .and_then(|reply| reply.checked_input(question, &request));
        stages.checked_input = checked_input.is_some();
        // Only a local, buffered bundle may use the two existing calls to
        // compute common facts and then write the deliverables. The second
        // call has its own budget check. Neither call sees unmasked data.
        let safe_question = privacy.redact(question);
        let bundle = review.filter(|_| buffer && prefix.is_none())
            .and_then(|reply| crate::inline_reply::bundle::Bundle::for_masked_request(reply, &safe_question, &request, &privacy));
        let mut document_budget = bundle.as_ref().and(target).map(|(provider, model)| {
            let route = plan.preference.clone().unwrap_or_else(|| {
                let config = router.routes_by_category().remove("conversation")
                    .and_then(|r| r.primary)
                    .filter(|r| r.provider == provider && r.model == model)
                    .and_then(|r| r.config);
                akasha_llm::config::RouteEntry { provider, model, config }
            });
            document::Budget::new(
                route,
                request.max_tokens.unwrap_or_default(),
                Duration::from_secs(router.default_timeout_secs().max(1)),
            )
        });
        let bundle_request = bundle.as_ref().map(|plan| {
            let mut first = plan.first_request(&request);
            if let Some(budget) = &document_budget {
                budget.first(&mut first);
            }
            first
        });
        model_turns = 1;
        stages.begin_call(model_turns);
        let Some(mut response) = generate(
            bus,
            router,
            path,
            task_id,
            session_id,
            usage_store,
            &plan,
            bundle_request.as_ref()
                .or_else(|| calculation.as_ref().map(|(req, _)| req))
                .or(checked_input.as_ref()).unwrap_or(&request),
            prefix.as_deref(),
            buffer,
            if checked_input.is_some() {
                Review::PrivateDraft
            } else if review.is_some() {
                Review::Standard
            } else {
                Review::Disabled
            },
            model_turns,
            document_budget.as_mut(),
        )
        .await
        else {
            return;
        };
        stages.end_call(model_turns);
        if let Some((_, calc)) = &calculation {
            response = response.map(|raw| {
                let (public, attempted, accepted) = calc.finish_with_status(raw);
                stages.attempted_expression = attempted;
                stages.verified_expression = accepted;
                public.unwrap_or_default()
            });
        }
        if checked_input.is_some() {
            // A malformed envelope must not release verification text.
            // Reuse the normal review budget with the original input.
            response = response
                .map(|raw| crate::inline_reply::review::public_field(question, &raw).unwrap_or_default());
        }
        if let Some(job) = bundle.as_ref() {
            response = response.map(|raw| job.decode(raw));
        }
        // Inspect only a complete, buffered candidate. The original, masked
        // request is authoritative, and every review is budgeted separately.
        let interrupted = document_budget.as_ref().is_some_and(|budget| budget.interrupted);
        let assembled = response.as_ref().ok().filter(|_| !interrupted).and_then(|draft| {
            bundle.as_ref()?.complete(draft, &privacy)
        });
        if bundle.is_some() {
            tracing::debug!(accepted = assembled.is_some(), "First document assembly");
        }
        let candidate = response.as_ref().ok().filter(|answer| {
            assembled.is_none() && match bundle.as_ref() {
                Some(job) => interrupted || job.can_retry(answer),
                None => review.is_some_and(|reply| {
                    !privacy.contains(answer) && reply.needs_review(question, answer)
                }),
            }
        });
        if let Some(text) = assembled {
            response = Ok(text);
        } else if let Some(draft) = candidate {
            let budget = match usage_store {
                Some(store) => store.session_budget_error(session_id).await,
                None => None,
            };
            if let Some(reason) = budget {
                // Do not release an unchecked candidate on budget exhaustion.
                budget_error = Some(reason);
                response = Err(reason.to_owned());
            } else {
                if !crate::document_import::active(path, task_id) {
                    return;
                }
                let (mut check, prepared) = match bundle.as_ref() {
                    Some(plan) => plan.writer(&request, draft, &privacy),
                    None => (crate::inline_reply::review::check_request(&request, draft, &privacy), None),
                };
                stages.reason = Some(if interrupted {
                    "incomplete"
                } else if bundle.is_some() {
                    prepared.as_ref().and_then(|data| data.repair_reason()).unwrap_or("assembly")
                } else if draft.is_empty() {
                    "missing_field"
                } else {
                    "answer_format"
                });
                let repair = document_budget.as_ref().zip(bundle_request.as_ref())
                    .map_or(Ok(()), |(budget, first)| budget.repair(first, &mut check));
                let checked = if let Err(reason) = repair {
                    Err(reason.to_owned())
                } else {
                    model_turns += 1;
                    stages.begin_call(model_turns);
                    let Some(checked) = generate(
                        bus,
                        router,
                        path,
                        task_id,
                        session_id,
                        usage_store,
                        &plan,
                        &check,
                        prefix.as_deref(),
                        true,
                        Review::Disabled,
                        model_turns,
                        document_budget.as_mut(),
                    )
                    .await
                    else {
                        return;
                    };
                    stages.end_call(model_turns);
                    checked
                };
                response = match bundle.as_ref() {
                    Some(job) => checked.and_then(|text| {
                        let decoded = job.decode(text);
                        let repeated = !interrupted && prepared.is_none()
                            && !draft.is_empty() && decoded.trim() == draft.trim();
                        // A partial repair has a different contract. Never discard it
                        // merely because it looks like the earlier full submission.
                        let result = if repeated { None } else {
                            job.reviewed(&decoded, prepared.clone())
                        };
                        stages.repeated = result.is_none() && (repeated || prepared.as_ref()
                            .is_some_and(|p| job.repeated_failure(&decoded, p)));
                        tracing::debug!(accepted = result.is_some(), repeated = stages.repeated, "Document repair");
                        if result.is_none() && memory.is_some() {
                            rejected_source = job.source_note(&privacy);
                        }
                        result.ok_or_else(|| {
                            if stages.repeated {
                                "La correction conserve le même défaut de validation.".to_owned()
                            } else {
                                "Les blocs générés sont incomplets ou incompatibles.".to_owned()
                            }
                        })
                    }),
                    _ => checked.and_then(|text| {
                        if calculation.is_some() && crate::inline_reply::review::Calculation::internal(&text) {
                            return Err("Le calcul n’a pas pu être vérifié.".to_owned());
                        }
                        // A second violation of an explicit machine-checkable
                        // format is observable even when the words have changed.
                        stages.repeated = !draft.is_empty() && review.is_some_and(|r|
                            r.same_format_defect(question, draft, &text));
                        Ok(text)
                    }),
                };
            }
        }
        match response {
            Ok(answer)
                if crate::inline_reply::review::usable(&answer)
                    && (!inline_contract
                        || !crate::chat_contract::unfinished_action_promise(question, &answer)) =>
            {
                let rendered = inline.as_ref().map(|plan| plan.finish(question, &answer));
                let answer = crate::memory::continuity::render_prefix(
                    prefix.as_deref(),
                    rendered.as_deref().unwrap_or(&answer),
                );
                if privacy.contains(&answer) {
                    Err("La réponse contient une donnée réservée et a été bloquée.".to_owned())
                } else {
                    if buffer {
                        stream_delta(bus, path, task_id, &answer, &answer);
                    }
                    Ok(answer)
                }
            }
            Ok(_) => Err("Le modèle n’a pas fourni de réponse exploitable.".to_owned()),
            Err(reason) => Err(privacy.redact(&reason)),
        }
    };
    let failure_reason = if budget_error.is_some() {
        "budget_exhausted"
    } else {
        "generation_failed"
    };
    let (status, mut outcome) = match result {
        Ok(response) => (
            TaskStatus::Completed,
            json!({"response":response,"result":"succeeded","termination_reason":"success","acceptance_verified":verified,"model_turns":model_turns}),
        ),
        Err(error) => (
            TaskStatus::Failed,
            json!({"response":error,"reason":error,"result":"failed","termination_reason":failure_reason,"acceptance_verified":false,"model_turns":model_turns}),
        ),
    };
    outcome["short_answer_timing"] = stages.report(model_turns, dispatch_ms);
    let finalized =
        TaskStore::for_task(path, task_id).and_then(|store| store.finalize_outcome(task_id, status, outcome));
    let (status, outcome) = match finalized {
        Ok(finalized) => finalized,
        Err(error) => {
            tracing::error!(%task_id, %error, "Failed to finalize short answer");
            return;
        }
    };
    crate::inline_reply::privacy::resume::on_stop(
        path, task_id, &status, session_id, memory.is_none(), &privacy,
    );
    let event = match status {
        TaskStatus::Completed => {
            if let (Some(memory), Some(response)) = (memory, outcome["response"].as_str()) {
                memory
                    .append(session_id, "user", privacy.redact(message))
                    .await;
                memory
                    .append(session_id, "assistant", response.to_string())
                    .await;
            }
            EventType::TaskCompleted
        }
        TaskStatus::Failed => {
            // Only a completed local generation rejected by the assembler
            // sets this note. Incognito has no memory. No budget, transport
            // or cancellation path can manufacture an assistant response.
            if let (Some(memory), Some(source)) = (memory, rejected_source) {
                memory.append(session_id, "user", source).await;
            }
            EventType::TaskFailed
        }
        _ => return,
    };
    let mut payload = json!({"task_id":task_id,"response":outcome["response"],"outcome":outcome});
    if let Some(store) = usage_store {
        if let Some(usage) = store.get_last_turn(task_id).await {
            payload["model_used"] = json!(store.get_last_model(task_id).await);
            payload["prompt_tokens"] = json!(usage.prompt_tokens);
            payload["completion_tokens"] = json!(usage.completion_tokens);
            payload["cost_usd"] = json!(usage.cost_usd);
            payload["latency_ms"] = json!(usage.latency_ms);
        }
    }
    let _ = bus.send(EventEnvelope::new(event, Some(payload)).with_correlation(task_id));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_turns_allow_standard_ask_but_preserve_custom_instructions() {
        let prompt = crate::agent_profiles::ASK_DEFAULT;
        let q = "Combien font 17 + 8 ? Donne uniquement le nombre.";
        let wrapped = format!(
            "[Composer mode: ask; prompt_bytes: {}]\n{prompt}\n\n{q}",
            prompt.len()
        );
        assert!(plain_chat(&wrapped, Some("ask"), q));
        assert!(!plain_chat(
            &wrapped.replace(prompt, "Answer in hex"),
            Some("ask"),
            q
        ));
        assert_eq!(route_reason(q), Some("local_arithmetic"));
        assert_eq!(local_answer(q), Some(("25".into(), true)));
        for (msg, n) in [
            ("101 - 207 ?", "-106"),
            ("12 × 15", "180"),
            ("What is 66 / 3?", "22"),
        ] {
            assert_eq!(arithmetic(msg).as_deref(), Some(n));
        }
        for msg in [
            "Calcule 4 / 0",
            "4 / 3",
            "1 + 2 * 3",
            "5 + 2 puis lis le fichier",
            "Lis ma note",
            "Explique mon dossier",
            "Explique ce que tu as lu",
            "Traduis en anglais le fichier",
        ] {
            assert_eq!(route_reason(msg), None, "{msg}");
        }
        for msg in [
            "Bonjour !",
            "Quelle est la capitale du Japon ?",
            "Explique le cycle de l’eau",
            "Traduis en anglais : Bonjour",
        ] {
            assert_eq!(route_reason(msg), Some("autonomous_conversation"), "{msg}");
        }
    }

    #[test]
    fn ambiguous_mutation_requires_a_target_before_planning() {
        for request in [
            "J’ai deux fichiers de version : site.txt et logiciel.txt. Mets-le à jour avec le contenu « Version 2.0 ».",
            "J’ai deux projets, le site et le logiciel Windows. Peux-tu le corriger ?",
            "I have two accounts, A and B. Delete it.",
            "J’ai C:/travail/site.txt et C:/travail/logiciel.txt, modifie-le avec le contenu « Version 2.0 ».",
            r#"J'ai "C:\Mes projets\site.txt" et "C:\Mes projets\logiciel.txt", remplace-le par du texte."#,
            "site.txt, logiciel.txt, modifie-le.",
            "J’ai le site et le logiciel Windows, peux-tu le corriger ?",
            "Voici Alpha et Beta. Supprime-le.",
            "I have a.txt and b.txt, edit it.",
        ] {
            assert_eq!(route_reason(request), Some("clarify_target"));
            let (question, verified) = local_answer(request).unwrap();
            assert!(!verified && question.contains('?'));
        }
        for request in [
            "J’ai deux fichiers. Mets à jour le premier.", "Deux projets. Modifie-les.",
            "J’ai deux fichiers. Mets-le à jour uniquement si B existe.",
            "Deux documents. Explique comment en supprimer un.",
            "I have two projects. Update both.", "Modifie-le.",
            "J’ai site.txt et logiciel.txt, modifie le premier.",
            "J’ai deux projets, je choisis le second, corrige-le.",
            "J’ai site.txt et logiciel.txt. Pour site.txt, modifie-le.",
            "J’ai site.txt et site.txt, modifie-le.",
            "J’ai site.txt et logiciel.txt, explique-moi comment le modifier.",
            "Explique la phrase « J’ai site.txt et logiciel.txt, modifie-le avec du texte ».",
        ] {
            assert!(missing_target(request).is_none(), "{request}");
        }
    }

    #[tokio::test]
    async fn ambiguous_followup_uses_only_last_user_message_in_this_session() {
        let memory = ShortTermStore::new(12, 0.8);
        let prompt = "Modifie-le avec le contenu « Version 2.0 ».";
        let pair = "J’ai site.txt et logiciel.txt.";
        memory.append("a", "user", pair.into()).await;
        memory.append("a", "assistant", "Je préfère site.txt.".into()).await;
        memory.append("b", "assistant", pair.into()).await;
        assert_eq!(session_route_reason(prompt, "a", Some(&memory)).await, Some("clarify_target"));
        assert_eq!(session_route_reason(prompt, "b", Some(&memory)).await, None);
        assert_eq!(session_route_reason(prompt, "a", None).await, None);
        memory.append("a", "user", "Pour cette conversation uniquement, mes deux fichiers de version sont C:/tmp/site.txt et C:/tmp/logiciel.txt. Réponds simplement OK sans les ouvrir.".into()).await;
        assert_eq!(session_route_reason("Tu peux le mettre à jour avec le contenu « Version 2.0 » ?", "a", Some(&memory)).await, Some("clarify_target"));
        for choice in ["Modifie le premier.", "Pour site.txt, modifie-le.", "Explique comment le modifier."] {
            assert_eq!(session_route_reason(choice, "a", Some(&memory)).await, None);
        }
        memory.append("a", "user", "Je choisis le deuxième.".into()).await;
        assert_eq!(session_route_reason(prompt, "a", Some(&memory)).await, None);
    }

    #[test]
    fn unresolved_choice_does_not_send_a_write_to_the_model() {
        let (question, verified) = local_answer("Le second, autre.txt. Écris-y exactement « exemple ».").unwrap();
        assert!(question.contains("chemin complet") && !verified);
    }

    #[tokio::test]
    async fn literal_choice_requires_consistent_order_name_and_recent_user_paths() {
        let memory = ShortTermStore::new(12, 0.8);
        // Parsing only. Exercise the CI runner's short path on every host.
        let root = if cfg!(windows) {
            "C:/Users/RUNNER~1/AppData/Local/Temp"
        } else {
            "/tmp/RUNNER~1"
        };
        let a = format!("{root}/site.txt");
        let b = format!("{root}/logiciel.txt");
        let previous = format!("J’ai deux fichiers de version pour mes projets : {a} et {b}. Mets-le à jour avec le contenu « ancien ».");
        let choice = "Le second, logiciel.txt. Écris-y exactement « Version 2.0 ».";
        let question = missing_target(&previous).unwrap();
        memory.append("chat", "user", previous).await;
        memory.append("chat", "assistant", question.into()).await;
        assert_eq!(exact_file_choice(choice, "chat", Some(&memory)).await,
            Some(Ok(format!("Écris exactement « Version 2.0 » dans le fichier \"{b}\"."))));
        for conflict in ["Le premier, logiciel.txt. Écris-y exactement « test ».",
                         "Le second, site.txt. Écris-y exactement « test »."] {
            assert_eq!(exact_file_choice(conflict, "chat", Some(&memory)).await, Some(Err(())));
        }
        assert_eq!(exact_file_choice(choice, "elsewhere", Some(&memory)).await, Some(Err(())));
        assert_eq!(exact_file_choice(choice, "chat", None).await, Some(Err(())));
        assert_eq!(exact_file_choice("Le second.", "chat", Some(&memory)).await, None);
        memory.append("chat", "user", "Autre sujet.".into()).await;
        assert_eq!(exact_file_choice(choice, "chat", Some(&memory)).await, Some(Err(())));
    }

    #[tokio::test]
    async fn literal_choice_does_not_expand_home_or_follow_parent_components() {
        let memory = ShortTermStore::new(12, 0.8);
        let choice = "Le second, logiciel.txt. Écris-y exactement « test ».";
        let parent = if cfg!(windows) { "C:/RUNNER~1/.." } else { "/tmp/RUNNER~1/.." };
        for root in ["~", parent] {
            let previous = format!("J’ai deux fichiers : {root}/site.txt et {root}/logiciel.txt. Modifie-le.");
            let question = missing_target(&previous).unwrap();
            memory.append("chat", "user", previous).await;
            memory.append("chat", "assistant", question.into()).await;
            assert_eq!(exact_file_choice(choice, "chat", Some(&memory)).await, Some(Err(())));
        }
    }

    #[test]
    fn benchmark_discount_uses_order_and_decimal_amounts() {
        let prompt = "Un abonnement coûte 80 euros. Une remise de 25 % s'applique, puis on ajoute 5 euros de frais. Quel est le total ? Réponds en une seule phrase en français avec le calcul.";
        assert_eq!(route_reason(prompt), Some("local_discount_calculation"));
        let (answer, verified) = local_answer(prompt).unwrap();
        assert!(verified);
        assert!(answer.contains("65 €"));
        let revised = prompt
            .replace("80 euros", "80,05 €")
            .replace("5 euros de frais", "5,10 € de frais");
        assert!(local_answer(&revised).unwrap().0.contains("65,14 €"));
        let ambiguous = prompt.replace(" de 25 %", "");
        assert_eq!(local_answer(&ambiguous).unwrap().1, false);
        assert!(local_answer(&format!("{prompt} Envoie la réponse.")).is_none());
    }

    #[test]
    fn reduction_uses_the_local_discount_route() {
        let prompt = "Un article coûte 120 euros. Une réduction de 15 % s'applique, puis on ajoute 4 euros de frais. Quel est le total ?";
        assert_eq!(route_reason(prompt), Some("local_discount_calculation"));
        let (answer, verified) = local_answer(prompt).unwrap();
        assert!(verified);
        assert!(answer.starts_with("Le total est de 106 € ("), "{answer}");
        assert_eq!(
            route_reason(&format!("{prompt} Écris le résultat dans un fichier.")),
            None
        );
    }

    #[test]
    fn reduction_rounds_half_a_cent_up() {
        let prompt = "Un produit coûte 10,05 €. Une réduction de 50 % s’applique, puis on ajoute 0,10 € de frais. Quel est le total ?";
        assert_eq!(route_reason(prompt), Some("local_discount_calculation"));
        let (answer, verified) = local_answer(prompt).unwrap();
        assert!(verified);
        assert!(answer.starts_with("Le total est de 5,13 € ("), "{answer}");
    }

    #[test]
    fn reduction_without_a_rate_asks_for_clarification() {
        let prompt = "Le prix initial est de 72 euros. Une réduction s’applique, puis on ajoute 3 euros de frais. Quel est le total ?";
        assert_eq!(route_reason(prompt), Some("local_discount_calculation"));
        let (answer, verified) = local_answer(prompt).unwrap();
        assert!(!verified);
        assert_eq!(answer, "Quel pourcentage de remise faut-il appliquer ?");
    }

    #[test]
    fn conceptual_explanations_use_the_tool_free_model_route() {
        for prompt in [
            "Explique en deux phrases le rôle du dossier courant dans un projet de traduction. Inclus le mot ORCHIDEE.",
            "Peux-tu m’expliquer le rôle d’un répertoire de travail ?",
            "À quoi sert un gestionnaire de versions ?",
            "Explique le fonctionnement du cache dans une application.",
            "Explain the purpose of the current directory in a translation project.",
        ] {
            assert_eq!(route_reason(prompt), Some("general_explanation"), "{prompt}");
            assert!(local_answer(prompt).is_none());
        }
    }

    #[test]
    fn resource_references_and_follow_up_actions_keep_their_tool_route() {
        for prompt in [
            "Lis CODE.md puis explique le rôle du dossier courant.",
            "Explique le rôle du fichier CODE.md.",
            "Explique le rôle du dossier courant dans mon projet.",
            "Explique le rôle du dossier et liste les fichiers.",
            "Explique le rôle du cache. Ouvre le document.",
            "Explique le fonctionnement de ce dépôt.",
            "Explique le rôle de src/main.rs",
            "Explain the purpose of this project.",
            "Explain the role of the directory and read the configuration.",
            "Reproduis mot pour mot le contenu du fichier dans le chat.",
        ] {
            assert_eq!(route_reason(prompt), None, "{prompt}");
        }
    }

    #[test]
    fn routing_is_conservative_about_tasks_and_external_context() {
        assert_eq!(route_reason("Supprime le préfixe."), Some("chat_format_reset"));
        assert_eq!(local_answer("Supprime le préfixe. Réponds uniquement OK."), Some(("OK".to_owned(),false)));
        assert!(simple_question("Quel est le féminin de danseur ? Réponse courte en un mot ou un chiffre."));
        assert!(simple_question("Donne le pluriel de journal. Réponse courte en un mot ou un chiffre."));
        assert!(!simple_question("Donne le pluriel de journal et ouvre mon fichier."));
        assert_eq!(
            route_reason("Qu’est-ce qu’un algorithme ?"),
            Some("autonomous_conversation")
        );
        assert_eq!(
            route_reason("What is an algorithm?"),
            Some("autonomous_conversation")
        );
        for prompt in [
            "What is the latest price?",
            "What is inside /tmp?",
            "Define /tmp",
            "What is in README?",
            "C'est quoi le contenu du dossier temporaire ?",
            "Explique brièvement ce qui se trouve dans AppData",
            "Explique brièvement mon projet",
            "Définis le mot puis écris un fichier",
            "Ouvre le document.",
            "Crée un site web complet",
        ] {
            assert_eq!(route_reason(prompt), None, "{prompt}");
        }
    }
}
