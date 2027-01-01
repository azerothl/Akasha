use super::*;
use std::collections::BTreeMap;

pub(super) fn render(spec: &Spec, prev: Option<&Spec>) -> Option<String> {
    if !spec.table.contains("code croissant")
        && rx!(r"(?i)(confidentiel|interne|ne publie pas|ne divulgue pas|privé)")
            .is_match(spec.source)
    {
        return None;
    }
    if spec.table.contains("coût croissant") {
        offers(spec, prev)
    } else if spec.table.contains("ordre alphabétique") && spec.last.contains("booléen") {
        production(spec)
    } else if spec.table.contains("code croissant") && spec.last.contains("codes actifs") {
        journal(spec)
    } else {
        None
    }
}

struct Offer<'a> {
    name: &'a str,
    base: u32,
    fees: u32,
}
impl Offer<'_> {
    fn cost(&self) -> u32 {
        self.base + self.fees
    }
}

fn offers(spec: &Spec, prev: Option<&Spec>) -> Option<String> {
    let mut csv = spec.header(2)?.to_owned();
    let revision =
        rx!(r"(?i)(même achat|précédemment|revoir les offres|actualise)").is_match(spec.source);
    let source = if revision {
        let p = prev?;
        if p.header(2)? != csv || p.unit()? != spec.unit()? {
            return None;
        }
        p.source
    } else {
        spec.source
    };
    let mut prices = Vec::new();
    let mut names = BTreeSet::new();
    let mut ceiling = None;
    for part in source
        .split(['.', ',', ';', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if part.contains("plafond") {
            let price = cap(rx!(r"(?i)\b(\d+)\s*(?:euros?|€)"), part)?;
            if ceiling.replace(number(price)?).is_some() || rx!(r"\d+").find_iter(part).count() != 1
            {
                return None;
            }
        } else if part.contains(char::is_numeric) {
            let row=rx!(r"^(\p{Lu}[\pL\-]+)(?: facture| demande| propose)? (\d+)(?: euros?)? (?:\+\s*(\d+)(?: euros?)?(?: de [\pL ]+)?|sans frais)$").captures(part)?;
            let name = label(row.get(1)?.as_str())?;
            if !names.insert(name) {
                return None;
            }
            let fees = match row.get(3) {
                Some(v) => number(v.as_str())?,
                None => 0,
            };
            prices.push(Offer {
                name,
                base: number(&row[2])?,
                fees,
            });
        }
    }
    let mut limit = ceiling?;
    if prices.len() < 2
        || !rx!(r"(?i)(moins ch[èe]re|coût minimal|moins coûteuse)").is_match(source)
    {
        return None;
    }
    prices.sort_by_key(Offer::cost);
    if prices[0].cost() == prices[1].cost() || prices[0].cost() > limit {
        return None;
    }
    let old_name = prices[0].name;
    if revision {
        let mut changed = false;
        for sentence in spec
            .source
            .split(['.', ';', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if rx!(
                r"(?i)^(même achat que précédemment|aucun autre changement|actualise les offres)$"
            )
            .is_match(sentence)
            {
                continue;
            }
            if let Some(update)=rx!(r"^([\pL\-]+) (?:renonce à ses|supprime ses|annule ses) frais(?: de [\pL ]+)?$").captures(sentence){
                prices.iter_mut().find(|r|r.name==&update[1])?.fees=0;
            }else if let Some(change)=rx!(r"(?i)^(?:le )?plafond (?:est )?(relevé|augmenté|réduit|abaissé) de (\d+)\s*(?:euros?|€)$").captures(sentence){
                let delta=number(&change[2])?;
                limit=match change[1].to_lowercase().as_str(){
                    "relevé"|"augmenté"=>limit.checked_add(delta)?,
                    _=>limit.checked_sub(delta)?,
                };
            }else{return None;}
            changed = true;
        }
        if !changed {
            return None;
        }
        prices.sort_by_key(Offer::cost);
    }
    if prices.windows(2).any(|p| p[0].cost() == p[1].cost()) {
        return None;
    }
    let first = prices.first()?;
    let margin = limit.checked_sub(first.cost())?;
    for p in &prices {
        csv.push_str(&format!("\n{};{}", csv_field(p.name), p.cost()));
    }
    let eligible = prices
        .iter()
        .filter(|p| p.cost() <= limit)
        .map(|p| p.name)
        .collect::<Vec<_>>();
    let keys=rx!(r"(\w+) est le [^.]*nom[^.]*\.\s*(\w+) est le solde[^.]*\.\s*(\w+) liste les noms admissibles").captures(spec.last)?;
    let json = object([
        (&keys[1], Value::from(first.name)),
        (&keys[2], Value::from(margin)),
        (&keys[3], Value::from(eligible)),
    ])?;
    let decision = if revision && first.name != old_name {
        format!("Nous remplaçons {old_name} par {}", first.name)
    } else {
        format!("Nous retenons {}", first.name)
    };
    let note = format!(
        "{decision} avec une marge de {margin} {} sous le plafond.",
        spec.unit()?
    );
    spec.bundle(note, csv, json)
}

fn production(spec: &Spec) -> Option<String> {
    let mut csv = spec.header(3)?.to_owned();
    let unit = spec.unit()?;
    let mut rows = BTreeMap::new();
    let mut copies = 0u32;
    let mut needed = 0u32;
    let mut supply = None;
    let item = rx!(
        r"(?i)(?:un exemplaire (?:du|de la) \pL+|le \pL+)\s+«\s*([^»]+?)\s*» (?:consomme|utilise|nécessite) (\d+) (\pL+)(?:\.\s*| et )(?:il faut en (?:livrer|produire|imprimer)|il en faut|il faut) (\d+)(?:,\s*plus (\d+) exemplaires? (?:de secours|supplémentaires?))?\."
    );
    let mut tail = spec.source;
    for product in item.captures_iter(spec.source) {
        let m = product.get(0)?;
        if !tail.starts_with(m.as_str()) || &product[3] != unit {
            return None;
        }
        tail = spec.source[m.end()..].trim_start();
        let k = label(product.get(1)?.as_str())?;
        let extra = match product.get(5) {
            Some(n) => number(n.as_str())?,
            None => 0,
        };
        let count = number(&product[4])?.checked_add(extra)?;
        let amount = number(&product[2])?.checked_mul(count)?;
        copies = copies.checked_add(count)?;
        needed = needed.checked_add(amount)?;
        if rows.insert(k, (count, amount)).is_some() {
            return None;
        }
    }
    if let Some(stock) =
        rx!(r"(?i)^(?:il reste|stock disponible\s*:?)\s*(\d+) (\pL+)\.?$").captures(tail)
    {
        if &stock[2] != unit {
            return None;
        }
        supply = Some(number(&stock[1])?);
    }
    if rows.is_empty() {
        return None;
    }
    let left = i64::from(supply?) - i64::from(needed);
    for (name, (n, used)) in rows {
        csv.push_str(&format!("\n{};{n};{used}", csv_field(name)));
    }
    let keys = rx!(r"(\w+) est un booléen\.\s*(\w+),\s*(\w+) et (\w+) sont les totaux entiers")
        .captures(spec.last)?;
    let json = object([
        (&keys[1], Value::from(left >= 0)),
        (&keys[2], Value::from(copies)),
        (&keys[3], Value::from(needed)),
        (&keys[4], Value::from(left)),
    ])?;
    let note = if left >= 0 {
        format!(
            "Le tirage est possible. Il consommera {needed} {unit} et il restera {left} {unit}."
        )
    } else {
        format!(
            "Le tirage est impossible. Il faudrait {needed} {unit} et il manque {} {unit}.",
            -left
        )
    };
    spec.bundle(note, csv, json)
}

fn journal(spec: &Spec) -> Option<String> {
    let mut csv = spec.header(2)?.to_owned();
    if !rx!(r"(?i)dernier état").is_match(spec.source) {
        return None;
    }
    let mut states = BTreeMap::new();
    // Discard the attribution at parsing time, before building any public view.
    let record = rx!(r"^([A-Z][A-Z0-9\-]*)\s+[\pL\-]+\s+(ouvert|clos)$");
    let mut journal = None;
    for line in spec.source.split(['.', '\n']).map(str::trim) {
        if line.split([',', ';']).any(|r| record.is_match(r.trim()))
            && journal.replace(line).is_some()
        {
            return None;
        }
    }
    for entry in journal?.split([',', ';']).map(str::trim) {
        let row = record.captures(entry)?;
        states.insert(row.get(1)?.as_str(), &row[2] == "ouvert");
    }
    let open = states
        .iter()
        .filter_map(|(&k, &active)| active.then_some(k))
        .collect::<Vec<_>>();
    for code in &open {
        csv.push_str(&format!("\n{code};ouvert"));
    }
    let n = open.len();
    let keys = rx!(r"(\w+) liste les codes actifs[^.]*\.\s*(\w+) est le nombre entier")
        .captures(spec.last)?;
    let note = if n == 0 {
        format!("0 {} restent ouverts.", spec.unit()?)
    } else {
        format!(
            "{n} {} restent ouverts ({}).",
            spec.unit()?,
            open.join(", ")
        )
    };
    let json = object([
        (&keys[1], Value::from(open)),
        (&keys[2], Value::from(states.len() - n)),
    ])?;
    spec.bundle(note, csv, json)
}
