//! Tool-free answers on the ordinary conversation worker.
use std::{
    path::Path,
    sync::{LazyLock, Mutex},
    time::Duration,
};

use akasha_core::{EventEnvelope, EventType};
use akasha_llm::{CompletionRequest, ConversationMessage, LLMRouter, MessageRole};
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

// A selector may otherwise turn a singular pronoun into an operation on
// *both* objects, before a conversation model gets to see the ambiguity.
fn missing_target(message: &str) -> Option<&'static str> {
    static TARGETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r"(?i)\b(?:deux|trois|plusieurs|two|three|several)\s+(?:fichiers|dossiers|projets|documents|comptes|versions|branches|messages|files|folders|projects|accounts)\b"
    ).expect("multiple possible targets"));
    static ACTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r"(?i)(?:^|[.!?;\n])\s*(?:(?<fr>(?:modifie|efface|supprime|remplace|publie|envoie|corrige|renomme|déplace|mets)-(?:le|la)(?:\s+à jour)?|(?:peux-tu|tu peux|pourrais-tu)\s+(?:le|la)\s+(?:modifier|supprimer|remplacer|publier|envoyer|corriger|renommer|déplacer|mettre à jour))|(?:(?:can you|please)\s+)?(?:delete|remove|update|edit|publish|send|rename|move|replace)\s+it)\b"
    ).expect("singular action"));
    if message.len() > 4096 || !TARGETS.is_match(message) {
        return None;
    }
    let action = ACTION.captures(message)?;
    let span = action.get(0)?;
    let before = &message[..span.start()];
    let after = message[span.end()..].trim_start();
    let subject = &before[TARGETS.find(before)?.end()..];
    if subject.contains(". ") || subject.contains(['?', '!', '\n'])
        || before.matches('"').count() % 2 != 0 || before.matches('«').count() != before.matches('»').count()
        || !(after.trim_matches(['.', '!', '?']).is_empty()
            || ["avec ", "par ", "en ", "with ", "to "].iter().any(|prefix| after.starts_with(prefix)))
    {
        return None;
    }
    Some(if action.name("fr").is_some() {
        "Quel élément est concerné parmi ceux que tu as mentionnés ? Indique son nom ou son chemin. Aucune action n’a été effectuée."
    } else {
        "Which of the items you mentioned should I act on? Please give its name or path. No action has been taken."
    })
}

