//! Exact balances, in cents. Match whole clauses, check the scope of each
//! discount and decline when an intermediate rounding rule would be needed.
use super::{cents, LazyLock, Regex};

#[derive(Default)]
struct Invoice<'a> {
    goods: std::collections::BTreeMap<&'a str, u64>,
    discount: Option<(u64, Option<&'a str>)>,
    freight: Option<u64>,
    vat: Option<u64>,
    paid: u64,
}

fn rate(base: u64, basis_points: u64) -> Option<u64> {
    let value = base.checked_mul(basis_points)?;
    (value % 10000 == 0).then_some(value / 10000)
}

impl<'a> Invoice<'a> {
    fn add(&mut self, line: &'a str) -> Option<()> {
        static ITEM: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
            r"^(?:(?:(?:notre|ma|la) commande (?:comprend|contient)|commande *:|devis *:|",
            r"(?:on achète|nous achetons|j'achète)) )?",
            r"([1-9][0-9]*) ([\p{L}-]+) (?:à|x|×) ([0-9]+(?:,[0-9]{1,2})?) *(?:€|euros?) ht(?: (?:chacun|chacune|l'unité|pièce))?$")).unwrap()
        });
        static FEE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
            r"^(?:(?:le )?(?:port|transport)|(?:la )?livraison|(?:les )?frais de (?:port|livraison|transport))",
            r"(?: coûte(?:nt)?| vaut| est de| de| *:)? ([0-9]+(?:,[0-9]{1,2})?) *(?:€|euros?) ht$")).unwrap()
        });
        static DISCOUNT: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
            r"^(?:la )?(?:remise|réduction|ristourne)(?: de| *:)? ([0-9]+(?:,[0-9]{1,2})?) *%",
            r"(?: ne (?:porte|s'applique) que| (?:porte|s'applique)| uniquement)? sur (?:les |des |la |le |l')?([\p{L}-]+)$")).unwrap()
        });
        static VAT: LazyLock<Regex> =
            LazyLock::new(|| {
                Regex::new(concat!(
            r"^(?:la )?tva(?: de| *:)? ([0-9]+(?:,[0-9]{1,2})?) *%(?: (?:porte|s'applique))?",
            r" sur (?:le )?(?:tout|total|montant total)( après remise)?$")).unwrap()
            });
        static PAID: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
            r"^(?:nous avons (?:déjà )?(?:versé|payé|réglé)|j'ai (?:déjà )?(?:versé|payé|réglé)|",
            r"acompte(?: versé| payé)?(?: de| *:)?|avance(?: de| *:)?) ([0-9]+(?:,[0-9]{1,2})?) *(?:€|euros?) ttc$")).unwrap()
        });
        if let Some(m) = ITEM.captures(line) {
            let count = m[1].parse::<u64>().ok()?;
            let value = count.checked_mul(cents(&m[3])?)?;
            let sum = self.goods.entry(m.get(2)?.as_str()).or_default();
            *sum = sum.checked_add(value)?;
        } else if let Some(m) = FEE.captures(line) {
            self.freight
                .replace(cents(&m[1])?)
                .is_none()
                .then_some(())?;
        } else if let Some(m) = DISCOUNT.captures(line) {
            if self.discount.is_some() || self.vat.is_some() {
                return None;
            }
            let item = match m.get(2)?.as_str() {
                "articles" | "marchandises" | "produits" => None,
                key if self.goods.contains_key(key) => Some(key),
                _ => return None,
            };
            let percent = cents(&m[1])?;
            if percent > 10000 {
                return None;
            }
            self.discount = Some((percent, item));
        } else if let Some(m) = VAT.captures(line) {
            if m.get(2).is_some() && self.discount.is_none() {
                return None;
            }
            let vat = cents(&m[1])?;
            self.vat.replace(vat).is_none().then_some(())?;
        } else if let Some(m) = PAID.captures(line) {
            self.paid = self.paid.checked_add(cents(&m[1])?)?;
        } else {
            return None;
        }
        Some(())
    }
    fn balance(&self) -> Option<u64> {
        if self.goods.is_empty() {
            return None;
        }
        let mut total = self
            .goods
            .values()
            .copied()
            .try_fold(0u64, u64::checked_add)?;
        if let Some((percent, item)) = self.discount {
            let basis = match item {
                Some(key) => *self.goods.get(key)?,
                None => total,
            };
            total = total.checked_sub(rate(basis, percent)?)?;
        }
        total = total.checked_add(self.freight.unwrap_or(0))?;
        total
            .checked_add(rate(total, self.vat?)?)?
            .checked_sub(self.paid)
    }
}

pub(super) fn solve(text: &str) -> Option<String> {
    if !text.contains("tva") || !text.contains(" ht") {
        return None;
    }
    static ASK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^(?:combien reste-t-il à (?:payer|régler)|quel est le (?:solde|reste à payer|montant restant|montant dû)",
        r"(?: ttc)?|(?:donne|indique|calcule) le (?:solde|reste à payer)(?: ttc)?)$")).unwrap()
    });
    static STYLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^(?:(?:donne|indique|réponds)(?: seulement| uniquement)? (?:le montant|le nombre|en chiffres) )?",
        r"(?:sans (?:symbole|devise|unité)|en chiffres)(?:,? (?:avec )?(?:virgule et )?(?:deux|2) décimales)?$")).unwrap()
    });
    let mut clauses = text
        .trim_end_matches(['.', '?'])
        .split(['.', ';', '?'])
        .map(str::trim)
        .rev();
    let mut ask = clauses.next()?;
    let numeric = STYLE.is_match(ask);
    if numeric {
        ask = clauses.next()?
    }
    if !ASK.is_match(ask) {
        return None;
    }
    let mut invoice = Invoice::default();
    for clause in clauses.rev() {
        invoice.add(clause)?
    }
    let n = invoice.balance()?;
    Some(format!(
        "{},{:02}{}",
        n / 100,
        n % 100,
        if numeric { "" } else { " € TTC" }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn allow_freight_outside_discount() {
        let q = "ma commande contient 5 agrafes à 20,00 € ht. la réduction de 15 % ne porte que sur les agrafes. la livraison coûte 15 € ht. la tva de 10 % porte sur le tout après remise. j'ai versé 70 € ttc. combien reste-t-il à payer ? indique seulement le nombre sans unité, avec virgule et 2 décimales.";
        assert_eq!(solve(q).as_deref(), Some("40,00"));
        assert_eq!(solve(&q.replace("les agrafes", "les crayons")), None);
    }
    #[test]
    fn restrict_discount_scope_and_subtract_payments_after_tax() {
        let q="Commande : 3 blocs à 10 € HT. 4 stylos à 2,50 € HT. Remise de 10 % sur les blocs. Livraison : 3 € HT. TVA 5 % sur le total. Acompte de 9,30 € TTC. Quel est le solde TTC ?";
        assert_eq!(solve(&q.to_lowercase()).as_deref(), Some("32,70 € TTC"));
        let q = q
            .to_lowercase()
            .replace("sur les blocs", "sur les articles");
        assert_eq!(solve(&format!("{q} sans unité.")).as_deref(), Some("31,65"));
        for bad in [
            q.replace("les articles", "les livres"),
            q.replace("3 € ht", "3 € ttc"),
            q.replace("10 %", "101 %"),
            q.replace("10 €", "10,01 €"),
            format!("{q} Ajoute 3 euros."),
        ] {
            assert_eq!(solve(&bad), None, "{bad}")
        }
    }
}
