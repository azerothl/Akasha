//! Exact statistics over supplied observations. Never impute a missing value,
//! average percentages of groups, or silently drop a malformed row.
use regex::Regex;
use std::sync::LazyLock;

// Millionths permit the mean of two central values without floating point.
const SCALE: i128 = 1_000_000;

fn observation(s: &str) -> Option<i128> {
    let sign = if s.starts_with(['-', '−']) { -1 } else { 1 };
    let s = s.strip_prefix(['-', '−', '+']).unwrap_or(s);
    let (integral, decimal) = if let Some((a, b)) = s.split_once([',', '.']) {
        if b.is_empty() || b.len() > 6 || !b.bytes().all(|v| v.is_ascii_digit()) {
            return None;
        }
        (a, b)
    } else {
        (s, "")
    };
    if integral.len() > 14 || integral.is_empty() || !integral.bytes().all(|v| v.is_ascii_digit()) {
        return None;
    }
    let fraction = if decimal.is_empty() {
        0
    } else {
        decimal.parse::<i128>().ok()? * 10i128.pow(6 - decimal.len() as u32)
    };
    Some(sign * (integral.parse::<i128>().ok()? * SCALE + fraction))
}

fn decimal(n: i128, d: i128, prose: &str, rate: bool) -> Option<String> {
    static PLACES: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(une?|deux|trois|quatre|[0-6]) décimales?\b").unwrap());
    let mut places = PLACES.captures_iter(prose);
    let explicit = if let Some(c) = places.next() {
        if places.next().is_some() {
            return None;
        }
        Some(match &c[1] {
            "un" | "une" => 1,
            "deux" => 2,
            "trois" => 3,
            "quatre" => 4,
            digits => digits.parse::<u32>().ok()?,
        })
    } else {
        None
    };
    // No implicit rounding of repeating ratios. With a precision request,
    // round once, half away from zero, at the end of the calculation.
    let digits = explicit.unwrap_or(7);
    let unit = 10i128.pow(digits);
    let scaled = n.abs() * unit;
    if explicit.is_none() && scaled % d != 0 {
        return None;
    }
    let rounded = (scaled + d / 2) / d;
    let mut out = if n < 0 && rounded != 0 {
        "-".to_owned()
    } else {
        String::new()
    };
    out.push_str(&(rounded / unit).to_string());
    if digits > 0 {
        let frac = format!("{:0width$}", rounded % unit, width = digits as usize);
        let frac = if explicit.is_some() {
            frac.as_str()
        } else {
            frac.trim_end_matches('0')
        };
        if !frac.is_empty() {
            out.push(if prose.contains("point décimal") {
                '.'
            } else {
                ','
            });
            out.push_str(frac);
        }
    }
    if rate
        && !prose.contains("sans symbole")
        && !prose.contains("sans signe")
        && !prose.contains("sans %")
    {
        if !prose.contains("collé") && !prose.contains("sans espace") {
            out.push(' ');
        }
        out.push('%');
    }
    Some(out)
}

// Recognize only a header with the population first and a counted subset
// second. Its subset must match the quantity actually asked for.
fn rate_columns(prose: &str) -> bool {
    static HEADER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"\b(?:effectif|total|population|inscrits?|tentatives?|pièces contrôlées|unités contrôlées|",
        r"produits contrôlés|pièces vérifiées|élèves|candidats|envois|dossiers traités|visiteurs|tests réalisés)",
        r"\s*(?:et|[,;|])\s*(défauts?|admis|réussites?|succès|échecs?|rejets?|erreurs?|retours?|absents?|achats?)\b"
    )).unwrap()
    });
    let mut headers = HEADER.captures_iter(prose);
    let Some(c) = headers.next() else {
        return false;
    };
    if headers.next().is_some() {
        return false;
    }
    let kind = c[1].trim_end_matches('s');
    let question = &prose[c.get(0).unwrap().end()..];
    question.contains(kind)
        && (question.contains("pourcentage") || question.contains("taux") && question.contains('%'))
        && (question.contains("global")
            || question.contains("pondéré")
            || question.contains("ensemble"))
}

