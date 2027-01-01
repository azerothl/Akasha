use super::*;

pub(super) fn relevant(q: &str) -> bool {
    any(
        q,
        &[
            "recette",
            "billetterie",
            "inscrit",
            "effectif",
            "rapporte",
            "tarif",
            "plafond",
            "table",
            "salle",
            "local",
            "locaux",
            "responsable",
            "prénom",
            "dirige",
            "payant",
            "battement",
            "chevauchement",
            "écoulent",
            "fin de",
            "heure de fin",
            "où se tient",
            "finit",
            "termine",
            "terminera",
        ],
    )
}

fn hour(m: i64) -> String {
    format!(
        "{:02}:{:02}",
        m.div_euclid(60).rem_euclid(24),
        m.rem_euclid(60)
    )
}

fn join(values: impl Iterator<Item = Option<String>>, separator: &str) -> Option<String> {
    values
        .collect::<Option<Vec<_>>>()
        .map(|v| v.join(separator))
}

// Field lists are projected in the requested order, independent of how
// events were originally registered or how their fields are stored.
#[derive(Clone, Copy, PartialEq)]
enum Field {
    Room,
    Lead,
    Start,
    End,
    Paying,
    Free,
    Total,
    Proceeds,
}

impl Field {
    fn columns() -> &'static Regex {
        rx!(
            r"\b(codes? de salle|salle|prénoms?|responsable|heure de début|heure de fin|nombre de payants|nombre de gratuits|effectif|recette)\b"
        )
    }

    fn requested(text: &str) -> Vec<Self> {
        let mut fields = Vec::new();
        for token in Self::columns().find_iter(text) {
            let field = match token.as_str() {
                "code de salle" | "codes de salle" | "salle" => Self::Room,
                "prénom" | "prénoms" | "responsable" => Self::Lead,
                "heure de début" => Self::Start,
                "heure de fin" => Self::End,
                "nombre de payants" => Self::Paying,
                "nombre de gratuits" => Self::Free,
                "effectif" => Self::Total,
                "recette" => Self::Proceeds,
                _ => continue,
            };
            if !fields.contains(&field) {
                fields.push(field);
            }
        }
        fields
    }

    fn value(self, event: &Event) -> Option<String> {
        Some(match self {
            Self::Room => event.room.clone()?,
            Self::Lead => event.lead.clone()?,
            Self::Start => hour(event.start?),
            Self::End => hour(event.end()?),
            Self::Paying => event.paying()?.to_string(),
            Self::Free => event.free?.to_string(),
            Self::Total => event.total?.to_string(),
            Self::Proceeds => event.proceeds()?.to_string(),
        })
    }
}

impl Ledger {
    fn project(&self, ids: &[usize], fields: &[Field], sep: &str) -> Option<Vec<String>> {
        if fields.is_empty() {
            return None;
        }
        ids.iter()
            .map(|&id| join(fields.iter().map(|f| f.value(&self.events[id])), sep))
            .collect()
    }

