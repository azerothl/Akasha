//! Single-item replenishment and materials planning. All counts refer to
//! actual units; reserved and damaged quantities are unavailable for use.
use super::{LazyLock, Regex};
use std::collections::BTreeMap;

fn count(s: &str) -> Option<u64> {
    Some(match s {
        "un" | "une" => 1,
        "deux" => 2,
        "trois" => 3,
        "quatre" => 4,
        "cinq" => 5,
        "six" => 6,
        "sept" => 7,
        "huit" => 8,
        "neuf" => 9,
        "dix" => 10,
        "onze" => 11,
        "douze" => 12,
        "treize" => 13,
        "quatorze" => 14,
        "quinze" => 15,
        "seize" => 16,
        "vingt" => 20,
        _ => s.parse().ok()?,
    })
}

fn quantity_list(text: &str) -> Option<BTreeMap<&str, u64>> {
    static SEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r", | et ").unwrap());
    static PAIR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^([0-9]+|\p{L}+) ([\p{L}-]+)$").unwrap());
    let mut result = BTreeMap::new();
    for piece in SEP.split(text) {
        let c = PAIR.captures(piece)?;
        let key = c.get(2)?.as_str();
        if result.insert(key, count(&c[1])?).is_some() {
            return None;
        }
    }
    Some(result)
}

fn resolve<'a>(stock: &BTreeMap<&'a str, u64>, name: &str) -> Option<&'a str> {
    if stock.contains_key(name) {
        return Some(*stock.get_key_value(name)?.0);
    }
    let mut names = stock
        .keys()
        .copied()
        .filter(|&k| k.strip_suffix('s') == Some(name) || name.strip_suffix('s') == Some(k));
    let name = names.next()?;
    names.next().is_none().then_some(name)
}

fn materials(text: &str) -> Option<String> {
    static CONTENTS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:un|une|chaque) ([\p{L}-]+) (?:contient|nécessite|demande|comprend|utilise|requiert) (.+)$").unwrap()
    });
    static STOCK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:(?:le bac|le magasin|la réserve|le stock) contient |stock *: |(?:on a|nous avons|j'ai) )(.+)$").unwrap()
    });
    static UNUSABLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^([0-9]+|\p{L}+) ([\p{L}-]+) (?:sont|est) (?:réservé|bloqué|abîmé|inutilisable|cassé|défectueu[xs])e?s?",
        r"(?: pour (?:un|une) autre \p{L}+)?$")).unwrap()
    });
    static ASK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^(?:(?:donne|calcule|indique|prépare le calcul du)(?: le)? (?:maximum|nombre maximal) de|combien de) ([\p{L}-]+)",
        r"(?: complets?| complètes?)?(?: réalisables?| peut-on (?:assembler|produire|fabriquer))?",
        r"(?: et (?:du|le) (?:reste|reliquat|solde) de ([\p{L}-]+))?$")).unwrap()
    });
    static FORMAT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:réponds |donne le résultat )?(?:au format|format) ([\p{L}-]+) \| ([\p{L}-]+)(?: avec deux entiers)?$").unwrap()
    });
    let mut parts = text
        .trim_end_matches(['.', '?'])
        .split(['.', ';', '?'])
        .map(str::trim);
    let list = CONTENTS.captures(parts.next()?)?;
    let recipe = quantity_list(list.get(2)?.as_str())?;
    let stock = STOCK.captures(parts.next()?)?;
    let mut stock = quantity_list(stock.get(1)?.as_str())?;
    let mut ask = parts.next()?;
    while !ASK.is_match(ask) {
        for clause in ask.split(" et ") {
            let restriction = UNUSABLE.captures(clause)?;
            let name = resolve(&stock, &restriction[2])?;
            let n = stock.get_mut(name)?;
            *n = n.checked_sub(count(&restriction[1])?)?;
        }
        ask = parts.next()?;
    }
    let ask = ASK.captures(ask)?;
    if ask[1].trim_end_matches('s') != list[1].trim_end_matches('s') {
        return None;
    }
    let mut limit = u64::MAX;
    let mut needs = BTreeMap::new();
    for (name, n) in recipe {
        let key = resolve(&stock, name)?;
        if needs.insert(key, n).is_some() {
            return None;
        }
        limit = limit.min(stock[key].checked_div(n)?);
    }
    if let Some(item) = ask.get(2) {
        let format = FORMAT.captures(parts.next()?)?;
        if format[1] != ask[1] || &format[2] != item.as_str() || parts.next().is_some() {
            return None;
        }
        let key = resolve(&stock, item.as_str())?;
        let left = stock[key].checked_sub(needs.get(key)?.checked_mul(limit)?)?;
        Some(format!("{limit} | {left}"))
    } else {
        parts.next().is_none().then(|| limit.to_string())
    }
}