fn median(rows: &[Vec<&str>], prose: &str) -> Option<(i128, i128)> {
    if rows.len() > 1
        && ![
            "réuni", "regroup", "ensemble", "global", "confondu", "fusionn",
        ]
        .iter()
        .any(|k| prose.contains(k))
    {
        return None;
    }
    let missing = prose.contains("tiret")
        && ["non mesur", "absen", "manquant", "ignor"]
            .iter()
            .any(|k| prose.contains(k));
    let mut values = Vec::new();
    for row in rows {
        for &field in row {
            if missing && matches!(field, "-" | "—" | "–") {
                continue;
            }
            values.push(observation(field)?);
        }
    }
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let n = values.len();
    Some((values[(n - 1) / 2] + values[n / 2], 2 * SCALE))
}

fn ratio(rows: &[Vec<&str>], prose: &str) -> Option<(i128, i128)> {
    if !rate_columns(prose) {
        return None;
    }
    let (mut total, mut count) = (0, 0);
    for row in rows {
        let &[population, subset] = row.as_slice() else {
            return None;
        };
        let den = observation(population)?;
        let num = observation(subset)?;
        if den % SCALE != 0 || num % SCALE != 0 || num < 0 || num > den {
            return None;
        }
        total += den;
        count += num;
    }
    (total > 0).then_some((100 * count, total))
}