    // Never project a subset of a list just because an unknown name was
    // dropped during lookup. Check the original spelling, including names
    // joined by commas, before accepting any aggregate or ordered result.
    fn complete_event_lists(&self, request: &str) -> bool {
        // Treat each introductory article and its noun as one reference.
        // A projected field is not an event, even after the same connector.
        let words = rx!(
            r"(?i)(?:de\s+|d['’]|du\s+|des\s+)?(?:(?:le|la|les)\s+|l['’])?(?:(?:atelier|événement|concert|session|séance)\s+)?([\p{L}\d_-]+)"
        );
        let joint = rx!(r"(?i)^(?:\s*(?:,|&)\s*(?:et\s+)?|\s+(?:et|ou)\s+)$");
        let field = |token: regex::Match<'_>| {
            Field::columns()
                .find(&request[token.start()..].to_lowercase())
                .is_some_and(|m| m.start() == 0)
        };
        let mut previous: Option<regex::Match<'_>> = None;
        for found in words.captures_iter(request) {
            let word = found.get(1).expect("reference noun");
            if matches!(word.as_str().to_lowercase().as_str(), "et" | "ou") {
                continue;
            }
            if let Some(left) = previous {
                let between = &request[left.end()..found.get(0).expect("reference").start()];
                if joint.is_match(between) {
                    let first = self.event_id(&left.as_str().to_lowercase());
                    let second = self.event_id(&word.as_str().to_lowercase());
                    let next = request[word.end()..].trim_start();
                    let list = between.trim() != ","
                        || word.as_str().starts_with(char::is_uppercase)
                        || next.is_empty()
                        || next.starts_with([',', '.', '!', ';']);
                    if list
                        && first.is_some() != second.is_some()
                        && !field(if first.is_none() { left } else { word })
                    {
                        return false;
                    }
                }
            }
            previous = Some(word);
        }
        true
    }

    fn table_population(&self, request: &str) -> Option<Vec<usize>> {
        // The population can precede or follow the question. Match its full
        // scope so an unknown member cannot disappear from a partial sum.
        let scope = request
            .split_once("combien")
            .filter(|(head, question)| head.contains("inscrits") && question.contains("tables"))
            .map_or(request, |(head, _)| head.trim_end_matches([' ', ',', ':']));
        let (prefix, tail) = scope.split_once("inscrits")?;
        let target = tail.trim();
        let group = rx!(
            r"^(?:des|de tous les|de toutes les|les|ces) (?:([\p{L}\d-]+) )?(?:ateliers|événements|sessions|séances|concerts)(?: ensemble)?$"
        );
        if let Some(population) = group.captures(target) {
            if let Some(size) = population.get(1) {
                if integer(size.as_str())? != self.events.len() as i64 {
                    return None;
                }
            }
            return Some((0..self.events.len()).collect());
        }
        let named = if matches!(target, "" | "ensemble" | "au total") {
            if self.mentions(prefix).is_empty() {
                let combined = !target.is_empty()
                    || prefix.ends_with("tous les ")
                    || prefix.ends_with("l'ensemble des ");
                return combined.then(|| (0..self.events.len()).collect());
            }
            // A leading list can also qualify a later unqualified headcount.
            prefix
                .split_once("combien")?
                .0
                .trim_end_matches([' ', ',', ':'])
                .strip_prefix("pour ")?
        } else {
            target.strip_suffix(" ensemble").unwrap_or(target)
        };
        let mut ids = Vec::new();
        for part in rx!(r"\s*(?:,\s*(?:et )?|\bet\b|&)\s*").split(named) {
            let name =
                rx!(r"^(?:de |du |d')?(?:l')?(?:(?:atelier|événement|concert|session|séance) )?")
                    .replace(part, "");
            let id = self.event_id(&name)?;
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        Some(ids)
    }

    pub(super) fn answer(&self, q: &str, raw: &str) -> Option<String> {
        if q.starts_with("si ")
            || any(
                q,
                &[
                    "hors festival",
                    "sans lien",
                    "sans rapport",
                    "autre dossier",
                    "supposons",
                    "hypothèse",
                    " si ",
                ],
            )
        {
            return None;
        }
        // A preamble may mention other people or events. Validate just
        // the reporting clause, ignoring a trailing formatting instruction.
        let original = clean(raw)?;
        let before_question = original
            .split('?')
            .next()?
            .trim_end_matches(['.', '!', ' ']);
        let reporting = before_question
            .rsplit(['.', '!'])
            .map(str::trim)
            .find(|part| relevant(&part.to_lowercase()))
            .unwrap_or(before_question);
        if !self.complete_event_lists(reporting) {
            return None;
        }
        let request = reporting.to_lowercase();
        let request = request.as_str();
        let pair = any(
            q,
            &[
                "chevauchement",
                "battement",
                "s'écoulent",
                "décalage",
                "intervalle",
            ],
        );
        // Preserve the spelling of an ordering clause, including a separate
        // sentence after the question. Validate every span used for lookup.
        let order = rx!(r"(?i)\bdans l'ordre\b")
            .find_iter(&original)
            .last()
            .map_or(if pair { original.as_str() } else { reporting }, |m| {
                &original[m.end()..]
            });
        if order != reporting && !self.complete_event_lists(order) {
            return None;
        }
        let mut ids = self.mentions(&order.to_lowercase());
        if ids.is_empty() && order != reporting {
            ids = self.mentions(request);
        }
        if ids.is_empty() && order != original && request != q {
            if !self.complete_event_lists(&original) {
                return None;
            }
            ids = self.mentions(q);
        }
        let all: Vec<_> = (0..self.events.len()).collect();
        let sep = if q.contains("virgule") {
            ","
        } else if any(q, &["un seul espace", "un espace entre"]) {
            " "
        } else {
            "/"
        };

        if q.contains("plafond") && any(q, &["reste", "marge", "moins", "solde"]) {
            let count = self.sum(&all, |e| e.total)?;
            let costs = self
                .fixed?
                .checked_add(self.variable?.checked_mul(count)?)?;
            let margin = self.cap?.checked_sub(costs)?;
            return Some(if margin % 100 == 0 {
                (margin / 100).to_string()
            } else {
                let sign = if margin < 0 { "-" } else { "" };
                let value = margin.unsigned_abs();
                format!("{sign}{},{:02}", value / 100, value % 100)
            });
        }
        if request.contains("tables") && request.contains("places") && request.contains("inscrits")
        {
            let n = first_number(request, rx!(r"tables? de ([\p{L}\d-]+) places?"))?;
            if n == 0 {
                return None;
            }
            let selected = self.table_population(request)?;
            return Some(((self.sum(&selected, |e| e.total)? + n - 1) / n).to_string());
        }

        let group = any(
            q,
            &[
                "chaque atelier",
                "les ateliers",
                "les événements",
                "ensemble",
                "billetterie",
                "sur les ",
                "tous les",
            ],
        );
        if group
            && (ids.is_empty() || self.mentions(request).is_empty() && request.contains("sur les "))
        {
            if let Some(n) = first_number(
                q,
                rx!(r"\b(?:les|ces) ([\p{L}\d-]+) (?:ateliers|événements|sessions|séances)"),
            ) {
                if n != all.len() as i64 {
                    return None;
                }
            }
            ids = all;
        }
        let first = *ids.first()?;
        let event = &self.events[first];

        if pair {
            let [a, b] = ids.as_slice() else {
                return None;
            };
            let mut older = &self.events[*a];
            let mut later = &self.events[*b];
            if q.contains("chevauchement") {
                let overlap = older.end()?.min(later.end()?) - older.start?.max(later.start?);
                return Some(overlap.max(0).to_string());
            }
            if q.contains("battement") {
                let gap = *self.gaps.get(&((*a).min(*b), (*a).max(*b)))?;
                if any(q, &["début le plus tôt", "premier début", "au plus tôt"]) {
                    return Some(hour(older.end()? + gap));
                }
                if older.start? > later.start? {
                    std::mem::swap(&mut older, &mut later);
                }
                let deficit = older.end()? + gap - later.start?;
                if any(q, &["combien de minutes", "de combien"]) {
                    return Some(deficit.max(0).to_string());
                }
                if q.contains("respecté") {
                    return Some(if deficit <= 0 { "OUI" } else { "NON" }.to_owned());
                }
                return None;
            }
            if q.contains("fin") && q.contains("début") {
                return Some((later.start? - older.end()?).to_string());
            }
            return None;
        }

        if q.contains("mentions") && q.contains("exactes") {
            let quoted = rx!(r#"«([^»]+)»|"([^"]+)""#).captures(raw)?;
            let text = quoted
                .get(1)
                .or_else(|| quoted.get(2))?
                .as_str()
                .to_lowercase();
            let fields: Vec<_> = text.split(',').map(str::trim).collect();
            if fields.len() != 3 || fields[0] != event.key {
                return None;
            }
            let n = usize::from(fields[1] == event.room.as_ref()?.to_lowercase())
                + usize::from(fields[2] == event.lead.as_ref()?.to_lowercase());
            return Some(n.to_string());
        }

        if let Some((_, columns)) = q.split_once("pour chacun") {
            let (detail, aggregate) = columns.split_once("puis").unwrap_or((columns, ""));
            let mut items = self.project(&ids, &Field::requested(detail), sep)?;
            if !aggregate.is_empty() {
                let keywords = aggregate
                    .replace("total de gratuits", "nombre de gratuits")
                    .replace("total de payants", "nombre de payants");
                let fields = Field::requested(&keywords);
                if fields.is_empty() {
                    return None;
                }
                let totals = join(
                    fields.iter().map(|field| {
                        let value = match field {
                            Field::Proceeds => self.sum(&ids, Event::proceeds)?,
                            Field::Paying => self.sum(&ids, Event::paying)?,
                            Field::Free => self.sum(&ids, |e| e.free)?,
                            Field::Total => self.sum(&ids, |e| e.total)?,
                            _ => return None,
                        };
                        Some(value.to_string())
                    }),
                    sep,
                )?;
                items.push(totals);
            }
            return Some(items.join(if q.contains("sans espaces") {
                "|"
            } else {
                " | "
            }));
        }
        if ids.len() == 1
            && any(
                q,
                &[
                    "dans l'ordre",
                    "suivi du",
                    "suivie de",
                    "suivi de",
                    "sépare les",
                ],
            )
        {
            let fields = Field::requested(
                q.rsplit_once("dans l'ordre")
                    .map_or(q, |(_, values)| values),
            );
            if fields.len() > 1 {
                return self.project(&ids, &fields, sep)?.pop();
            }
        }

        if any(q, &["recette", "rapportent", "billetterie"]) {
            if any(q, &["écart", "différence", "dépasse"]) {
                let [a, b] = ids.as_slice() else {
                    return None;
                };
                let delta = self.events[*a].proceeds()? - self.events[*b].proceeds()?;
                return Some(
                    if any(q, &["absolu", "écart"]) {
                        delta.abs()
                    } else {
                        delta
                    }
                    .to_string(),
                );
            }
            if ids.len() == 1
                && any(
                    q,
                    &[
                        "combien d'inscrits et",
                        "effectif total puis",
                        "nombre d'inscrits et",
                    ],
                )
            {
                return Some(format!("{}{sep}{}", event.total?, event.proceeds()?));
            }
            if ids.len() > 1 && !any(q, &["total", "ensemble", "additionne", "somme", "combiné"]) {
                return None;
            }
            return Some(self.sum(&ids, Event::proceeds)?.to_string());
        }
        if any(q, &["effectifs", "combien d'inscrits", "nombre d'inscrits"]) {
            if q.contains("dans l'ordre") {
                return join(
                    ids.iter()
                        .map(|&id| Some(self.events[id].total?.to_string())),
                    sep,
                );
            }
            return Some(self.sum(&ids, |e| e.total)?.to_string());
        }
        if any(q, &["quel tarif", "prix individuel"]) {
            return event
                .price
                .map(|v| v.to_string())
                .or_else(|| self.missing.clone());
        }

        let room = any(
            q,
            &[
                "code de salle",
                "codes de salle",
                "les locaux",
                "où se tient",
                "nouveaux codes",
            ],
        );
        let lead = any(
            q,
            &["prénom", "qui dirige", "qui est responsable", "qui anime"],
        );
        let end = any(
            q,
            &["heure de fin", "se terminera", "se termine", "quand finit"],
        );
        let paid = any(q, &["nombre de payants", "combien de payants"]);
        if room {
            let old = any(q, &["ancien", "initial", "au tout début"]);
            return join(
                ids.iter().map(|&id| {
                    let e = &self.events[id];
                    if old {
                        e.first_room.clone()
                    } else {
                        e.room.clone()
                    }
                }),
                sep,
            );
        }
        if lead {
            return join(ids.iter().map(|&id| self.events[id].lead.clone()), sep);
        }
        if end && ids.len() == 1 {
            return event.end().map(hour).or_else(|| self.missing.clone());
        }
        if paid && ids.len() == 1 {
            return Some(event.paying()?.to_string());
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn articles_do_not_hide_missing_event_names_or_turn_fields_into_names() {
        let turns = [
            "Mila dirige Jazz en salle A. Il y a 31 inscrits.",
            "Raoul dirige Peinture en salle B. Il y a 9 inscrits.",
        ];
        for names in [
            "Jazz et de la Danse",
            "Jazz et de l’atelier Danse",
            "la danse et du jazz",
        ] {
            let question = format!("Nombre d'inscrits de {names} ?");
            assert_eq!(evidence(&turns, &question), None, "{question}");
        }
        assert_eq!(
            evidence(&turns, "Nombre d'inscrits de Jazz et de la Peinture ?").as_deref(),
            Some("40")
        );
        assert!(Ledger {
            events: vec![Event {
                key: "jazz".into(),
                ..Event::default()
            }],
            ..Ledger::default()
        }
        .complete_event_lists("Jazz et de la salle"));
    }

    #[test]
    fn trailing_order_must_resolve_all_its_names() {
        let turns = [
            "Mila dirige Jazz en salle A. Il y a 31 inscrits.",
            "Raoul dirige Peinture en salle B. Il y a 9 inscrits.",
        ];
        for separator in [".", "?"] {
            for (names, expected) in [("Jazz et Danse", None), ("peinture et jazz", Some("9/31"))] {
                let question =
                    format!("Donne le nombre d'inscrits{separator} Dans l’ordre {names}.");
                assert_eq!(
                    evidence(&turns, &question).as_deref(),
                    expected,
                    "{question}"
                );
            }
        }
    }
}
