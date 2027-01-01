//! Current balance of one item. Every clause must be accounted for. An
//! unrecognised movement, a different item or a future question means abstain.
mod planning;
use regex::Regex;
use std::sync::LazyLock;

static QUESTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?<facts>.+)[.;] (?:quel est le stock(?: actuel| restant| final)?|",
        r"combien(?: en| (?:de |d')(?<item>\p{L}+))? (?:reste-t-il|reste|restent)(?: en stock)?)",
        r"(?: ce soir| maintenant| aujourd'hui| à présent)? ?\?",
        r"(?: (?:donne|réponds|indique)(?: uniquement| seulement| juste)?",
        r"(?: (?:le nombre|le résultat|un nombre)(?: seul)?)?(?: en chiffres)?(?: sans unité)?[.!]?)?$"
    )).unwrap()
});

static OPENING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:inventaire|stock|en stock)(?: initial| de départ| hier(?: matin| soir)?| ce matin)?",
        r"(?: de| *:)? (?<n>[0-9]{1,9}) (?<item>\p{L}+)$"
    ))
    .unwrap()
});

static SEPARATOR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[.,;] (?:(?:et|puis) )?| (?:et|puis) ").unwrap());

static COMPLETED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?<n>[0-9]{1,9})(?: (?<item>\p{L}+))? ",
        r"(?:(?:ont été|a été|sont|est) )?(?<verb>\p{L}+)$"
    ))
    .unwrap()
});

static ACTIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:on (?:en )?a|nous (?:en )?avons|j'(?:en )?ai) ",
        r"(?<verb>\p{L}+) (?<n>[0-9]{1,9})(?: (?<item>\p{L}+))?$"
    ))
    .unwrap()
});

// Require an explicit later date. A bare order or delivery is not evidence
// of receipt, nor is it enough to infer when a movement took place.
static FUTURE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:(?:(?:une|la) )?(?:commande|livraison|réception|distribution|vente) de )?",
        r"[0-9]{1,9}(?: (?<item>\p{L}+))? (?:arriver(?:a|ont)|",
        r"(?:ser(?:a|ont) )?(?:livré|reçu|prévu|attendu|distribué|vendu)e?s?) ",
        r"(?:demain|après-demain|la semaine prochaine|dans [0-9]+ jours?)$"
    ))
    .unwrap()
});

pub(super) fn solve(text: &str) -> Option<String> {
    if text.len() > 1500 {
        return None;
    }
    let text = text
        .to_lowercase()
        .replace('’', "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if let Some(result) = planning::solve(&text) {
        return Some(result);
    }
    let question = QUESTION.captures(&text)?;
    let mut clauses = SEPARATOR.split(&question["facts"]);
    let opening = OPENING.captures(clauses.next()?)?;
    let mut balance = opening["n"].parse::<u64>().ok()?;
    let unit = &opening["item"];
    let same_item = |part: &regex::Captures<'_>| {
        part.name("item").is_none_or(|word| {
            let other = word.as_str();
            other == unit
                || unit.strip_suffix('s') == Some(other)
                || other.strip_suffix('s') == Some(unit)
        })
    };
    if !same_item(&question) {
        return None;
    }
    let mut seen = false;
    while let Some(mut clause) = clauses.next() {
        seen = true;
        if let Some(future) = FUTURE.captures(clause) {
            if !same_item(&future) && future.name("item")?.as_str() != "autres" {
                return None;
            }
            continue;
        }
        if matches!(clause, "aujourd'hui" | "ce matin" | "cet après-midi") {
            clause = clauses.next()?;
        }
        let movement = COMPLETED
            .captures(clause)
            .or_else(|| ACTIVE.captures(clause))?;
        if !same_item(&movement) {
            return None;
        }
        let n = movement["n"].parse::<u64>().ok()?;
        let verb = movement["verb"].trim_end_matches('s').trim_end_matches('e');
        balance = match verb {
            "reçu" | "ajouté" | "entré" | "arrivé" => balance.checked_add(n)?,
            "distribué" | "vendu" | "utilisé" | "retiré" | "sorti" | "consommé" | "perdu" => {
                balance.checked_sub(n)?
            }
            _ => return None,
        };
    }
    seen.then(|| balance.to_string())
}

#[cfg(test)]
mod tests {
    use super::solve;

    #[test]
    fn applies_only_completed_movements() {
        for (request, answer) in [
            ("Stock initial : 73 ampoules. 8 vendues et 11 reçues. Une livraison de 20 ampoules arrivera demain. Quel est le stock actuel ?", "76"),
            ("Inventaire de 22 cahiers. Aujourd’hui, 4 cahiers distribués, 3 perdus, 2 reçus. Combien de cahiers restent en stock ? Réponds uniquement en chiffres.", "17"),
            ("En stock ce matin : 10 sacs. Nous avons reçu 2 sacs puis on en a utilisé 12. Combien en reste-t-il ?", "0"),
            ("Stock de départ de 1 chaise. 7 chaises seront livrées après-demain. Quel est le stock maintenant ?", "1"),
        ] {
            assert_eq!(solve(request).as_deref(), Some(answer), "{request}");
        }
    }

    #[test]
    fn abstains_on_ambiguity_or_an_action() {
        for request in [
            "Stock initial : 12 verres. 3 assiettes vendues. Quel est le stock ?",
            "Stock initial : 12 verres. 2 vendus. Combien de bols restent ?",
            "Stock initial : 12 verres. 2 assiettes arriveront demain. Quel est le stock ?",
            "Stock initial : 12 verres. 5 commandés. Quel est le stock ?",
            "Stock initial : 12 verres. 5 reçus. Combien en reste-t-il demain ?",
            "Stock initial : 12 verres. 5 reçus. Quel est le stock ? Écris-le dans un fichier.",
            "Stock initial : 12 verres. Envoie 5 verres. Quel est le stock ?",
            "Stock initial : 12 verres. 13 vendus. Quel est le stock ?",
            "Stock initial : 12 verres. Des verres perdus. Quel est le stock ?",
            "Stock initial : 12 verres. 5 non reçus. Quel est le stock ?",
            "Stock initial : 12 verres. 1,5 reçus. Quel est le stock ?",
            "4 livres reçus. Combien en reste-t-il ?",
        ] {
            assert_eq!(solve(request), None, "{request}");
        }
    }
}
