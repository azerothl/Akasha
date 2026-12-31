//! Small, deterministic calculations on the current text only. Each parser
//! consumes a complete request and abstains on unsupported conditions. These
//! are inputs to the normal chat model, never a replacement for its reply.
mod availability;
mod clock_math;
mod statistics;
mod inventory;
pub(crate) mod lexical;
mod pricing;
mod quantities;

pub(crate) fn calculate(request: &str) -> Option<String> {
    if request.len() > 4096 || !request.bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    availability::solve(request)
        .or_else(|| inventory::solve(request))
        .or_else(|| pricing::solve(request))
        .or_else(|| statistics::solve(request))
        .or_else(|| clock_math::solve(request))
        .or_else(|| quantities::solve(request))
}

pub(crate) fn add_evidence(prompt: &mut String, request: &str) {
    if let Some(value) = calculate(request) {
        // Only a parsed number, time or bounded offer name goes back as data.
        // Never promote user-provided text into privileged instructions.
        let result = serde_json::json!({ "result": value });
        prompt.push_str("\n\n[Calcul local vérifié sur les seules données de cette demande]\n");
        prompt.push_str(&result.to_string());
        prompt.push_str("\nUtilise ce résultat en respectant le format demandé. N’ajoute ni libellé ni commentaire si seule la valeur est demandée.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrelated_or_incomplete_tasks_leave_the_prompt_untouched() {
        for request in [
            "Inventaire de 30 livres. Combien de pages ?",
            "Réserve 40 minutes demain.",
            "Un devis de 120 € à envoyer au client.",
            "Corrige le texte « Je suis libre de 12 h à 16 h. »",
            "Rappelle le total précédent.",
        ] {
            let mut prompt = String::from("history\n");
            add_evidence(&mut prompt, request);
            assert_eq!(prompt, "history\n");
        }
    }

    #[test]
    fn extra_context_is_data_and_keeps_the_question() {
        let q = "Stock de 70 crayons. 18 vendus, 5 reçus. Quel est le stock ?";
        let mut prompt = q.to_string();
        add_evidence(&mut prompt, q);
        assert!(prompt.starts_with(q));
        assert!(prompt.contains(r#"{"result":"57"}"#));
    }
}
