//! Exact calculations for self-contained euro questions. Consume every
//! clause so a discount, exception, additional criterion or action falls through.
mod invoice;
use regex::Regex;
use std::sync::LazyLock;

pub(super) fn solve(text: &str) -> Option<String> {
    if text.len() > 4096 || !text.contains('€') && !text.to_lowercase().contains("eur") {
        return None;
    }
    let text = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('’', "'");
    let lower = text.to_lowercase();
    if let Some(balance) = invoice::solve(&lower) {
        return Some(balance);
    }
    if lower.contains("total") {
        quote(&lower)
    } else if lower.contains("budget") && lower.contains("avant") {
        offers(&text)
    } else {
        None
    }
}

// The grammar excludes signs, grouping separators and fractional cents.
fn cents(amount: &str) -> Option<u64> {
    let (euros, fraction) = amount.split_once([',', '.']).unwrap_or((amount, ""));
    let extra = match fraction.len() {
        0 => 0,
        1 => fraction.parse::<u64>().ok()? * 10,
        2 => fraction.parse::<u64>().ok()?,
        _ => return None,
    };
    euros
        .parse::<u64>()
        .ok()?
        .checked_mul(100)?
        .checked_add(extra)
}

fn quote(text: &str) -> Option<String> {
    static QUOTE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^(?:devis(?: de| pour)?[ :]+)?(?<qty>[1-9][0-9]*) [\p{L}-]+ (?:à|x|×) ",
            r"(?<price>[0-9]+(?:[.,][0-9]{1,2})?) *(?:€|euros?|eur)(?: (?<unit_tax>ht|ttc))? ",
            r"(?:pièce|l'unité|par (?:pièce|unité)|chacun|chacune)[,;]? (?:plus|et|\+) ",
            r"(?<fee>[0-9]+(?:[.,][0-9]{1,2})?) *(?:€|euros?|eur)(?: (?<fee_tax>ht|ttc))? ",
            r"(?:de frais (?:fixes|forfaitaires)(?: de (?:port|livraison|transport))?",
            r"|de (?:port|livraison|transport) (?:pour (?:toute )?la commande|au total|forfaitaire))",
            r"[. ,;:]+(?:(?:quel est|calcule|donne|indique) le )?(?:montant |prix |coût )?total",
            r"(?: (?<tax>ht|ttc))?(?: (?:du devis|de la commande|à payer))?",
            r"(?:[. ?,:;]+(?<numeric>(?:(?:réponds|donne|indique|écris|affiche) )?",
            r"(?:(?:uniquement|seulement) (?:en chiffres|le nombre|le montant)|",
            r"(?:en chiffres|le nombre|le montant) (?:uniquement|seulement|seul)|en chiffres)",
            r"(?:,? sans (?:unité|devise|symbole))?))? *[.!?]?$"
        )).unwrap()
    });
    let parts = QUOTE.captures(text)?;
    let tax = |name| parts.name(name).map(|m| m.as_str());
    if tax("unit_tax") != tax("fee_tax") || tax("tax").is_some() && tax("tax") != tax("unit_tax") {
        return None;
    }
    let qty = parts["qty"].parse::<u64>().ok()?;
    let subtotal = qty.checked_mul(cents(&parts["price"])?)?;
    let total = subtotal.checked_add(cents(&parts["fee"])?)?;
    let mut result = (total / 100).to_string();
    if total % 100 != 0 {
        result.push_str(&format!(",{:02}", total % 100));
    }
    if parts.name("numeric").is_none() {
        result.push_str(" €");
        if let Some(basis) = tax("unit_tax") {
            result.push(' ');
            result.push_str(&basis.to_uppercase());
        }
    }
    Some(result)
}

// Opening times and deadlines share the same 24-hour clock.
fn minutes(text: &str) -> Option<u16> {
    let (h, m) = text.split_once(['h', 'H', ':'])?;
    let h = h.trim().parse::<u16>().ok()?;
    let m = match m.trim() {
        "" if !text.contains(':') => 0,
        digits if digits.len() == 2 => digits.parse::<u16>().ok()?,
        _ => return None,
    };
    (h < 24 && m < 60).then(|| h * 60 + m)
}

