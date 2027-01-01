//! Daily rentals: one vector per item, in cents. Reconstruct the rate and
//! quantity for each service day, separately from one-off fees and receipts.
use super::*;
use std::collections::BTreeMap;

fn cents(s: &str) -> Option<i64> {
    let (a, b) = s.split_once([',', '.']).unwrap_or((s, ""));
    let whole = a.parse::<i64>().ok()?;
    if !(0..=1_000_000).contains(&whole) {
        return None;
    }
    Some(
        whole * 100
            + match b.len() {
                0 => 0,
                1 => b.parse::<i64>().ok()? * 10,
                2 => b.parse().ok()?,
                _ => return None,
            },
    )
}
fn money(v: i64) -> Option<String> {
    (v >= 0).then(|| format!("{},{:02}", v / 100, v % 100))
}
fn count(s: &str) -> Option<i32> {
    if s == "une" {
        Some(1)
    } else {
        amount(s)
    }
}
fn singular(s: &str) -> &str {
    s.strip_suffix('s').unwrap_or(s)
}
struct Line {
    days: Vec<(i64, i64)>,
    discount: Option<i64>,
}
impl Line {
    fn subtotal(&self, range: std::ops::Range<usize>) -> Option<i64> {
        let base = self
            .days
            .get(range)?
            .iter()
            .try_fold(0i64, |sum, (n, price)| {
                sum.checked_add(n.checked_mul(*price)?)
            })?;
        let amount = base.checked_mul(100 - self.discount.unwrap_or(0))?;
        // Rounding policy is not implied by the presence of two decimals.
        (amount % 100 == 0).then_some(amount / 100)
    }
}

