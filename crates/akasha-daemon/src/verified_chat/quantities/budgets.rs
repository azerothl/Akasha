//! Parse money into cents and rates into basis points. A role is assigned
//! once, independent of the order in which the operands were mentioned.
use super::*;

const FULL: i128 = 10_000;

#[derive(Default)]
struct Budget {
    capital: Option<i128>,
    monthly: Option<i128>,
    fixed: Option<i128>,
    unit: Option<i128>,
    sale: Option<i128>,
    profit: Option<i128>,
    reserve: Option<i128>,
    commission: Option<i128>,
    gross: Option<i128>,
    tax: Option<i128>,
    participation: Option<i128>,
}

fn period(facts: &str) -> Option<i128> {
    let mut periods = re!(r"\b([a-z]+|\d+) (mois|trimestres?|semestres?|ans?|années?)\b")
        .captures_iter(facts)
        .filter(|m| &m[1] != "par");
    let m = periods.next()?;
    let months = count(&m[1])?
        * match &m[2] {
            "mois" => 1,
            "an" | "ans" | "année" | "années" => 12,
            s if s.starts_with("trimestre") => 3,
            _ => 6,
        };
    (periods.next().is_none() && (1..=1200).contains(&months)).then_some(months)
}

fn money(cents: i128, style: &str) -> Option<String> {
    if cents < 0 {
        return None;
    }
    if style.contains("entier") {
        return (cents % 100 == 0).then(|| (cents / 100).to_string());
    }
    let sep = if style.contains("point décimal") {
        '.'
    } else {
        ','
    };
    Some(format!("{}{sep}{:02}", cents / 100, cents % 100))
}

impl Budget {
    fn record(&mut self, before: &str, after: &str, value: i128, rate: bool) -> Option<()> {
        // Restrict context to the immediately adjacent clause. Never assign
        // a price to a role in a previous sentence.
        let left = before.rsplit(['.', ';', ',', ':', '@']).next()?.trim();
        let left = left.rsplit(" et ").next()?;
        let right = after.split(['.', ';', ',', ':', '@']).next()?.trim();
        let slot = if rate {
            if value > FULL {
                return None;
            }
            if left.contains("réserve")
                || right.contains("réserve")
                || left.ends_with("de côté")
                || right.starts_with("de côté")
            {
                &mut self.reserve
            } else if left.contains("taxe") && !left.contains("hors taxe")
                || left.contains("tva")
                || right.starts_with("de tva")
            {
                &mut self.tax
            } else if right.starts_with("du hors taxe")
                || right.starts_with("du ht")
                || right.starts_with("du montant ht")
            {
                &mut self.participation
            } else if left.contains("commission")
                || right.contains("commission")
                || left.ends_with("retient")
                || left.ends_with("prélève")
            {
                &mut self.commission
            } else {
                return None;
            }
        } else if right.starts_with("ttc") || left.ends_with("ttc de") {
            &mut self.gross
        } else if right.starts_with("par mois")
            || right.starts_with("mensuel")
            || left.contains("mensuel")
        {
            &mut self.monthly
        } else if left.contains("frais fixes")
            || right.starts_with("de frais fixes")
            || right.starts_with("de charges fixes")
            || left.contains("charges fixes")
        {
            &mut self.fixed
        } else if right.starts_with("de bénéfice")
            || right.starts_with("de profit")
            || left.contains("bénéfice")
            || left.contains("profit")
        {
            &mut self.profit
        } else if left.contains("revend") || left.contains("vente") || left.contains("vend ") {
            &mut self.sale
        } else if left.contains("budget")
            || left.ends_with("dispose de")
            || left.ends_with("dispose d'un montant de")
            || left.ends_with("enveloppe de")
        {
            &mut self.capital
        } else if right.starts_with("par ")
            || right.starts_with("la pièce")
            || right.starts_with("pièce")
            || left.contains("achète")
            || left.contains("achat")
            || left.contains("coûte")
            || left.contains("coût unitaire")
        {
            &mut self.unit
        } else {
            return None;
        };
        slot.replace(value).is_none().then_some(())
    }