fn offers(text: &str) -> Option<String> {
    static HEADER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^(?:offres|options|salles|lieux|espaces)(?: de [\p{L}-]+)?( pour [1-9][0-9]* personnes)?$"
    ).unwrap()
    });
    static CAPACITY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:toutes|tous) ont (?:assez de places|une capacité suffisante)$")
            .unwrap()
    });
    static OFFER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^(\p{Lu}[\p{L}-]{1,63})(?i: (?:coûte|coute|vaut|est à) | *: )",
        r"([0-9]+) *(?i:€|euros?|eur)(?i: et |, )(?:[Oo]uvre|[Oo]uverture) à ([0-9]{1,2} *[hH:] *[0-9]{0,2})$"
    )).unwrap()
    });
    static BUDGET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^budget (?:max|maximal|maximum|plafonné à|limité à)(?: de)? *:? *([0-9]+) *(?:€|euros?|eur)$"
    ).unwrap()
    });
    static OPENING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^(?:ouverture(?: exigée| obligatoire| requise)?|ouvre) (?:strictement )?avant ([0-9]{1,2} *[h:] *[0-9]{0,2})$"
    ).unwrap()
    });
    static OUTPUT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"(?i)^(?:donne|indique|écris|affiche|réponds avec) (?:seulement|uniquement) le nom",
        r"(?: (?:de l'offre|de la salle|du lieu|de l'option)(?: admissible| valide| possible| éligible)?)?",
        r" en majuscules$"
    )).unwrap()
    });

    let mut rows = Vec::new();
    let (mut budget, mut deadline, mut group, mut capacity, mut output) =
        (None, None, None, false, false);
    for line in text
        .split(['.', ';', '!', '?'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(row) = OFFER.captures(line) {
            let name = row[1].to_uppercase();
            if rows.iter().any(|(n, _, _)| n == &name) {
                return None;
            }
            rows.push((name, row[2].parse::<u64>().ok()?, minutes(&row[3])?));
        } else if let Some(header) = HEADER.captures(line) {
            group
                .replace(header.get(1).is_some())
                .is_none()
                .then_some(())?;
        } else if !capacity && CAPACITY.is_match(line) {
            capacity = true;
        } else if !output && OUTPUT.is_match(line) {
            output = true;
        } else {
            for clause in line.split(',').map(str::trim) {
                if let Some(limit) = BUDGET.captures(clause).filter(|_| budget.is_none()) {
                    budget = Some(limit[1].parse::<u64>().ok()?);
                } else if let Some(limit) = OPENING.captures(clause).filter(|_| deadline.is_none())
                {
                    deadline = Some(minutes(&limit[1])?);
                } else {
                    return None;
                }
            }
        }
    }
    if !output || group == Some(true) && !capacity {
        return None;
    }
    let (budget, deadline) = (budget?, deadline?);
    let mut valid = rows
        .into_iter()
        .filter(|(_, price, at)| *price <= budget && *at < deadline);
    let (name, _, _) = valid.next()?;
    valid.next().is_none().then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charge_freight_once_and_keep_the_same_tax_basis() {
        assert_eq!(solve("Devis pour 13 affiches à 17 euros TTC chacune et 23 euros TTC de frais fixes. Total TTC ? Le nombre seul.").as_deref(), Some("244"));
        let order = "4 tapis à 72 € HT l’unité, plus 26 € HT de port pour la commande. Quel est le total HT ? Indique seulement le montant sans devise.";
        assert_eq!(solve(order).as_deref(), Some("314"));
        for bad in [
            order.replace("26 € HT", "26 € TTC"),
            order.replace("total HT", "total TTC"),
            order.replace("72", "72,503"),
            order.replace("4 tapis", "18446744073709551615 tapis"),
            order.replace("la commande", "chaque colis"),
            format!("{order} Passe la commande."),
        ] {
            assert_eq!(solve(&bad), None, "{bad}");
        }
    }

    #[test]
    fn cents_are_exact_and_plain_questions_include_units() {
        let quote = "Devis : 7 lampes à 19,9 € TTC pièce + 3,45 € TTC de frais fixes de port. Quel est le montant total du devis ?";
        assert_eq!(solve(quote).as_deref(), Some("142,75 € TTC"));
        let small =
            "3 stylos à 0.10 EUR chacun et 0,2 euro de frais forfaitaires. Calcule le coût total.";
        assert_eq!(solve(small).as_deref(), Some("0,50 €"));
        let digits = small.replace("total.", "total en chiffres seulement.");
        assert_eq!(solve(&digits).as_deref(), Some("0,50"));
        assert_eq!(solve(&small.replace("total.", "total en lettres.")), None);
        assert_eq!(solve(&quote.replace("TTC pièce", "pièce")), None);
    }

    #[test]
    fn require_one_eligible_name_and_all_constraints_resolved() {
        let list = "Salles pour 31 personnes. Toutes ont une capacité suffisante. Rivage : 320 €, ouverture à 13:15; Opale vaut 400 € et ouvre à 13h14; Atlas coûte 401 € et ouvre à 6 h. Budget maximal : 400 €, ouverture avant 13h15. Indique uniquement le nom de la salle en majuscules.";
        assert_eq!(solve(list).as_deref(), Some("OPALE"));
        for bad in [
            list.replace("320", "310").replace("13:15", "13:12"),
            list.replace("400 € et", "410 € et"),
            list.replace("13:15", "13:67"),
            list.replace("Rivage", "Opale"),
            list.replace("Toutes ont une capacité suffisante.", ""),
            format!("{list} Réserve-la."),
        ] {
            assert_eq!(solve(&bad), None, "{bad}");
        }
    }
}