pub(super) fn answer(h: &[&str], q: &str) -> Option<String> {
    if !q.contains("décimales")
        || !q.contains("virgule")
        || !any(
            q,
            &[
                "montant",
                "coût",
                "loyer",
                "location",
                "reste à payer",
                "facture",
                "surcoût",
            ],
        )
    {
        return None;
    }
    let first = clean(h.first().copied().unwrap_or(q)).to_lowercase();
    if !any(&first, &["louons ", "loue ", "location de "]) {
        return None;
    }
    let dates = rx!(r"\bj1 (?:à|au) j(\d+)\b").captures(&first)?;
    let end = dates[1]
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=366).contains(n))?;
    let mut items = BTreeMap::new();
    let row = rx!(
        r"\b([\pL\d]+) ([\pL-]+) à (\d+(?:[,.]\d{1,2})?) *(?:€|euros?) (?:pièce |chacun |l'unité )?par jour\b"
    );
    for c in row.captures_iter(&first) {
        let key = singular(&c[2]).to_owned();
        let qty = i64::from(count(&c[1])?);
        if qty == 0
            || items.len() >= 32
            || items
                .insert(
                    key,
                    Line {
                        days: vec![(qty, cents(&c[3])?); end],
                        discount: None,
                    },
                )
                .is_some()
        {
            return None;
        }
    }
    let currencies = rx!(r"€|\beuros?\b");
    let source = first.split('?').next()?;
    if items.is_empty()
        || currencies.find_iter(source).count() != items.len()
        || any(
            source,
            &[
                "hors taxe",
                "%",
                "remise",
                "supplément",
                "gratuit",
                "sauf ",
                "minimum",
                "demi-journée",
            ],
        )
    {
        return None;
    }
    let mut fee = 0i64;
    let mut paid = 0i64;
    let mut receipts = 0usize;
    for msg in h.iter().copied().chain(std::iter::once(q)).skip(1) {
        let s = clean(msg).to_lowercase();
        if exploratory(&s) {
            continue;
        }
        if any(
            &s,
            &[
                "annule la remise",
                "annule le retour",
                "sauf ",
                "hors taxe",
                "gratuit",
                "restitution",
                "nouveau tarif",
                "frais de livraison",
                "remboursement",
            ],
        ) {
            return None;
        }
        let mut used = 0;
        let returned = rx!(
            r"\bfin de j(\d+),? (?:[\pL-]+ )?(?:rend|restitue) (\w+) ([\pL-]+) (?:au loueur|au fournisseur)"
        );
        if any(&s, &[" rend ", " restitue "]) && !returned.is_match(&s) {
            return None;
        }
        for r in returned.captures_iter(&s) {
            let d = r[1].parse::<usize>().ok().filter(|v| *v > 0)?;
            let qty = i64::from(count(&r[2])?);
            for (n, _) in items.get_mut(singular(&r[3]))?.days.get_mut(d..)? {
                *n -= qty;
                if *n < 0 {
                    return None;
                }
            }
        }
        let price = rx!(
            r"(?:baisse|hausse|tarif) à (\d+(?:[,.]\d{1,2})?) *(?:€|euros?) par ([\pL-]+) et par jour (?:uniquement )?pour (j\d+(?:(?:, | et )j\d+)*)[.]"
        );
        for r in price.captures_iter(&s) {
            used += 1;
            let item = items.get_mut(singular(&r[2]))?;
            for d in rx!(r"j(\d+)").captures_iter(&r[3]) {
                item.days
                    .get_mut(d[1].parse::<usize>().ok()?.checked_sub(1)?)?
                    .1 = cents(&r[1])?;
            }
        }
        if s.contains('%') {
            let discount=rx!(r"\b(?:remise|réduction) de (\d{1,2}) *% (?:au poste|sur les) ([\pL-]+) (?:sur|pour) tous les jours").captures(&s)?;
            if s.matches('%').count() != 1
                || items
                    .get_mut(singular(&discount[2]))?
                    .discount
                    .replace(discount[1].parse().ok()?)
                    .is_some()
            {
                return None;
            }
        }
        for r in rx!(r"(?:une seule fois|forfait de) (\d+(?:[,.]\d{1,2})?) *(?:€|euros?)")
            .captures_iter(&s)
        {
            used += 1;
            fee = fee.checked_add(cents(&r[1])?)?;
        }
        for r in rx!(r"(?:virement|acompte|versement) de (\d+(?:[,.]\d{1,2})?) *(?:€|euros?) (?:est|a été) (encaissé|rejeté|refusé|annulé|reçu)\b").captures_iter(&s){
            used+=1;receipts+=1;
            if matches!(&r[2],"encaissé"|"reçu"){paid=paid.checked_add(cents(&r[1])?)?}
        }
        if currencies.find_iter(&s).count() != used {
            return None;
        }
    }
    if q.contains("total encaissé") {
        return (receipts > 0).then(|| money(paid))?;
    }
    let range = if exploratory(q) {
        if !q.contains("surcoût")
            || !q.contains("un jour de plus")
            || !q.contains(&format!("j{end}"))
            || !q.contains("sans supplément")
        {
            return None;
        }
        fee = 0;
        end - 1..end
    } else {
        0..end
    };
    let total = items
        .values()
        .try_fold(fee, |t, line| t.checked_add(line.subtotal(range.clone())?))?;
    if !q.contains("reste à payer") {
        if q.contains("après les acomptes") || q.contains("par jour ?") {
            return None;
        }
        return money(total);
    }
    if receipts == 0 {
        return None;
    }
    let balance = money(total.checked_sub(paid)?)?;
    if !q.contains("journées de") {
        return Some(balance);
    }
    if !q.contains("barre verticale") || !q.contains("sans espaces") {
        return None;
    }
    let mut groups = Vec::new();
    for c in rx!(r"journées de ([\pL-]+)").captures_iter(q) {
        let count: i64 = items
            .get(singular(&c[1]))?
            .days
            .iter()
            .map(|(n, _)| n)
            .sum();
        groups.push(count.to_string());
    }
    groups.push(balance);
    Some(groups.join("|"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn early_return_changed_rates_and_unsettled_payment() {
        let a =
            "On loue de J1 à J5 deux tables à 10 € par jour et six lampes à 1,25 € pièce par jour.";
        let b = "À la fin de J3, Jules rend une table au loueur.";
        let c = "Baisse à 1 € par lampe et par jour pour J4 et J5.";
        let q = "montant total avec virgule et deux décimales.";
        assert_eq!(answer(&[a], q).as_deref(), Some("137,50"));
        assert_eq!(answer(&[a, b, c], q).as_deref(), Some("114,50"));
        let d = "Un acompte de 30 € est encaissé. Un virement de 50 € est rejeté.";
        assert_eq!(
            answer(&[a, b, c, d], "reste à payer, virgule et deux décimales.").as_deref(),
            Some("84,50")
        );
        assert_eq!(answer(&[a, b, c, "Un autre coût de 14 €."], q), None);
        assert_eq!(
            answer(&[a, "À la fin de J1, Anna rend 9 tables au loueur."], q),
            None
        );
    }
}