pub(super) fn solve(request: &str) -> Option<String> {
    if request.len() > 4096 || !request.contains(['|', ';']) {
        return None;
    }
    let request = request.trim().to_lowercase().replace('’', "'");
    let is_median = request.contains("médiane");
    if !is_median && !request.contains("pourcentage") && !request.contains("taux") {
        return None;
    }
    static LABEL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\p{L}[\p{L}\d_-]{0,40}$").unwrap());
    static EXCLUSION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"(?:^|[.!?\n])\s*(?:(?:le (?:lot|groupe|site|secteur)|la (?:série|ligne|classe)) ",
        r"(?P<label>[\p{L}\d_-]+) est (?:un (?:test|essai) (?:à )?)?(?:à exclure|exclu|exclue|exclure)|",
        r"(?:exclus|exclure|ignore) (?:le (?:lot|groupe|site|secteur)|la (?:série|ligne|classe)) (?P<name>[\p{L}\d_-]+))\s*[.!?\n]"
    )).unwrap()
    });
    static UNSUPPORTED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"\b(?:exclu\w*|ignor\w*|sauf|hormis|retire\w*|supprime\w*|omet\w*|sans les?|",
            r"seulement les|uniquement les|au moins|au plus|inférieur\w*|supérieur\w*|",
            r"pondération|positif\w*|négatif\w*|non nul\w*|filtre\w*|chaque|par groupe|",
            r"compare\w*|remplace\w*|corrige\w*|double\w*|moyenne|variance|somme|",
            r"maximum|minimum|mode|arrondi à l'entier|tronqu\w*|previous|précédent\w*|",
            r"zéros? (?:ne |à )|ne|pas|jamais|uniquement pour|seulement pour|arrondis vers|",
            r"et donne aussi|puis calcule|moins de|plus de|uniquement le groupe|ne retenir|",
            r"écarte\w*|supprim\w*|résume|reformule|traduis|classe les|sans zéro\w*)\b|[<>«»]"
        ))
        .unwrap()
    });
    let mut rows = Vec::new();
    let mut labels = std::collections::HashSet::new();
    let mut prose = String::new();
    for line in request
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        // Accept a single explicitly labelled series on the same line.
        let data = if is_median && line.contains(';') {
            if let Some((head, body)) = line.split_once(':') {
                prose.push_str(head);
                prose.push('\n');
                body.trim().trim_end_matches(['.', '?'])
            } else {
                line
            }
        } else {
            line
        };
        if !data.contains([';', '|']) {
            prose.push_str(line);
            prose.push('\n');
            continue;
        }
        let sep = if data.contains('|') { '|' } else { ';' };
        let data = if sep == '|' {
            data.strip_prefix('|').unwrap_or(data)
        } else {
            data
        };
        let data = if sep == '|' {
            data.strip_suffix('|').unwrap_or(data)
        } else {
            data
        };
        let mut fields = data.split(sep).map(str::trim).collect::<Vec<_>>();
        let first = fields.first().copied()?;
        let label = if LABEL.is_match(first) && !(sep == ';' && is_median) {
            if matches!(
                first,
                "na" | "nd" | "n/a" | "null" | "nan" | "absent" | "manquant"
            ) {
                return None;
            }
            if fields[1..]
                .iter()
                .all(|s| !s.is_empty() && s.chars().all(|c| c.is_alphabetic() || c == ' '))
            {
                if !rows.is_empty() || is_median {
                    return None;
                }
                prose.push_str(data);
                prose.push('\n');
                continue;
            }
            if !labels.insert(first) {
                return None;
            }
            fields.remove(0);
            Some(first)
        } else {
            None
        };
        if fields.is_empty() || fields.contains(&"") {
            return None;
        }
        rows.push((label, fields));
    }
    if rows.is_empty() || (!labels.is_empty() && labels.len() != rows.len()) {
        return None;
    }
    if let Some(c) = EXCLUSION.captures(&prose) {
        let label = c.name("label").or_else(|| c.name("name"))?.as_str();
        if !labels.contains(label) {
            return None;
        }
        rows.retain(|(name, _)| *name != Some(label));
        prose = EXCLUSION.replacen(&prose, 1, "\n").into_owned();
    }
    static DIGITS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-6] décimales?\b").unwrap());
    if rows.is_empty()
        || UNSUPPORTED.is_match(&prose)
        || DIGITS
            .replace_all(&prose, "")
            .chars()
            .any(|v| v.is_numeric())
    {
        return None;
    }
    let rows = rows.into_iter().map(|(_, r)| r).collect::<Vec<_>>();
    let (n, d) = if is_median {
        if prose.contains("pondér") || prose.contains("taux") || prose.contains("pourcentage") {
            return None;
        }
        median(&rows, &prose)?
    } else {
        ratio(&rows, &prose)?
    };
    decimal(n, d, &prose, !is_median)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn merged_signed_observations_keep_zeros_and_agreed_missing_marker() {
        let q="Le tiret signale une donnée manquante.\nEst | -2,5 | 7,5 | -\nOuest | 0 | 3,5\nMédiane globale, deux décimales.";
        assert_eq!(solve(q).as_deref(), Some("1,75"));
        assert_eq!(
            solve("Médiane : 6,4 ; -7,5 ; -2,75").as_deref(),
            Some("-2,75")
        );
        assert_eq!(solve("Médiane : -5 ; -2").as_deref(), Some("-3,5"));
    }
    #[test]
    fn rate_weights_each_observation_once() {
        let q="Colonnes centre, effectif et admis.\nBleu | 14 | 5\nOr | 6 | 2\nRose | 30 | 4\nExclus le groupe Rose. Pourcentage global des admis, deux décimales et % collé.";
        assert_eq!(solve(q).as_deref(), Some("35,00%"));
        let q="Site | tentatives | échecs\nLac | 20 | 2\nPin | 4 | 3\nTaux global d’échecs en % avec une décimale.";
        assert_eq!(solve(q).as_deref(), Some("20,8 %"));
    }
    #[test]
    fn abstain_on_partial_or_ambiguous_data() {
        for q in ["Médiane : 1 ; ; 5","Médiane : NA ; 3 ; 2","NA | 6 | 7\nMédiane ?","Ne donne pas la médiane : 5 ; 3","Médiane : 5 ; 3 ; 8\nRetire les zéros.","Médiane : 1 ; - ; 0","Médiane : 3 ; A ; 8",
            "X | 4 | 7\nY | 1 | 3\nMédiane par groupe ?",
            "Médiane globale sans les zéros : 6 ; 0 ; 2",
            "Centre, effectif et admis.\nM | 10 | 11\nPourcentage global des admis ?",
            "Centre, effectif et admis.\nM | 7 | 4\nExclus le groupe N. Pourcentage global des admis ?",
            "Centre, effectif et admis.\nM | 0 | 0\nPourcentage global des admis ?",
            "Centre, admis et effectif.\nM | 5 | 8\nPourcentage global des admis ?"]{
            assert_eq!(solve(q),None,"{q}");
        }
    }

    #[test]
    fn exact_pooled_quality_rate_and_missing_readings() {
        let q="Inspection. Colonnes service, pièces contrôlées et défauts.\nM | 32 | 3\nN | 18 | 3\nP | 26 | 3\nLe lot N est un essai à exclure. Quel est le pourcentage global de défauts observés ? Affiche une décimale et le signe % collé.";
        assert_eq!(solve(q).as_deref(), Some("10,3%"));
        let q="Données en jours. Le tiret signifie non mesuré, zéro est valide.\nCrête | 42 | 21 | - | 9\nMer | 10 | 18 | 0\nRéunis les deux séries et donne la médiane des valeurs connues. Une décimale avec une virgule.";
        assert_eq!(solve(q).as_deref(), Some("14,0"));
    }
}