fn replenishment(text: &str) -> Option<String> {
    static DEMAND: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^(?:(?:il faut|on doit|nous devons) (?:assurer|couvrir)|prévoir) ([0-9]+) jours? de (?:ventes?|consommation) (?:de |à )",
        r"([0-9]+) ([\p{L}-]+) par jour(?: et (?:garder|conserver|prévoir)(?: ensuite)? ([0-9]+) ([\p{L}-]+) (?:de sécurité|en réserve))?$")).unwrap()
    });
    static STOCK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^(?:il y en a|il reste|stock *:|on a|nous avons) ([0-9]+)(?: ([\p{L}-]+))? disponibles?",
        r"(?: et ([0-9]+) ([\p{L}-]+) (?:arriveront|seront livrés|arrivent) avant (?:le début des ventes|les ventes|l'ouverture))?$")).unwrap()
    });
    static PACKING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:le fournisseur livre|livraison|commande|vente) par ([\p{L}-]+)(?: entiers?)? de ([0-9]+)(?: ([\p{L}-]+))?$").unwrap()
    });
    static QUESTION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^combien de ([\p{L}-]+)(?: supplémentaires)? (?:faut-il|commander)(?: au minimum)?",
        r"(?: et combien de ([\p{L}-]+) (?:restera-t-il|resteront) après (?:les ventes|consommation))?$")).unwrap()
    });
    static STYLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:deux entiers |réponds )?(?:au format|format) ([\p{L}-]+) \| (?:reste|stock|reliquat)$").unwrap()
    });
    let mut parts = text
        .trim_end_matches(['.', '?'])
        .split(['.', ';', '?'])
        .map(str::trim);
    let demand = DEMAND.captures(parts.next()?)?;
    let stock = STOCK.captures(parts.next()?)?;
    let pack = PACKING.captures(parts.next()?)?;
    let question = QUESTION.captures(parts.next()?)?;
    if question[1] != pack[1]
        || [demand.get(5), stock.get(2), pack.get(3), question.get(2)]
            .into_iter()
            .flatten()
            .any(|u| u.as_str() != &demand[3])
        || stock
            .get(4)
            .is_some_and(|x| x.as_str() != "autres" && x.as_str() != &demand[3])
    {
        return None;
    }
    let sales = count(&demand[1])?.checked_mul(count(&demand[2])?)?;
    let reserve = count(demand.get(4).map_or("0", |m| m.as_str()))?;
    let available =
        count(&stock[1])?.checked_add(count(stock.get(3).map_or("0", |m| m.as_str()))?)?;
    let unit = count(&pack[2])?;
    if unit == 0 {
        return None;
    }
    let packs = sales
        .checked_add(reserve)?
        .saturating_sub(available)
        .div_ceil(unit);
    if question.get(2).is_none() {
        return parts.next().is_none().then(|| packs.to_string());
    }
    let format = STYLE.captures(parts.next()?)?;
    if format[1] != pack[1] || parts.next().is_some() {
        return None;
    }
    let left = available
        .checked_add(packs.checked_mul(unit)?)?
        .checked_sub(sales)?;
    Some(format!("{packs} | {left}"))
}

pub(super) fn solve(text: &str) -> Option<String> {
    if text.contains(" par jour") {
        replenishment(text)
    } else if text.contains("maximum") || text.contains("maximal") || text.contains("combien de") {
        materials(text)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn component_limits_after_exclusions() {
        let q="chaque lot nécessite 4 briques et 1 dalle. stock : 45 briques et 15 dalles. trois briques sont cassées et 7 dalles sont réservées. calcule le maximum de lots et le reste de briques. format lots | briques.";
        assert_eq!(solve(q).as_deref(), Some("8 | 10"));
        assert_eq!(
            solve(&q.replace("1 dalle", "2 dalles")).as_deref(),
            Some("4 | 26")
        );
        for bad in [
            q.replace("7 dalles", "17 dalles"),
            q.replace("4 briques", "0 briques"),
            q.replace("7 dalles", "7 tuiles"),
            q.replace("lots | briques", "briques | lots"),
            format!("{q} puis poste un message."),
        ] {
            assert_eq!(solve(&bad), None, "{bad}")
        }
    }
    #[test]
    fn orders_whole_packs_and_preserves_reserve() {
        let q="prévoir 7 jours de consommation à 9 sacs par jour et garder 10 sacs en réserve. stock : 21 disponibles et 11 sacs arrivent avant l'ouverture. commande par lots de 10. combien de lots commander et combien de sacs resteront après consommation ? format lots | reste.";
        assert_eq!(solve(q).as_deref(), Some("5 | 19"));
        assert_eq!(
            solve(&q.replace("21 disponibles", "80 disponibles")).as_deref(),
            Some("0 | 28")
        );
        assert_eq!(solve(&q.replace("de 10.", "de 0.")), None);
        assert_eq!(solve(&q.replace("11 sacs", "11 tubes")), None);
        assert_eq!(solve(&q.replace("avant", "après")), None);
    }
}