    fn result(self, facts: &str, question: &str, n: usize) -> Option<String> {
        if let Some(gross) = self.gross {
            if n != 3
                || !question.contains("puis")
                || !question.contains("contribution") && !question.contains("part")
            {
                return None;
            }
            let denominator = FULL + self.tax?;
            let numerator = gross * self.participation?;
            if numerator % denominator != 0 {
                return None;
            }
            let share = numerator / denominator;
            let order = question.split_once("puis")?.0;
            if !re!(r"(?:cofinanc|financeur|partenaire|sponsor|subvention|aide|mécène)")
                .is_match(order)
            {
                return None;
            }
            return Some(format!(
                "{}{}{}",
                money(share, question)?,
                separator(question)?,
                money(gross - share, question)?
            ));
        }
        let unit = self.unit?;
        if unit == 0 || !question.contains("combien") && !question.contains("nombre") {
            return None;
        }
        if let Some(capital) = self.capital {
            let allowed = 2
                + usize::from(self.monthly.is_some())
                + usize::from(self.fixed.is_some())
                + usize::from(self.reserve.is_some());
            if !same_unit(facts, question)
                || n != allowed
                || !re!(r"\b(?:maximum|maximal|peut|possible|financer)\b").is_match(question)
            {
                return None;
            }
            let rent = match self.monthly {
                Some(cost) => cost * period(facts)?,
                None => 0,
            };
            let free = capital * (FULL - self.reserve.unwrap_or(0))
                - (rent + self.fixed.unwrap_or(0)) * FULL;
            return (free >= 0).then(|| (free / (unit * FULL)).to_string());
        }
        let price = self.sale?;
        if !question.contains("vente") && !question.contains("vendre") {
            return None;
        }
        if !re!(r"(?:minim|au moins|nécessaire|faut-il)").is_match(question)
            || n != 3 + usize::from(self.commission.is_some()) + usize::from(self.profit.is_some())
        {
            return None;
        }
        let margin = price * (FULL - self.commission.unwrap_or(0)) - unit * FULL;
        let need = (self.fixed? + self.profit.unwrap_or(0)) * FULL;
        (margin > 0).then(|| ((need + margin - 1) / margin).to_string())
    }
}

// A price per named unit cannot answer a question about a different item.
// Handle regular French plurals only. Other inflections require the model.
fn same_unit(facts: &str, question: &str) -> bool {
    let Some(c) = re!(r"@ par (?:une? )?([\p{L}-]+)\b")
        .captures_iter(facts)
        .find(|c| &c[1] != "mois")
    else {
        return true;
    };
    let Some(target) =
        re!(r"(?:combien (?:de |d')|nombre (?:maximal )?(?:de |d'))([\p{L}-]+)").captures(question)
    else {
        return false;
    };
    target[1].trim_end_matches('s') == c[1].trim_end_matches('s')
}

