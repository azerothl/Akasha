//! Evidence for self-contained, multi-step stock and pricing questions.
//! Each supported operation consumes one clause, including its scope. Don't
//! borrow a number from a different conversation or infer a missing movement.
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

macro_rules! pattern {
    ($($part:literal),+ $(,)?) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(concat!($($part),+)).unwrap());
        &*RE
    }};
}

pub(super) fn evidence(_turns: &[&str], question: &str) -> Option<String> {
    if question.len() > 4096 || !question.bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    let raw = question.replace('’', "'").to_lowercase();
    let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = text.trim_end_matches(['.', '?', '!']).trim();
    if text.contains(['«', '»', '"']) {
        return None;
    }
    if text.contains("déficitaires") && text.contains("reçu") {
        return deficiencies(&raw);
    }
    let lines: Vec<_> = text
        .split(['.', ';', '?'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if text.contains("transit") {
        transfer(&lines)
    } else if text.contains("stock physique") {
        available(&lines)
    } else if text.contains("expiration") && text.contains("lots") {
        expiry(&lines)
    } else if text.contains("comptage") && text.contains("registre") {
        audit(&lines)
    } else if text.contains('€') {
        price(&lines)
    } else {
        None
    }
}

// Bounded operands keep both inventory sums and scaled prices representable.
fn count(s: &str) -> Option<u64> {
    match s {
        "un" | "une" => Some(1),
        "deux" => Some(2),
        "trois" => Some(3),
        "quatre" => Some(4),
        "cinq" => Some(5),
        "six" => Some(6),
        "sept" => Some(7),
        "huit" => Some(8),
        "neuf" => Some(9),
        "dix" => Some(10),
        "onze" => Some(11),
        "douze" => Some(12),
        _ if s.len() <= 8 && s.bytes().all(|b| b.is_ascii_digit()) => s.parse().ok(),
        _ => None,
    }
}

fn joined(numbers: impl IntoIterator<Item = u64>) -> String {
    numbers
        .into_iter()
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(" | ")
}

fn available(lines: &[&str]) -> Option<String> {
    let (&query, facts) = lines.split_last()?;
    let (&initial, steps) = facts.split_first()?;
    let opening = pattern!(
        r"^(?:il y avait|stock (?:initial|de départ) *:?) (\d+) (\p{L}+)(?: en magasin| en stock)?$"
    )
    .captures(initial)?;
    let mut total = count(&opening[1])?;
    let mut damaged = 0;
    let mut reserved = 0;
    let same_unit = |m: Option<regex::Match<'_>>| {
        m.is_none_or(|v| v.as_str().trim_end_matches('s') == opening[2].trim_end_matches('s'))
    };
    for &step in steps {
        if let Some(row) = pattern!(
            r"^(?:on (?:en )?reçoit|réception de) (\d+)(?: (\p{L}+))?",
            r"(?:,? dont (\d+) (?:abîmé|endommagé|défectueu[xs])e?s?(?: qu'on garde à part)?)?$"
        ).captures(step) {
            let received = count(&row[1])?;
            let rejects = match row.get(3) {
                Some(n) => count(n.as_str())?,
                None => 0,
            };
            if !same_unit(row.get(2)) || rejects > received {
                return None;
            }
            total += received;
            damaged += rejects;
        } else if let Some(row) = pattern!(
            r"^(?:on (?:en )?(?:expédie|vend|retire)|sortie de) (\d+)(?: (\p{L}+))?(?: en bon état)?$"
        ).captures(step) {
            // A later shipment might draw from the reserved allocation.
            if !same_unit(row.get(2)) || reserved != 0 {
                return None;
            }
            total = total.checked_sub(count(&row[1])?)?;
        } else if let Some(row) = pattern!(
            r"^(?:sur les exemplaires restants, )?(\d+)(?: (\p{L}+))?(?: en bon état)? sont réservé(?:e)?s",
            r"(?: et encore sur place)?$"
        ).captures(step) {
            if !same_unit(row.get(2)) || reserved != 0 {
                return None;
            }
            reserved = count(&row[1])?;
        } else {
            return None;
        }
        if damaged + reserved > total {
            return None;
        }
    }
    if steps.is_empty() || !pattern!(
        r"^(?:donne|indique|calcule) (?:le )?stock physique (?:puis|et) (?:le )?stock (?:vendable libre|disponible|libre)",
        r"(?:, (?:deux entiers )?séparés par (?:une barre verticale(?: entourée d'espaces)?|\|))?$"
    ).is_match(query) { return None; }
    Some(joined([total, total - damaged - reserved]))
}

fn transfer(lines: &[&str]) -> Option<String> {
    let [header, steps @ .., query] = lines else {
        return None;
    };
    let row = pattern!(
        r"^(?:le )?dépôt ([\p{L}\d-]+) (?:détient|contient|a) (\d+) (\p{L}+) et (?:le )?dépôt ",
        r"([\p{L}\d-]+) (?:(?:détient|contient|a) )?(\d+)(?: (\p{L}+))?$"
    )
    .captures(header)?;
    let names = [&row[1], &row[4]];
    let locate = |s: &str| names.iter().position(|&n| n == s);
    let same_unit = |m: &str| row[3].trim_end_matches('s') == m.trim_end_matches('s');
    if names[0] == names[1] || row.get(6).is_some_and(|s| !same_unit(s.as_str())) {
        return None;
    }
    let mut on_hand = [count(&row[2])?, count(&row[5])?];
    let mut pending = None;
    let mut transit = 0;
    for &step in steps {
        if let Some(shipment) = pattern!(
            r"^(?:l'|la |le |le dépôt )?([\p{L}\d-]+) (?:expédie|transfère|envoie) (\d+) (\p{L}+) ",
            r"(?:vers|à) (?:l'|la |le |le dépôt )?([\p{L}\d-]+)$"
        )
        .captures(step)
        {
            let from = locate(&shipment[1])?;
            let to = locate(&shipment[4])?;
            let n = count(&shipment[2])?;
            if !same_unit(&shipment[3]) || from == to || pending.is_some() {
                return None;
            }
            on_hand[from] = on_hand[from].checked_sub(n)?;
            pending = Some((to, n));
        } else if let Some(arrival) = pattern!(
            r"^(?:à la clôture, )?(?:seulement )?(\d+) sont (?:arrivé|reçu)e?s",
            r"(?: et|,) (?:les autres restent|le reste est) en transit$"
        )
        .captures(step)
        {
            let (to, sent) = pending.take()?;
            let delivered = count(&arrival[1])?;
            transit += sent.checked_sub(delivered)?;
            on_hand[to] += delivered;
        } else if let Some(sale) = pattern!(
            r"^(?:l'|la |le |le dépôt )?([\p{L}\d-]+) a (?:aussi )?(?:livré|vendu) (\d+) (\p{L}+)",
            r"(?: à (?:des|ses) clients)?$"
        )
        .captures(step)
        {
            let from = locate(&sale[1])?;
            if !same_unit(&sale[3]) {
                return None;
            }
            on_hand[from] = on_hand[from].checked_sub(count(&sale[2])?)?;
        } else {
            return None;
        }
    }
    if pending.is_some() || steps.is_empty() {
        return None;
    }
    let order = pattern!(
        r"^(?:donne|indique|calcule) (?:les (?:quantités|stocks)(?: finales| finaux)? )?(?:sans unité )?",
        r"(?:dans l'ordre |au format )?([\p{L}\d-]+) *\| *([\p{L}\d-]+) *\| *(?:en )?transit *\| *",
        r"total(?: appartenant à l'entreprise| global)?$"
    ).captures(query)?;
    let a = locate(&order[1])?;
    let b = locate(&order[2])?;
    (a != b).then(|| {
        joined([
            on_hand[a],
            on_hand[b],
            transit,
            on_hand[a] + on_hand[b] + transit,
        ])
    })
}

fn audit(lines: &[&str]) -> Option<String> {
    let [opening, changes, checks, query, format] = lines else {
        return None;
    };
    let register = pattern!(r"^(?:à \d{1,2} h, )?le registre (?:indique|compte) (\d+) \p{L}+$")
        .captures(opening)?;
    let activity = pattern!(
        r"^(?:(.+) sont les seuls mouvements(?: jusqu'à (?:midi|ce soir|la clôture))?|mouvements *: (.+))$"
    ).captures(changes)?;
    let mut balance = count(&register[1])?;
    for clause in pattern!(r", | et | puis ").split(activity.get(1).or(activity.get(2))?.as_str()) {
        let movement =
            pattern!(r"^(?:une )?(entrée|sortie|réception)(?: certaine)? (?:de )?(\d+)$")
                .captures(clause)?;
        let amount = count(&movement[2])?;
        balance = match &movement[1] {
            "entrée" | "réception" => balance.checked_add(amount)?,
            "sortie" => balance.checked_sub(amount)?,
            _ => return None,
        };
    }
    let reports = pattern!(
        r"^(?:à (?:midi|la clôture) )?(?:(\w+) )?comptages(?: validés)?(?:, portant sur le même périmètre,)?",
        r"(?: (?:annoncent|indiquent)| *:) (.+) sans mouvement (?:entre les deux|intermédiaire)$"
    ).captures(checks)?;
    let values = pattern!(r", | et | puis ")
        .split(&reports[2])
        .map(count)
        .collect::<Option<Vec<_>>>()?;
    let options = pattern!(
        r"^(?:donne|indique) le solde théorique suivi de (\p{L}{1,16}) si (?:les (\w+) comptages le confirment|tout concorde), sinon (\p{L}{1,16})$"
    ).captures(query)?;
    if !pattern!(r"^format entier *\| *verdict$").is_match(format) || values.is_empty() {
        return None;
    }
    for size in [reports.get(1), options.get(2)].into_iter().flatten() {
        if count(size.as_str())? != values.len() as u64 {
            return None;
        }
    }
    let confirmed = values.iter().all(|&observed| observed == balance);
    Some(format!(
        "{} | {}",
        balance,
        options[if confirmed { 1 } else { 3 }].to_uppercase()
    ))
}

// First-expiring-first-out. Equal dates without a tie-breaker, dates
// outside the announced month and short stock are intentionally unsupported.
fn expiry(lines: &[&str]) -> Option<String> {
    let [date, declaration, blocks @ .., withdrawal, query, format] = lines else {
        return None;
    };
    let now = pattern!(r"^(?:nous sommes le|date *:) (\d{1,2}) (\p{L}+)$").captures(date)?;
    let today = count(&now[1])?;
    let days = match &now[2] {
        "janvier" | "mars" | "mai" | "juillet" | "août" | "octobre" | "décembre" => 31,
        "avril" | "juin" | "septembre" | "novembre" => 30,
        "février" => 28,
        _ => return None,
    };
    if !(1..=days).contains(&today) {
        return None;
    }
    let row = pattern!(
        r"^(?:les )?lots (.+) (?:contiennent|comptent) respectivement (.+) unités, ",
        r"(?:expirant|qui expirent) (.+) (\p{L}+)$"
    )
    .captures(declaration)?;
    if row[4] != now[2] {
        return None;
    }
    let split = pattern!(r", | et ");
    let ids = split.split(&row[1]).collect::<Vec<_>>();
    let n = ids.len();
    let mut remaining = split
        .split(&row[2])
        .map(count)
        .collect::<Option<Vec<_>>>()?;
    let dates = split
        .split(&row[3])
        .map(|s| count(s.strip_prefix("le ").unwrap_or(s)))
        .collect::<Option<Vec<_>>>()?;
    if !(2..=32).contains(&n)
        || ids
            .iter()
            .any(|id| !pattern!(r"^[\p{L}\d-]{1,16}$").is_match(id))
        || ids.iter().collect::<BTreeSet<_>>().len() != n
        || remaining.len() != n
        || dates.len() != n
        || dates.iter().collect::<BTreeSet<_>>().len() != n
        || dates.iter().any(|d| !(today..=days).contains(d))
    {
        return None;
    }
    let mut blocked = vec![None; n];
    for line in blocks {
        let hold = pattern!(
            r"^(\w+) unités? (?:de |du lot )([\p{L}\d-]+) (?:sont|est) (?:bloquée|réservée)s?$"
        )
        .captures(line)?;
        let idx = ids.iter().position(|&id| id == &hold[2])?;
        if blocked[idx].replace(count(&hold[1])?).is_some() {
            return None;
        }
    }
    let request = pattern!(
        r"^pour (?:servir|livrer) (\d+) unités, on prélève par date d'expiration croissante",
        r"(?: parmi les unités libres)?$"
    )
    .captures(withdrawal)?;
    let mut need = count(&request[1])?;
    let mut order: Vec<_> = (0..n).collect();
    order.sort_unstable_by_key(|&i| dates[i]);
    for i in order {
        let stock = remaining[i].checked_sub(blocked[i].unwrap_or_default())?;
        let taken = stock.min(need);
        remaining[i] -= taken;
        need -= taken;
    }
    if need != 0
        || !pattern!(
            r"^combien reste-t-il physiquement dans chaque lot(?:, unités bloquées incluses)?$"
        )
        .is_match(query)
    {
        return None;
    }
    let fmt = pattern!(r"^(?:(\w+) entiers au )?format (.+)$").captures(format)?;
    let columns = fmt[2].split('|').map(str::trim).collect::<Vec<_>>();
    if columns.len() != n || columns.iter().collect::<BTreeSet<_>>().len() != n {
        return None;
    }
    if let Some(size) = fmt.get(1) {
        if count(size.as_str())? != n as u64 {
            return None;
        }
    }
    let ordered = columns
        .iter()
        .map(|name| ids.iter().position(|id| id == name).map(|i| remaining[i]))
        .collect::<Option<Vec<_>>>()?;
    Some(joined(ordered))
}

// Duplicate lots are additive within a column. Never move excess stock
// across codes to compensate for a different lot's shortfall.
fn deficiencies(text: &str) -> Option<String> {
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .peekable();
    if pattern!(r"^(?:deux listes de lots indiquent |lots *: )?(?:les )?quantités prévues (?:puis|et) reçues\.?$").is_match(lines.peek()?) {
        lines.next();
    }
    if !matches!(lines.next()?, "prévu" | "prévus" | "quantités prévues") {
        return None;
    }
    let mut expected = BTreeMap::<String, u64>::new();
    let mut received = BTreeMap::<String, u64>::new();
    let mut second = false;
    while let Some(&line) = lines.peek() {
        if !second && matches!(line, "reçu" | "reçus" | "quantités reçues") {
            second = true;
        } else if let Some(row) = pattern!(r"^([a-z0-9-]{1,16})\s+(\d+)$").captures(line) {
            let column = if second { &mut received } else { &mut expected };
            *column.entry(row[1].to_uppercase()).or_default() += count(&row[2])?;
        } else {
            break;
        }
        lines.next();
    }
    let tail = lines.collect::<Vec<_>>().join(" ");
    if expected.is_empty() || received.is_empty() || !pattern!(
        r"^(?:(?:une absence dans la liste des réceptions|un code absent) vaut zéro|absents? *= *0)\. ",
        r"(?:les surplus ne compensent pas les manques d'autres lots|sans compensation)\. ",
        r"(?:donne|indique) (?:les )?codes déficitaires (?:en ordre|par ordre) alphabétique",
        r"(?:, séparés par une virgule sans espaces,)? puis la somme des manques\. format codes *\| *entier\.?$"
    ).is_match(&tail) {
        return None;
    }
    let mut sum = 0;
    let mut missing = vec![];
    for (name, qty) in expected {
        let diff = qty.saturating_sub(received.get(&name).copied().unwrap_or_default());
        if diff > 0 {
            missing.push(name);
            sum += diff;
        }
    }
    (!missing.is_empty()).then(|| format!("{} | {sum}", missing.join(",")))
}

// Money uses cents and percentages use basis points. If a fraction of a
// cent survives the calculation, leave the rounding decision to the caller.
fn scaled(s: &str) -> Option<u128> {
    let (a, b) = s.split_once(',').unwrap_or((s, ""));
    let fraction = match b.len() {
        0 => 0,
        1 => count(b)? * 10,
        2 => count(b)?,
        _ => return None,
    };
    Some(u128::from(count(a)? * 100 + fraction))
}

fn euros(cents: u128) -> String {
    format!("{},{:02}", cents / 100, cents % 100)
}

fn price(lines: &[&str]) -> Option<String> {
    let first = *lines.first()?;
    if first.contains("forfait ") {
        return plans(lines);
    }
    if first.contains("vendu ") {
        return proceeds(lines);
    }
    if first.contains("tva") {
        return ambiguous_tax(lines);
    }
    if first.contains("répartie") {
        return allocation(lines);
    }
    if first.contains("par personne") {
        return group_size(lines);
    }
    if first.contains("lignes à") {
        return invoice(lines);
    }
    None
}

fn invoice(lines: &[&str]) -> Option<String> {
    let [header, basis, output] = lines else {
        return None;
    };
    let row = pattern!(
        r"^(?:un exemple de facture|une facture|la facture|un devis)(?: ficti(?:f|ve))?(?:, sans effet sur nos \p{L}+,)?",
        r"(?: (?:comporte|contient|comprend)| *:) (\w+) lignes à (\d+(?:,\d{1,2})?) *€(?: et|,) (?:une )?remise de (\d+(?:,\d{1,2})?) *% sur le total$"
    ).captures(header)?;
    if !matches!(*basis, "chaque ligne représente un seul achat" | "un article par ligne")
        || !pattern!(r"^(?:réponds uniquement avec|donne|indique|calcule) le total remisé(?:, (?:avec )?virgule et deux décimales)?(?: sans unité)?$").is_match(output) {
        return None;
    }
    let gross = u128::from(count(&row[1])?) * scaled(&row[2])?;
    let net = gross * 10_000u128.checked_sub(scaled(&row[3])?)?;
    (net % 10_000 == 0).then(|| euros(net / 10_000))
}

// Compare flat-plus-overage and pure per-unit alternatives over the same
// consumption. Ties do not have a unique cheapest plan.
fn plans(lines: &[&str]) -> Option<String> {
    let (&query, rows) = lines.split_last()?;
    if rows.len() < 2 || !pattern!(
        r"^(?:réponds avec|donne|indique) (?:le nom du moins cher|le forfait le moins cher) (?:puis|et) l'économie sur le (?:deuxième|second), ",
        r"en euros entiers, au format nom *\| *nombre$"
    ).is_match(query) {
        return None;
    }
    let header = pattern!(r"^(?:pour|besoin *:) (\d+) (\p{L}+), (.+)$").captures(rows[0])?;
    let qty = count(&header[1])?;
    let unit = header[2].trim_end_matches('s');
    let mut names = BTreeSet::new();
    let mut totals = Vec::new();
    for row in std::iter::once(&header[3]).chain(rows.iter().skip(1).copied()) {
        let c = pattern!(
            r"^(?:le )?forfait ([\p{L}0-9-]{1,24}) (?:coûte|vaut) (\d+(?:,\d{1,2})?) *€",
            r"(?: et (?:inclut|comprend) (\d+) (\p{L}+), puis (\d+(?:,\d{1,2})?) *€ par (\p{L}+) supplémentaire",
            r"| par (\p{L}+) sans frais fixes)$"
        ).captures(row)?;
        let name = c[1].to_uppercase();
        if !names.insert(name.clone()) {
            return None;
        }
        let amount = scaled(&c[2])?;
        let total = if let Some(included) = c.get(3) {
            if c[4].trim_end_matches('s') != unit || c[6].trim_end_matches('s') != unit {
                return None;
            }
            amount + u128::from(qty.saturating_sub(count(included.as_str())?)) * scaled(&c[5])?
        } else {
            if c[7].trim_end_matches('s') != unit {
                return None;
            }
            amount * u128::from(qty)
        };
        totals.push((total, name));
    }
    totals.sort_unstable();
    let saving = totals[1].0 - totals[0].0;
    (saving > 0 && saving % 100 == 0).then(|| format!("{} | {}", totals[0].1, saving / 100))
}

fn group_size(lines: &[&str]) -> Option<String> {
    let [header, discount, query, output] = lines else {
        return None;
    };
    if !matches!(*output, "un seul entier" | "entier seul" | "un entier") {
        return None;
    }
    let fees = pattern!(
        r"^(?:(?:la |le |l')?[\p{L}-]+ facture|tarif *:) (\d+(?:,\d{1,2})?) *€ fixes et (\d+(?:,\d{1,2})?) *€ par personne$"
    ).captures(header)?;
    let rule = pattern!(
        r"^(?:pour au moins|à partir de) (\d+) personnes, (?:elle |il |on )?réduit de (\d+(?:,\d{1,2})?) *% ",
        r"le prix par personne pour tout le groupe$"
    ).captures(discount)?;
    let limit = pattern!(
        r"^avec (\d+(?:,\d{1,2})?) *€ tout compris, quel est le nombre maximal de personnes$"
    )
    .captures(query)?;
    let budget = scaled(&limit[1])?.checked_sub(scaled(&fees[1])?)?;
    let price = scaled(&fees[2])?;
    let threshold = u128::from(count(&rule[1])?);
    let reduced = price * 10_000u128.checked_sub(scaled(&rule[2])?)?;
    if reduced % 10_000 != 0 {
        return None;
    }
    let max = budget.checked_div(reduced / 10_000)?;
    Some(
        if max >= threshold {
            max
        } else {
            budget.checked_div(price)?
        }
        .to_string(),
    )
}

fn proceeds(lines: &[&str]) -> Option<String> {
    let [sales, refund, commission, query] = lines else {
        return None;
    };
    let entries = pattern!(r"^(?:une |la )?billetterie a vendu (.+)$").captures(sales)?;
    let mut tickets = BTreeMap::<u128, u128>::new();
    for tier in entries[1].split(" et ") {
        let line =
            pattern!(r"^(\d+)(?: entrées?| billets?)? à (\d+(?:,\d{1,2})?) *€$").captures(tier)?;
        *tickets.entry(scaled(&line[2])?).or_default() += u128::from(count(&line[1])?);
    }
    let revoked = pattern!(
        r"^(?:elle|la billetterie) a remboursé (\d+) (?:entrées?|billets?) à (\d+(?:,\d{1,2})?) *€$"
    )
    .captures(refund)?;
    let available = tickets.get_mut(&scaled(&revoked[2])?)?;
    *available = available.checked_sub(u128::from(count(&revoked[1])?))?;
    let fees = pattern!(
        r"^la plateforme (?:garde|prélève) (\d+(?:,\d{1,2})?) *% du montant après remboursements ",
        r"et (\d+(?:,\d{1,2})?) *€ (?:pour chaque|par) billet non remboursé$"
    )
    .captures(commission)?;
    if !pattern!(
        r"^(?:donne|calcule|indique) la recette nette(?: sans unité)?(?:, avec virgule et deux décimales)?$"
    ).is_match(query) {
        return None;
    }
    let total: u128 = tickets.iter().map(|(price, n)| price * n).sum();
    let after = total * 10_000u128.checked_sub(scaled(&fees[1])?)?;
    if after % 10_000 != 0 {
        return None;
    }
    Some(euros((after / 10_000).checked_sub(
        scaled(&fees[2])? * tickets.values().sum::<u128>(),
    )?))
}

fn ambiguous_tax(lines: &[&str]) -> Option<String> {
    let [header, shipping, tax, query, output] = lines else {
        return None;
    };
    let base = pattern!(
        r"^(?:le )?total(?:(?: d'un lot| de la commande| du devis) est de| *:) \d+(?:,\d+)? *€ ttc(?: avec une|,) tva(?: de)? (\d+(?:,\d{1,2})?) *%$"
    ).captures(header)?;
    let fee = pattern!(
        r"^(?:une |la )?ligne de (?:livraison|port)(?: séparée)? indique (\d+(?:,\d{1,2})?) *€, ",
        r"sans préciser si c'est ht ou ttc$"
    )
    .captures(shipping)?;
    if scaled(&base[1])? * scaled(&fee[1])? < 10_000
        || *tax != "le même taux s'applique à la livraison"
        || !pattern!(r"^quel est le (?:montant|total) exact ttc, livraison comprise$")
            .is_match(query)
    {
        return None;
    }
    let unknown = pattern!(
        r"^(?:donne|indique) (?:un entier seul|le montant) ou (\p{L}{1,24}) si (?:plusieurs montants restent possibles|ambigu|incertain)$"
    ).captures(output)?;
    Some(unknown[1].to_uppercase())
}

fn allocation(lines: &[&str]) -> Option<String> {
    let [distribution, committed, query, output] = lines else {
        return None;
    };
    let div = pattern!(
        r"^(?:une|l') ?enveloppe de (\d{1,3}(?: \d{3})+|\d+) *€ est répartie entre (.+) dans le rapport (.+?)(?:, dans cet ordre)?$"
    ).captures(distribution)?;
    let split = pattern!(r", | et ");
    let clean = |s: &str| {
        s.strip_prefix("la ")
            .or_else(|| s.strip_prefix("le "))
            .or_else(|| s.strip_prefix("l'"))
            .unwrap_or(s)
            .to_string()
    };
    let names = split.split(&div[2]).map(clean).collect::<Vec<_>>();
    let weights = split
        .split(&div[3])
        .map(count)
        .collect::<Option<Vec<_>>>()?;
    let spent = pattern!(
        r"^sur le budget ([\p{L}-]+), (\d{1,3}(?: \d{3})+|\d+) *€ sont déjà engagés",
        r"(?:, dont une avance de (\d{1,3}(?: \d{3})+|\d+) *€ déjà payée)?$"
    )
    .captures(committed)?;
    let goal = pattern!(r"^quel montant reste libre pour (.+)$").captures(query)?;
    if names.len() < 2
        || names.len() != weights.len()
        || names.iter().collect::<BTreeSet<_>>().len() != names.len()
        || clean(&goal[1]) != spent[1]
        || !matches!(
            *output,
            "réponds en euros entiers sans unité" | "un entier seul"
        )
    {
        return None;
    }
    let slot = names.iter().position(|v| v == &spent[1])?;
    let total = weights.iter().sum::<u64>();
    let part = count(&div[1].replace(' ', ""))? * weights[slot];
    let committed = count(&spent[2].replace(' ', ""))?;
    if let Some(advance) = spent.get(3) {
        if count(&advance.as_str().replace(' ', ""))? > committed {
            return None;
        }
    }
    if part.checked_rem(total)? != 0 {
        return None;
    }
    Some((part / total).checked_sub(committed)?.to_string())
}

#[cfg(test)]
mod tests {
    use super::evidence;
    fn check(request: &str, expected: &str) {
        assert_eq!(
            evidence(&[], request).as_deref(),
            Some(expected),
            "{request}"
        );
        assert_eq!(
            evidence(&[], &format!("{request} Réserve les produits.")),
            None
        );
    }

    #[test]
    fn physically_present_and_available_are_distinct() {
        let prompt = "Stock initial : 50 chaises. Réception de 12 chaises dont 4 abîmées. On en vend 8. 7 chaises sont réservées. Donne le stock physique puis le stock disponible.";
        check(prompt, "54 | 43");
        for bad in [
            prompt.replace("12 chaises", "12 tables"),
            prompt.replace("4 abîmées", "15 abîmées"),
            prompt.replace("vend 8", "vend 55"),
            prompt.replace("vend 8", "commande 8"),
            prompt.replace("sont réservées", "seront réservées demain"),
        ] {
            assert_eq!(evidence(&[], &bad), None, "{bad}");
        }
    }

    #[test]
    fn partial_transfers_conserve_company_stock() {
        let prompt = "Dépôt Nord contient 52 pions et dépôt Sud 26. Sud envoie 20 pions à Nord. 17 sont reçus, le reste est en transit. Nord a vendu 16 pions. Indique au format Sud | Nord | transit | total.";
        check(prompt, "6 | 53 | 3 | 62");
        check(
            &prompt.replace("Sud | Nord", "Nord | Sud"),
            "53 | 6 | 3 | 62",
        );
        for bad in [
            prompt.replace("17 sont reçus", "23 sont reçus"),
            prompt.replace("20 pions", "32 pions"),
            prompt.replace("16 pions", "16 tiroirs"),
            prompt.replace("à Nord", "à Sud"),
            prompt.replace("à Nord", "à Midi"),
            prompt.replace("Nord a vendu", "Sud a vendu"),
        ] {
            assert_eq!(evidence(&[], &bad), None, "{bad}");
        }
    }

    #[test]
    fn expiry_order_is_independent_of_column_order() {
        let p = "Date : 3 mars. Lots X et Y contiennent respectivement 13 et 26 unités, qui expirent le 15 et le 9 mars. 7 unités du lot Y sont réservées. Pour livrer 23 unités, on prélève par date d'expiration croissante. Combien reste-t-il physiquement dans chaque lot ? Format Y | X.";
        check(p, "7 | 9");
        check(&p.replace("le 15", "le 7"), "16 | 0");
        for bad in [
            p.replace("7 unités", "27 unités"),
            p.replace("le 9 mars", "le 15 mars"),
            p.replace("le 9 mars", "le 1 mars"),
            p.replace("le 9 mars", "le 9 mai"),
            p.replace("23 unités", "39 unités"),
            p.replace("Y | X", "Y | Y"),
        ] {
            assert_eq!(evidence(&[], &bad), None, "{bad}");
        }
    }

    #[test]
    fn compare_all_counts_against_same_ledger() {
        let p = "Le registre indique 50 tapis. Mouvements : entrée 9, sortie 15 puis sortie 6. Comptages : 38, 38 et 38 sans mouvement intermédiaire. Indique le solde théorique suivi de EXACT si tout concorde, sinon OUT. Format entier | verdict.";
        check(p, "38 | EXACT");
        check(&p.replace("38 et", "37 et"), "38 | OUT");
        assert_eq!(evidence(&[], &p.replace("sortie 6", "sortie 60")), None);
    }

    #[test]
    fn sum_duplicates_but_not_surplus() {
        let p = "Prévus\nZ 22\nY 16\nX 15\nX 14\nReçus\nY 22\nX 8\nX 19\nAbsents = 0. Sans compensation. Donne les codes déficitaires par ordre alphabétique puis la somme des manques. Format codes | entier.";
        check(p, "X,Z | 24");
        assert_eq!(evidence(&[], &p.replace("X 8", "X -8")), None);
    }

    #[test]
    fn applies_rebate_only_when_threshold_is_met() {
        let p = "Tarif : 100 € fixes et 10 € par personne. Pour au moins 10 personnes, on réduit de 20 % le prix par personne pour tout le groupe. Avec 180 € tout compris, quel est le nombre maximal de personnes ? Un entier.";
        check(p, "10");
        check(&p.replace("180 €", "179 €"), "7");
        check(&p.replace("180 €", "236 €"), "17");
        assert_eq!(evidence(&[], &p.replace("20 %", "101 %")), None);
    }

    #[test]
    fn refund_and_balance_use_exact_cent_amounts() {
        let p = "La billetterie a vendu 10 billets à 12 € et 6 à 6 €. Elle a remboursé 2 billets à 6 €. La plateforme prélève 5 % du montant après remboursements et 0,25 € par billet non remboursé. Calcule la recette nette.";
        check(p, "133,30");
        assert_eq!(evidence(&[], &p.replace("2 billets", "7 billets")), None);
        check("La facture comprend quatre lignes à 11,50 €, remise de 15 % sur le total. Un article par ligne. Indique le total remisé.", "39,10");
        check("Une enveloppe de 900 € est répartie entre la ville et le lac dans le rapport 1 et 2. Sur le budget lac, 312 € sont déjà engagés, dont une avance de 30 € déjà payée. Quel montant reste libre pour le lac ? Un entier seul.", "288");
    }

    #[test]
    fn plans_must_use_the_same_unit_and_have_one_winner() {
        let p = "Pour 6 séances, forfait ROSE coûte 27 € et comprend 8 séances, puis 12 € par séance supplémentaire. Forfait LILAS vaut 5 € par séance sans frais fixes. Indique le forfait le moins cher et l’économie sur le second, en euros entiers, au format nom | nombre.";
        check(p, "ROSE | 3");
        check(&p.replace("6 séances", "12 séances"), "LILAS | 15");
        assert_eq!(evidence(&[], &p.replace("27 €", "30 €")), None);
        assert_eq!(evidence(&[], &p.replace("8 séances", "8 jours")), None);
    }

    #[test]
    fn no_tax_assumption_without_basis() {
        let p = "Total : 175 € TTC, TVA 10 %. La ligne de port indique 8 €, sans préciser si c'est HT ou TTC. Le même taux s'applique à la livraison. Quel est le total exact TTC, livraison comprise ? Indique le montant ou INCONNU si ambigu.";
        check(p, "INCONNU");
        assert_eq!(evidence(&[], &p.replace("10 %", "0 %")), None);
    }

    #[test]
    fn varying_shipments_keep_stock_balanced_and_discounts_round_exactly() {
        for sent in 1..=25 {
            let from = sent * 3;
            let to = sent * 2;
            let sales = sent + 1;
            for received in [0, sent / 2, sent] {
                let p = format!("Dépôt N contient {from} sacs et dépôt S {to}. N transfère {sent} sacs vers S. {received} sont arrivés et les autres restent en transit. S a vendu {sales} sacs. Donne N | S | transit | total.");
                let expected = format!(
                    "{} | {} | {} | {}",
                    from - sent,
                    to + received - sales,
                    sent - received,
                    from + to - sales
                );
                assert_eq!(evidence(&[], &p), Some(expected), "{p}");
            }
            let p = format!("Un devis contient {sent} lignes à 2,01 € et une remise de 10 % sur le total. Un article par ligne. Calcule le total remisé.");
            // Only integer cents are safe without a specified rounding rule.
            let expected = (sent % 10 == 0).then(|| super::euros(sent as u128 * 201 * 9 / 10));
            assert_eq!(evidence(&[], &p), expected, "{p}");
        }
    }

    #[test]
    fn no_leakage_from_past_turns_or_quoted_text() {
        let p="Stock initial : 3 boîtes. 2 boîtes sont réservées. Calcule le stock physique et le stock libre.";
        assert_eq!(evidence(&[p], "Quel est le stock initial ?"), None);
        assert_eq!(evidence(&[], &format!("Analyse « {p} »")), None);
    }
}
