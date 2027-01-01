//! A private expression is a transport for a single exact number. It is
//! never an extra turn or a source of instructions for a later request.
use super::{usable, CompletionRequest, Reply};
use crate::inline_reply::{declaration, formula::Sources, vector::CALC};

pub(crate) struct Calculation(Sources);

impl Reply {
    pub(crate) fn calculation_input(
        &self,
        question: &str,
        request: &CompletionRequest,
    ) -> Option<(CompletionRequest, Calculation)> {
        if self.blocks
            || !self.reviewable()
            || !crate::answer_format::single_integer(question)
            || request.conversation.is_some()
            || request.tools.is_some()
            || request.require_tool
            || Calculation::internal(&request.prompt)
            || request
                .system_prompt
                .as_deref()
                .is_some_and(|p| p.contains(CALC))
            || !request.prompt.ends_with(&self.model_input())
        {
            return None;
        }
        let facts = declaration(question);
        // A subject in a premise need not be requested. Match names only
        // in the actual question, never in the preceding list of facts.
        let scope = crate::inline_reply::sentences(question)
            .into_iter()
            .filter_map(|(sentence, _)| sentence.ends_with('?').then_some(sentence))
            .collect::<Vec<_>>()
            .join(" ");
        let sources = Sources::read_for(&facts, &self.history, &scope);
        let guide = sources.guide();
        if guide.is_empty() || guide.len() > 2048 {
            return None;
        }
        let mut req = request.clone();
        req.prompt.push('\n');
        req.prompt.push_str(&guide);
        req.prompt.push_str("\nPour un calcul exact, rends seulement @{expression} avec les références applicables, en respectant les unités et les corrections. Le moteur évalue l’expression et affiche l’entier. Pour une simple lecture, donne directement la réponse. Si les données manquent, signale-le.");
        Some((req, Calculation(sources)))
    }
}

impl Calculation {
    pub(crate) fn internal(text: &str) -> bool {
        static REF: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)\bf[0-9]+\b").unwrap());
        text.contains(CALC) || REF.is_match(text)
    }

    /// A failed slot must not be sent to a reviewer or a public event.
    /// No replacement inside a quotation, tool request or explanation.
    pub(crate) fn finish(&self, raw: String) -> Option<String> {
        if !raw.contains(CALC) {
            return (!Self::internal(&raw)).then_some(raw);
        }
        let field = raw.trim();
        if field.len() > 512 || !usable(field) || field.contains(['\n', '\r']) {
            return None;
        }
        let expr = field.strip_prefix(CALC)?.strip_suffix('}')?;
        if expr.contains(['{', '}']) {
            return None;
        }
        let number = self.0.render(field)?;
        (number.parse::<i64>().ok()?.to_string() == number).then_some(number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn premises_are_not_part_of_the_selector() {
        let q = "Nord : 18 m ; Est : 12 m ; Sud : 15 m. Quel est le total de Nord et Sud ? Un seul entier.";
        let reply = Reply::prepare(&[], q);
        let req: CompletionRequest =
            serde_json::from_value(json!({"prompt":reply.model_input()})).unwrap();
        let (_, calc) = reply.calculation_input(q, &req).unwrap();
        assert_eq!(calc.finish("@{f1+f3}".into()).as_deref(), Some("33"));
        assert!(calc.finish("@{f1+f2+f3}".into()).is_none());
    }

    #[test]
    fn calculations_must_be_buffered_exact_slots_on_original_input() {
        let q = "Le lot contient 18 unités. Le second contient 12 unités. Quel est le total ? Réponds avec un seul entier.";
        let reply = Reply::prepare(&[], q);
        let mut req: CompletionRequest =
            serde_json::from_value(json!({"prompt":reply.model_input()})).unwrap();
        let (guided, check) = reply
            .calculation_input(q, &req)
            .expect("two declared quantities");
        assert!(guided.prompt.starts_with(&req.prompt));
        assert_eq!(check.finish("@{f1+f2}".into()).as_deref(), Some("30"));
        assert_eq!(
            check.finish("Je ne sais pas.".into()).as_deref(),
            Some("Je ne sais pas.")
        );
        for raw in [
            "f1 + f2",
            "f8",
            "@{f9}",
            "texte @{f1}",
            "@{f1}\n@{f2}",
            "@{f1/0}",
            "@{f1} 2",
            "@{f1",
        ] {
            assert!(check.finish(raw.into()).is_none(), "{raw}");
        }
        req.prompt = req.prompt.replace("18", "[masqué]");
        assert!(reply.calculation_input(q, &req).is_none());
        req.prompt = reply.model_input();
        req.system_prompt = Some("Notation @{brute}".into());
        assert!(reply.calculation_input(q, &req).is_none());
        req.system_prompt = None;
        req.require_tool = true;
        assert!(reply.calculation_input(q, &req).is_none());
        assert!(!crate::answer_format::single_integer(
            "Cite « un seul entier »."
        ));
        assert!(!crate::answer_format::single_integer(
            "Explique le calcul en donnant un seul entier."
        ));
    }
}