pub(super) fn solve(text: &str) -> Option<String> {
    // No signed amounts, implicit exchange rates or unmodelled discounts.
    if text.contains(['@', '+', '<', '>', '$', '£'])
        || re!(concat!(
            r"(?i)(?:-\s*\d|\b(?:remise|réduction|rabais|hausse|baisse|majoration|ristourne|",
            r"gratuit\w*|double|moitié|sauf|mensualités|au maximum de|json|dollars?|livres?|chf|",
            r"usd|hors réserve|par semaine|par an|par jour|par lot|à perte|prêt|hors frais|",
            r"sans compter|additionnel\w*)\b)"
        ))
        .is_match(text)
    {
        return None;
    }
    let end = text.rfind('?').unwrap_or(text.len());
    let mut start = text[..end].rfind(". ")? + 2;
    if let Some(i) = text[start..end].find(", quelle part") {
        start += i + 2;
    }
    let (facts, question) = text.split_at(start);
    if question.bytes().any(|b| b.is_ascii_digit())
        || question.contains('€')
        || question.contains("par mois")
        || question.contains("par semaine")
        || re!(concat!(
            r"\b(?:hors taxe|tva|déficit|limite|moitié|double|diminution|sauf|au lieu|",
            r"immédiatement|excluant|sans (?:le|la|les)|garder|retirer|sans déduire|arrondi|",
            r"arrondis|frais|plafond)\b"
        ))
        .is_match(question)
    {
        return None;
    }
    // Keep each typed amount with its offset in the masked text. A decimal
    // comma and a thousands separator must not split a monetary term.
    let token = re!(r"\b(\d{1,3}(?: \d{3})+|\d+)([.,]\d{1,2})? *(€|eur(?:os?)?\b|%)");
    let mut masked = String::new();
    let mut terms = Vec::new();
    let mut last = 0;
    for m in token.captures_iter(facts) {
        let span = m.get(0)?;
        masked.push_str(&facts[last..span.start()]);
        let value = m[1].replace(' ', "") + m.get(2).map_or("", |x| x.as_str());
        terms.push((masked.len(), hundredths(&value)?, &m[3] == "%"));
        masked.push('@');
        last = span.end();
    }
    masked.push_str(&facts[last..]);
    if !(2..=40).contains(&terms.len()) || masked.contains(['€', '%']) {
        return None;
    }
    if masked.contains("suivant") && question.contains("solde") {
        return tiers(&masked, &terms, question);
    }
    if question.contains("disponible") && question.contains("pourcentage") {
        return remaining(&masked, &terms, question);
    }
    // The remaining roles have a single period and no instalments.
    if text.contains("déjà")
        || terms.len() > 6
        || text.contains("chaque mois")
        || text.contains("supplément")
        || re!(concat!(
            r"\b(?:eur(?:os?)?|centime\w*|pour cent|doit aussi|à ajouter|par paire|à partager|",
            r"sans (?:les|le|la)|par personne|par groupe|par équipe|insuffisant|solde restant|",
            r"retrait|déduction|deux fois|une fois par|à déduire|par tranches?|gratuité|",
            r"non compris|non inclus|de plus|de moins|en plus|en moins|précédemment)\b"
        ))
        .is_match(&masked)
    {
        return None;
    }
    if masked.contains("par mois") && !masked.contains("@ par mois") {
        return None;
    }
    let residual =
        re!(r"\b\d+ (?:mois|trimestres?|semestres?|ans?|années?)\b").replace_all(&masked, "");
    if residual.bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut budget = Budget::default();
    for &(pos, value, rate) in &terms {
        budget.record(&masked[..pos], &masked[pos + 1..], value, rate)?;
    }
    if (budget.monthly.is_none() && residual != masked)
        || (budget.tax.is_none() && re!(r"\b(?:tva|taxes?|ht|ttc)\b").is_match(&masked))
        || (budget.commission.is_none() && masked.contains("commission"))
        || (budget.reserve.is_none() && masked.contains("réserve"))
        || (budget.fixed.is_none() && masked.contains("frais fixes"))
        || (budget.profit.is_none() && (masked.contains("profit") || masked.contains("bénéfice")))
    {
        return None;
    }
    budget.result(&masked, question, terms.len())
}