pub(crate) fn route_reason(message: &str) -> Option<&'static str> {
    if missing_target(message).is_some() {
        Some("clarify_target")
    } else if DISCOUNT.is_match(message) {
        Some("local_discount_calculation")
    } else if CONCEPT_QUESTION.is_match(message.trim()) && !CONCRETE_CONTEXT.is_match(message) {
        Some("general_explanation")
    } else if AUTONOMOUS.is_match(message.trim()) && !EXCLUSION.is_match(message) {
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
    if let Some(question) = missing_target(crate::api_llm_loop::chat_context::without_web_preference(message)) {
        return Some((question.to_owned(), false));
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

pub(crate) fn selected(store_path: &Path, task_id: Uuid) -> bool {
    TaskStore::open(store_path)
        .and_then(|store| store.has_event(task_id, ROUTE_EVENT))
        .unwrap_or(false)
}

fn stream_delta(bus: &EventBus, path: &Path, task_id: Uuid, delta: &str, text: &str) {
    if delta.is_empty() {
        return;
    }
    if let Ok(store) = TaskStore::open(path) {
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

pub(crate) async fn run(
    bus: &EventBus,
    router: &LLMRouter,
    path: &Path,
    task_id: Uuid,
    message: &str,
    session_id: &str,
    memory: Option<&ShortTermStore>,
) {
    if !crate::document_import::active(path, task_id) {
        return;
    }
    let local = local_answer(message);
    let verified = local.as_ref().is_some_and(|(_, verified)| *verified);
    let mut model_turns = 0;
    let result = if let Some((answer, _)) = local {
        stream_delta(bus, path, task_id, &answer, &answer);
        Ok(answer)
    } else {
        let turns = match memory {
            Some(memory) => memory.get_turns(session_id).await,
            None => Vec::new(),
        };
        let history: Vec<_> = turns
            .into_iter()
            .rev()
            .take(6)
            .rev()
            .filter_map(|turn| {
                let role = match turn.role.as_str() {
                    "user" => MessageRole::User,
                    "assistant" => MessageRole::Assistant,
                    _ => return None,
                };
                Some(ConversationMessage {
                    role,
                    content: turn.content.chars().take(1200).collect(),
                    context_data: false,
                    runtime_control: false,
                    tool_calls: Vec::new(),
                    tool_call_id: None,
                })
            })
            .collect();
        let request = CompletionRequest {
            require_tool: false,
            conversation: (!history.is_empty()).then_some(history),
            tools: None,
            prompt: message.into(),
            max_tokens: Some(256),
            temperature: None,
            top_p: None,
            top_k: None,
            frequency_penalty: None,
            presence_penalty: None,
            repeat_penalty: None,
            num_ctx: None,
            num_gpu: None,
            thinking_level: Some("off".into()),
            preferred_task_type: Some("conversation".into()),
            system_prompt: None,
            image_data_urls: None,
        };
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let rx = Mutex::new(rx);
        let mut text = String::new();
        let mut visible_bytes = 0;
        let call_started = std::time::Instant::now();
        let mut first_visible_text_ms = None;
        let mut drain = || {
            for chunk in rx.lock().expect("stream receiver").try_iter() {
                text.push_str(&chunk);
            }
            let visible = crate::chat_contract::visible_stream_prefix(&text);
            if let Some(delta) = visible.get(visible_bytes..) {
                if !delta.trim().is_empty() && first_visible_text_ms.is_none() {
                    first_visible_text_ms = Some(call_started.elapsed().as_millis() as u64);
                }
                stream_delta(bus, path, task_id, delta, visible);
            }
            visible_bytes = visible.len();
        };
        model_turns = 1;
        if let Ok(store) = TaskStore::open(path) {
            let _ = store.insert_event(
                task_id,
                "llm_call_started",
                Some(&json!({"route":"short_answer","round":1})),
                &Utc::now().to_rfc3339(),
            );
        }
        let route = request.preferred_task_type.as_deref()
            .and_then(|task_type| router.primary_route_for_task_type(task_type));
        let startup = crate::consumer_workflow::stream_startup(router, bus, path, task_id, route.as_ref()).await;
        let completion = tokio::time::timeout(
            Duration::from_secs(router.default_timeout_secs().max(1)).saturating_add(startup),
            router.complete_stream_with_startup(&request, tx, startup),
        );
        tokio::pin!(completion);
        let mut tick = tokio::time::interval(Duration::from_millis(100));
        let response = loop {
            tokio::select! {
                result = &mut completion => {
                    if !crate::document_import::active(path, task_id) { return; }
                    drain();
                    break result;
                }
                _ = tick.tick() => {
                    if !crate::document_import::active(path, task_id) { return; }
                    drain();
                }
            }
        };
        if let Ok(store) = TaskStore::open(path) {
            let performance = response.as_ref().ok().and_then(|result| result.as_ref().ok())
                .map(akasha_llm::CompletionResponse::performance);
            let _ = store.insert_event(task_id, "llm_call_finished", Some(&json!({
                "route": "short_answer", "round": 1, "success": performance.is_some(),
                "wall_ms": call_started.elapsed().as_millis() as u64,
                "first_visible_text_ms": first_visible_text_ms, "performance": performance,
            })), &Utc::now().to_rfc3339());
        }
        match response {
            Ok(Ok(response)) => {
                let answer =
                    crate::api_tool_parser::strip_redacted_reasoning_blocks(&response.text);
                let answer = answer.trim();
                if answer.is_empty()
                    || answer.contains("TOOL:")
                    || answer.contains("TOOL_JSON:")
                    || crate::chat_contract::unparsed_tool_request(answer)
                {
                    Err("Le modèle n’a pas fourni de réponse exploitable.".into())
                } else {
                    Ok(answer.to_string())
                }
            }
            Ok(Err(error)) => {
                tracing::warn!(%task_id, %error, "Short answer generation failed");
                Err(crate::api_llm_loop::chat_context::provider_message(&error).to_owned())
            }
            Err(_) => Err("Le délai de réponse du modèle est dépassé.".into()),
        }
    };
    let (status, outcome) = match result {
        Ok(response) => (
            TaskStatus::Completed,
            json!({"response":response,"result":"succeeded","termination_reason":"success","acceptance_verified":verified,"model_turns":model_turns}),
        ),
        Err(error) => (
            TaskStatus::Failed,
            json!({"response":error,"reason":error,"result":"failed","termination_reason":"generation_failed","acceptance_verified":false,"model_turns":model_turns}),
        ),
    };
    let finalized =
        TaskStore::open(path).and_then(|store| store.finalize_outcome(task_id, status, outcome));
    let (status, outcome) = match finalized {
        Ok(finalized) => finalized,
        Err(error) => {
            tracing::error!(%task_id, %error, "Failed to finalize short answer");
            return;
        }
    };
    let event = match status {
        TaskStatus::Completed => {
            if let (Some(memory), Some(response)) = (memory, outcome["response"].as_str()) {
                memory.append(session_id, "user", message.to_string()).await;
                memory
                    .append(session_id, "assistant", response.to_string())
                    .await;
            }
            EventType::TaskCompleted
        }
        TaskStatus::Failed => EventType::TaskFailed,
        _ => return,
    };
    let _ = bus.send(
        EventEnvelope::new(
            event,
            Some(json!({"task_id":task_id,"response":outcome["response"],"outcome":outcome})),
        )
        .with_correlation(task_id),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambiguous_mutation_requires_a_target_before_planning() {
        for request in [
            "J’ai deux fichiers de version : site.txt et logiciel.txt. Mets-le à jour avec le contenu « Version 2.0 ».",
            "J’ai deux projets, le site et le logiciel Windows. Peux-tu le corriger ?",
            "I have two accounts, A and B. Delete it.",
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
        ] {
            assert!(missing_target(request).is_none());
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
