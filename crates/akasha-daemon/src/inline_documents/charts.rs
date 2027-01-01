use super::*;

struct Series<'a> {
    name: &'a str,
    rows: Vec<(&'a str, u32)>,
}
impl<'a> Series<'a> {
    fn layout(spec: &Spec<'a>) -> Option<Self> {
        let name = label(
            cap(rx!(r"(?i)\b(?:nom|projet)\s*:?\s+([^,.\n]+)"), spec.brief)?
                .trim()
                .trim_matches(['«', '»'])
                .trim(),
        )?;
        let order = cap(
            rx!(r"(?i)(?:dans l[’']ordre|ordre demandé|ordre des lignes|ordre)\s*:?\s*([^.\n]+)"),
            spec.table,
        )?;
        let rows: Vec<_> = order
            .split(',')
            .map(str::trim)
            .take_while(|s| !s.starts_with("avec "))
            .map(|x| Some((label(x)?, 0)))
            .collect::<Option<_>>()?;
        let names = rows.iter().map(|r| r.0).collect::<BTreeSet<_>>();
        (names.len() == rows.len() && (2..=12).contains(&rows.len())).then_some(Self { name, rows })
    }

    fn load(&mut self, source: &str) -> Option<()> {
        // A pair is additive only when the input describes disjoint quantities.
        let subtract =
            rx!(r"(?i)(écartés|refusés|rejetés|retirés|pertes|déduire)").is_match(source);
        let add = rx!(r"(?i)(deux sites|distincts|disjoints|sans doublon|cumul|addition|réparti)")
            .is_match(source);
        let mut pairs = None;
        for (key, value) in &mut self.rows {
            let matches = source
                .match_indices(*key)
                .filter(|(i, _)| {
                    !source[..*i].ends_with(char::is_alphanumeric)
                        && !source[*i + key.len()..].starts_with(char::is_alphanumeric)
                })
                .collect::<Vec<_>>();
            if matches.len() != 1 {
                return None;
            }
            let rest = &source[matches[0].0 + key.len()..];
            let line = rest.split([',', '.', ';', '\n']).next()?.trim();
            let parts = rx!(r"^(?:[\pL’' -]+\s+)?(\d+)(?:\s*(et|\+|-)\s*(\d+))?(?:\s+\pL+)*$")
                .captures(line)?;
            let n = number(&parts[1])?;
            let paired = parts.get(2).is_some();
            if pairs.replace(paired).is_some_and(|p| p != paired) {
                return None;
            }
            *value = if paired {
                let b = number(&parts[3])?;
                match &parts[2] {
                    "-" => n.checked_sub(b)?,
                    "+" => n.checked_add(b)?,
                    "et" if subtract && !add => n.checked_sub(b)?,
                    "et" if add && !subtract => n.checked_add(b)?,
                    _ => return None,
                }
            } else {
                n
            };
        }
        let count = rx!(r"\d+").find_iter(source).count();
        (count == self.rows.len() * if pairs? { 2 } else { 1 }).then_some(())
    }
    fn revise(&mut self, s: &str) -> Option<()> {
        let mut changed = false;
        for sentence in s
            .split(['.', ';', '\n'])
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            if rx!(r"(?i)^(mets à jour|actualise|révise|corrige|les autres données|aucun autre changement)").is_match(sentence) && !sentence.contains(char::is_numeric) && !self.rows.iter().any(|r|sentence.contains(r.0)){ continue; }
            let delta = number(sentence.split_whitespace().next()?)?;
            let plus = rx!(r"(?i)(oubli|à ajouter|supplémentaire|en plus)").is_match(sentence);
            let minus =
                rx!(r"(?i)(à écarter|à retirer|à déduire|en moins|à exclure)").is_match(sentence);
            let mut matching = self.rows.iter_mut().filter(|r| sentence.contains(r.0));
            let row = matching.next()?;
            if matching.next().is_some()
                || plus == minus
                || sentence
                    .split_whitespace()
                    .filter(|w| number(w).is_some())
                    .count()
                    != 1
            {
                return None;
            }
            row.1 = if plus {
                row.1.checked_add(delta)?
            } else {
                row.1.checked_sub(delta)?
            };
            changed = true;
        }
        changed.then_some(())
    }
    fn chart(&self, s: &str) -> Option<String> {
        if !rx!(r"(?i)horizontal").is_match(s) || s.contains("vertical") {
            return None;
        }
        let (w, h) = frame(s)?;
        let scale = number(cap(
            rx!(r"(?i)(?:multipliée? par|fois|valeur(?: nette)?\s*×|facteur)\s*(\d+)"),
            s,
        )?)?;
        let height = number(cap(rx!(r"(?i)(?:height|hauteur)\s*[=:]?\s*(\d+)"), s)?)?;
        let ys = cap(rx!(r"(?i)\by\s*[:=]\s*(\d+(?:\s*,\s*\d+)+)"), s)?
            .split(',')
            .map(|x| number(x.trim()))
            .collect::<Option<Vec<_>>>()?;
        if ys.len() != self.rows.len() || height < 16 || scale == 0 {
            return None;
        }
        let mut body = String::new();
        let x = 10
            + self
                .rows
                .iter()
                .map(|r| r.0.chars().count() as u32 * 12)
                .max()?;
        let mut bottom = 0;
        for ((key, n), y) in self.rows.iter().zip(ys) {
            let width = n.checked_mul(scale)?;
            if width == 0 || width > w || y < bottom || y + height > h {
                return None;
            }
            let right = x + width + 8;
            if right + 10 * n.to_string().len() as u32 > w {
                return None;
            }
            let mid = y + height / 2 + 5;
            let name = xml(key);
            body.push_str(&format!(r##"<rect x="{x}" y="{y}" width="{width}" height="{height}" fill="#18627c"/><text x="4" y="{mid}" font-size="14" fill="#192434">{name}</text><text x="{right}" y="{mid}" font-size="14" fill="#192434">{n}</text>"##));
            bottom = y + height;
        }
        Some(svg(w, h, &body))
    }
}
pub(super) fn render(spec: &Spec, prev: Option<&Spec>) -> Option<String> {
    if rx!(r"(?i)(confidentiel|interne|ne publie pas|ne divulgue pas|privé)").is_match(spec.source)
    {
        return None;
    }
    let mut series = Series::layout(spec)?;
    let mut csv = spec.header(2)?.to_owned();
    if rx!(r"(?i)(précédent|mets à jour|actualise|révise)").is_match(spec.source) {
        let old = prev?;
        if !spec.source.contains(series.name)
            || Series::layout(old)?.name != series.name
            || old.header(2)? != csv
            || old.unit()? != spec.unit()?
        {
            return None;
        }
        series.load(old.source)?;
        series.revise(spec.source)?;
    } else {
        series.load(spec.source)?;
    }
    let top = series.rows.iter().map(|r| r.1).max()?;
    let mut winners = series.rows.iter().filter(|r| r.1 == top);
    let winner = winners.next()?.0;
    if winners.next().is_some() {
        return None;
    }
    let total = series.rows.iter().map(|r| r.1).sum::<u32>();
    for (name, n) in &series.rows {
        csv.push_str(&format!("\n{};{n}", csv_field(name)));
    }
    let note = format!(
        "{} totalise {total} {}. La catégorie « {winner} » arrive en tête.",
        series.name,
        spec.unit()?
    );
    spec.bundle(note, csv, series.chart(spec.last)?)
}