// Aggregate independent envelopes before computing the global percentage.
// The optional common expense is deducted once. Rounding happens only once.
fn remaining(facts: &str, terms: &[(usize, i128, bool)], question: &str) -> Option<String> {
    if !question.contains("global") && !question.contains("total") || !question.contains('%') {
        return None;
    }
    let segment = re!(
        r"^(?:(?:le|la|l') ?)?(?:\p{L}+ ){1,4}(?:a consommé|a dépensé|a utilisé) @ (?:de son enveloppe de|de son budget de|de ses|de) @$"
    );
    let extra = re!(concat!(
        r"^(?:après|avec) (?:une |la )?(?:dépense|charge) (?:commune )?(?:additionnelle |",
        r"supplémentaire )?de @(?: prélevée sur les crédits restants)?,?$"
    ));
    let mut total = 0;
    let mut free = 0;
    let mut idx = 0;
    let mut clauses = facts.trim().trim_end_matches('.').split(". ").peekable();
    while let Some(sentence) = clauses.next() {
        if segment.is_match(sentence) {
            let &(_, rate, true) = terms.get(idx)? else {
                return None;
            };
            let &(_, amount, false) = terms.get(idx + 1)? else {
                return None;
            };
            if rate > FULL {
                return None;
            }
            total += amount;
            free += amount * (FULL - rate);
            idx += 2;
        } else if extra.is_match(sentence) && clauses.peek().is_none() {
            let &(_, amount, false) = terms.get(idx)? else {
                return None;
            };
            free -= amount * FULL;
            idx += 1;
        } else {
            return None;
        }
    }
    if idx != terms.len() || total == 0 || free < 0 {
        return None;
    }
    let digits = if question.contains("une décimale") {
        1
    } else if question.contains("deux décimales") {
        2
    } else {
        return None;
    };
    let unit = 10_i128.pow(digits);
    let scaled = (free * unit + total * 50) / (total * 100);
    Some(format!(
        "{},{:0width$}%",
        scaled / unit,
        scaled % unit,
        width = digits as usize
    ))
}

// Progressive rates apply only to accepted units. Band counts are widths,
// never cumulative upper bounds. Reject incomplete or overlapping schedules.
fn tiers(facts: &str, terms: &[(usize, i128, bool)], question: &str) -> Option<String> {
    if terms.iter().any(|t| t.2)
        || !question.contains("deux décimales")
        || !question.contains("solde")
        || !question.contains("dû") && !question.contains("payer")
    {
        return None;
    }
    let rows: Vec<_> = facts.trim().trim_end_matches('.').split(". ").collect();
    let [schedule, units, paid] = rows.as_slice() else {
        return None;
    };
    let m = re!(r"^sur (\d+) [\p{L}-]+(?: proposé\w*| soumis\w*| présenté\w*)?, (\d+) (?:sont |ont été )?(?:écarté|rejeté|refusé)e?s?$").captures(units)?;
    let mut remaining = natural(&m[1])? - natural(&m[2])?;
    if remaining<0 || !re!(r"^(?:une avance|un acompte) de @ (?:a (?:déjà )?été (?:payé|versé)e?|est (?:déjà )?(?:payé|versé)e?)$").is_match(paid) {
        return None;
    }
    let header =
        re!(r"^(?:\p{L}+ ){0,5}(?:rémunère|paie|facture|paye) (.+)$").captures(schedule)?;
    let band = re!(
        r"^les (\d+) (premi[èe]re?s|suivante?s)(?: [\p{L}-]+(?: retenu\w*| accepté\w*)?)? à @(?: pièce| l'unité| chacune?)?$"
    );
    let open = re!(
        r"^(?:les autres|le reste|les suivantes|les suivants) à @(?: pièce| l'unité| chacune?)?$"
    );
    let normalized = header[1].replace(", et ", ", ").replace(" et ", ", ");
    let bands = normalized.split(", ").collect::<Vec<_>>();
    if bands.len() + 1 != terms.len() || bands.len() < 2 {
        return None;
    }
    let mut total = 0;
    for (i, s) in bands.iter().enumerate() {
        let n = if i + 1 == bands.len() {
            if !open.is_match(s) {
                return None;
            }
            remaining
        } else {
            let m = band.captures(s)?;
            if (i == 0) != m[2].starts_with("premi") {
                return None;
            }
            remaining.min(natural(&m[1])?)
        };
        remaining -= n;
        total += n * terms[i].1;
    }
    money(total - terms.last()?.1, question)
}
