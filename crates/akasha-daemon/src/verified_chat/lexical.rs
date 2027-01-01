//! Single-word exercises can be independent of an ongoing calculation.
//! Require the operands and the entire instruction in the current turn.
//! In particular "son pluriel" or "le deuxième mot du texte" need history.
use regex::Regex;
use std::sync::LazyLock;

pub(crate) fn instruction(text: &str) -> Option<String> {
    static QUOTED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"«\s*[\p{L}-]{1,48}\s*»|“[\p{L}-]{1,48}”|"[\p{L}-]{1,48}""#).unwrap()
    });
    static FORM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)^(?:pour (?:l['’]|la |le |une? )[a-zÀ-ÿ-]+, )?",
            r"(?:(?:donne(?:-moi)?|quel est|indique|écris) )?",
            r"(?:le (?:pluriel|singulier|féminin|masculin) de @|@ au (?:pluriel|singulier|féminin|masculin))$"
        )).unwrap()
    });
    static SPELLING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)^(?:(?:quel mot est mal (?:orthographié|écrit) (?:parmi|dans)|",
            r"corrige (?:la faute (?:d['’]orthographe )?(?:dans|parmi)|le mot)|corrige) ",
            r"@(?:(?:, | (?:ou|et) )@){0,12})",
            r"(?: *[?.] *(?:donne|écris|indique)(?: seulement| uniquement)? le mot corrigé)?$"
        ))
        .unwrap()
    });
    static STYLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)[.?!] *(?:(?:réponds? en )?un (?:seul )?mot(?: ou nombre)?|réponse courte)(?: après le préfixe)?[.!]?$").unwrap()
    });
    if text.len() > 1024 || text.contains('@') || !QUOTED.is_match(text) {
        return None;
    }
    let normalized = QUOTED
        .replace_all(text, "@")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let core = STYLE.replace(&normalized, "");
    let core = core.trim_end_matches(['.', '?', '!']).trim_end();
    let quoted = || {
        QUOTED
            .find_iter(text)
            .map(|m| m.as_str().trim_matches(['«', '»', '“', '”', '"']).trim())
    };
    if FORM.is_match(core) {
        let word = quoted().next()?;
        let target = core.to_lowercase();
        let form = ["pluriel", "singulier", "masculin", "féminin"]
            .into_iter()
            .find(|&f| target.ends_with(f) || target.contains(&format!("le {f} de @")))?;
        Some(format!(
            "Donne uniquement le {form} du mot « {word} ». Un seul mot, sans explication."
        ))
    } else if SPELLING.is_match(core) {
        // Suggestions, not assertions: correct words may contain doubled
        // letters and a misspelling can be unrelated to a repeated letter.
        let mut candidates = Vec::new();
        for word in quoted() {
            let mut last = None;
            for (i, c) in word.char_indices() {
                if c.is_alphabetic() && last == Some(c) {
                    let mut candidate = word.to_owned();
                    candidate.remove(i);
                    if !candidates.contains(&candidate) {
                        candidates.push(candidate);
                    }
                }
                last = Some(c);
            }
        }
        let mut hint = String::new();
        if !candidates.is_empty() && candidates.len() <= 8 {
            hint = format!(
                "Vérifie si une lettre est en trop. Les variantes possibles sont {}.\n",
                serde_json::json!(candidates)
            );
        }
        Some(format!("{hint}Identifie la faute et donne uniquement le mot corrigé, avec le minimum de modifications. Conserve sa nature et les accents corrects. Écris un seul mot, sans recopier la faute, sans préfixe ni explication."))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linguistic_hints_are_derived_only_from_the_quoted_words() {
        let prompt = instruction("Corrige le mot « allumettte ».").unwrap();
        assert!(prompt.contains("allumette"));
        assert!(prompt.contains("alumettte"));
        assert!(!prompt.contains("alumette\""));
        assert_eq!(prompt.matches("allumette\"").count(), 1);
        assert!(instruction("Quel est le pluriel de « bijou » ?")
            .unwrap()
            .contains("pluriel du mot « bijou »"));
        assert!(instruction("Corrige le mot « ordinatuer ».")
            .unwrap()
            .starts_with("Identifie"));
    }

    #[test]
    fn bounded_quoted_words_are_independent() {
        for request in [
            "Pour le menu, donne le pluriel de « gâteau ». Un seul mot après le préfixe.",
            "Quel est le singulier de “chevaux” ?",
            "Corrige le mot « bonnjour ».",
            "Quel mot est mal écrit parmi « pomme », « valisse » et « fil » ? Écris le mot corrigé.",
        ] {
            assert!(instruction(request).is_some(), "{request}");
        }
    }

    #[test]
    fn references_compound_tasks_and_unquoted_placeholders_keep_the_dialogue() {
        for request in [
            "Donne son pluriel.",
            "Donne le pluriel de « journal » selon les règles précédentes.",
            "Corrige le mot « joli » et donne le total.",
            "Corrige @.",
            "Quel mot est mal écrit parmi les précédents ?",
            "Donne le pluriel de « mon crayon ».",
            "Combien de « bateaux » reste-t-il ?",
        ] {
            assert!(instruction(request).is_none(), "{request}");
        }
    }
}
