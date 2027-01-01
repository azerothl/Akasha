use super::*;

// Budget arithmetic uses integer cents. Match the entire amount, including
// grouped digits, before parsing. Never turn a decimal suffix into euros.
fn cents(amount: &str) -> Option<i64> {
    let parts =
        rx!(r"^([0-9]+|[0-9]{1,3}(?: [0-9]{3})+)(?:[,.]([0-9]{1,2}))?$").captures(amount.trim())?;
    let euros = integer(&parts[1].replace(' ', ""))?;
    let fraction = match parts.get(2).map(|m| m.as_str()) {
        None => 0,
        Some(digits) if digits.len() == 1 => integer(digits)? * 10,
        Some(digits) => integer(digits)?,
    };
    euros.checked_mul(100)?.checked_add(fraction)
}

// Validate the full count before splitting sentences or matching single
// words. A detached group of digits must never become a separate headcount.
fn normalize_counts(text: &str) -> Option<String> {
    let count = rx!(
        r"(?i)(?:^|[^\pL\d_-])([+-]?\d+(?:[.,'/_ \-]\d+)*) ((?:sont |est )?(?:inscrits?|participants?|spectateurs?|personnes?|places?|payant(?:e|es|s)?|invit[eé](?:e|es|s)?|gratuit(?:s|es)?))\b"
    );
    let mut result = String::new();
    let mut offset = 0;
    for matched in count.captures_iter(text) {
        let number = matched.get(1)?;
        if !rx!(r"^(?:[0-9]+|[0-9]{1,3}(?: [0-9]{3})+)$").is_match(number.as_str()) {
            return None;
        }
        let digits = number.as_str().replace(' ', "");
        integer(&digits)?;
        result.push_str(&text[offset..number.start()]);
        result.push_str(&digits);
        offset = number.end();
    }
    result.push_str(&text[offset..]);
    Some(result)
}

impl Ledger {
    fn register(&mut self, name: &str) -> Option<usize> {
        if let Some(id) = self.event_id(&name.to_lowercase()) {
            return Some(id);
        }
        if self.events.len() >= 32 || name.len() > 80 {
            return None;
        }
        self.events.push(Event {
            key: name.to_lowercase(),
            ..Event::default()
        });
        Some(self.events.len() - 1)
    }

    fn discover(&mut self, text: &str) -> Option<()> {
        // Both « X est dirigé par Y » and « Y dirige X » give an explicit
        // entity binding. Ordinary references to other proper names do not.
        let passive = rx!(
            r"\b(\p{Lu}[\p{L}\d_-]*) (?:est |sera )?(?:confiée? à|(?:dirigée?|animée?|gérée?|pilotée?) par) (\p{Lu}[\p{L}-]*)\b"
        );
        let active = rx!(
            r"\b(\p{Lu}[\p{L}-]*) (?:dirige|pilote|anime|gère|est responsable de) (?:l'atelier )?(\p{Lu}[\p{L}\d_-]*)\b"
        );
        for (regex, subject, leader) in [(passive, 1, 2), (active, 2, 1)] {
            for found in regex.captures_iter(text) {
                if found[leader].len() > 80 || matches!(&found[leader], "Qui" | "Quel" | "Quelle") {
                    continue;
                }
                let id = self.register(&found[subject])?;
                self.events[id].lead = Some(found[leader].to_owned());
            }
        }
        let named = rx!(
            r"\b(?:[Aa]telier|[Ss]ession|[Cc]oncert|[Ss]éance|[Cc]ours|[Ss]pectacle) (\p{Lu}[\p{L}\d_-]*)(?:[,:]| (?:est |a |compte |en salle |débute |commence ))"
        );
        for found in named.captures_iter(text) {
            self.register(&found[1])?;
        }
        Some(())
    }

    fn update_costs(&mut self, q: &str) {
        let labels = rx!(
            r"\b(?:(plafond|budget)|((?:frais|coûts?) fixes)|coût variable|chaque (?:inscrit|participant))\b"
        );
        let mut fields = labels.captures_iter(q).peekable();
        while let Some(label) = fields.next() {
            let start = label.get(0).unwrap().end();
            let end = fields
                .peek()
                .and_then(|next| next.get(0))
                .map_or(q.len(), |m| m.start());
            // Work back from the currency, not the first number in the
            // description. A year or a headcount may precede the amount.
            let field = rx!(r"[.!?;](?:\s|$)")
                .split(&q[start..end])
                .next()
                .unwrap_or("");
            let mut currencies = rx!(r"€|euros?\b").find_iter(field);
            let Some(unit) = currencies.next() else {
                continue;
            };
            let target = if label.get(1).is_some() {
                &mut self.cap
            } else if label.get(2).is_some() {
                &mut self.fixed
            } else {
                &mut self.variable
            };
            // Multiple amounts or malformed corrections invalidate the
            // previous value. They cannot silently restore the old budget.
            *target = if currencies.next().is_some() {
                None
            } else {
                rx!(r"(?:^|[\s:=])([+\d-][\d.,'/_ +\-]*)$")
                    .captures(&field[..unit.start()])
                    .and_then(|amount| cents(&amount[1]))
            };
        }
        self.set_gap(q);
    }

    // A transfer is one assertion. Later assertions in the same message
    // must still be replayed against the updated participant counts.
    fn transfer_attendance(&mut self, transfer: &str) -> Option<()> {
        if self.mentions(transfer).len() != 2 {
            return None;
        }
        let role = |pattern: &Regex| {
            let mut ids = pattern.captures_iter(transfer).filter_map(|found| {
                let name = found.get(1).or_else(|| found.get(2))?;
                self.event_id(name.as_str())
            });
            let id = ids.next()?;
            ids.all(|other| other == id).then_some(id)
        };
        let from = role(rx!(
            r"\b(?:(?:de |d')([\p{L}\d_-]+)|([\p{L}\d_-]+) transfère)\b"
        ))?;
        let to = role(rx!(
            r"\b(?:(?:vers |à )([\p{L}\d_-]+)|([\p{L}\d_-]+) reçoit)\b"
        ))?;
        let n = first_number(
            transfer,
            rx!(r"\b([\p{L}\d-]+) (?:personnes? |places? )?payant"),
        )?;
        if from == to || self.events[from].paying()? < n {
            return None;
        }
        let remaining = self.events[from].total?.checked_sub(n)?;
        let received = self.events[to].total?.checked_add(n)?;
        self.events[from].total = Some(remaining);
        self.events[to].total = Some(received);
        Some(())
    }

    pub(super) fn apply(&mut self, text: &str, q: &str) -> Option<()> {
        if let Some(found) = rx!(r"(?i:absent|manquant|inconnu)[^.!?]{0,48}(?i:écris|indique|réponds|utilise) ([\p{Lu}\d_-]+)\b").captures(text)
            .or_else(|| rx!(r"(?i:écris|indique|réponds|utilise) ([\p{Lu}\d_-]+)\b[^.!?]{0,48}(?i:absent|manquant|inconnu)").captures(text)) {
            if found[1].len() <= 16 { self.missing = Some(found[1].to_owned()); }
        }
        if q.starts_with("si ")
            || any(
                q,
                &[
                    "brouillon",
                    "hypothèse",
                    "sans effet",
                    "supposons",
                    " si ",
                    "hypothétique",
                    "hors festival",
                    "aucun changement",
                    "ne change pas",
                    "ne modifie pas",
                    "n'applique pas",
                    "pourrait ",
                    "aurait ",
                    "serait ",
                ],
            )
        {
            // A stated minimum interval can be a constraint on a proposed
            // schedule even when no actual rescheduling was approved.
            if q.contains("il faut au moins")
                && !any(q, &["hypothèse", "brouillon", "sans effet", "supposons"])
            {
                self.set_gap(q);
            }
            return Some(());
        }
        // A decimal separator inside a number is not a sentence boundary.
        // Normalize it before splitting, including for price corrections.
        let decimal = rx!(r"([0-9])\.([0-9])").replace_all(text.split('?').next()?, "$1,$2");
        let normalized = normalize_counts(&decimal)?;
        let text = normalized.as_str();
        let lower = text.to_lowercase();
        let facts = lower.as_str();
        self.discover(text)?;
        if self.events.is_empty() {
            return Some(());
        }
        self.update_costs(facts);
        let ids = self.mentions(facts);
        let Some(&first) = ids.first() else {
            return Some(());
        };

        if facts.contains("échangent")
            && any(facts, &["responsables", "animateurs", "intervenants"])
        {
            let other = *ids.get(1)?;
            let previous = self.events[first].lead.clone();
            self.events[first].lead = self.events[other].lead.clone();
            self.events[other].lead = previous;
            return Some(());
        }
        if facts.contains("prend la salle") {
            // Resolve every source before any destination. Cycles must not
            // overwrite the original room halfway through the operation.
            let mut moves = Vec::new();
            for pair in rx!(
                r"\b([\p{L}\d_-]+) (?:prend la salle|prend celle|celle) (?:de |d')([\p{L}\d_-]+)"
            )
            .captures_iter(facts)
            {
                let to = self.event_id(&pair[1])?;
                let from = self.event_id(&pair[2])?;
                moves.push((to, self.events[from].room.clone()?));
            }
            if moves.is_empty() {
                return None;
            }
            for (id, room) in moves {
                self.events[id].assign_room(&room);
            }
            return Some(());
        }

        let room = rx!(
            r"(?:en salle |[Ss]alle (?:est |devient |passe à )|(?:déplacée? |transférée? )?dans (?:la salle )?)([\p{Lu}\d][\p{L}\d_-]*)\b"
        );
        // A follow-up clause can use "il" or "elle" within the same
        // message. Never carry an implicit subject across separate turns.
        let mut subject = None;
        for sentence in text.split('?').next()?.split(['.', '!', ';']) {
            let sentence = sentence.trim();
            if sentence.is_empty() {
                continue;
            }
            let clause = sentence.to_lowercase();
            if any(&clause, &["transféré", "transfère"]) && clause.contains("payant") {
                self.transfer_attendance(&clause)?;
                subject = None;
                continue;
            }
            let continuation =
                rx!(r"^(?:(?:et|mais|puis|ensuite|alors|désormais|[\pL]+ment)\b,?\s+)+")
                    .replace(&clause, "");
            match self.mentions(&clause).as_slice() {
                [id] => subject = Some(*id),
                [] if rx!(r"^(?:il|elle|ils|elles|on|les autres|les suivants|sa|son|ses|celui-ci|celle-ci|ce dernier|cette dernière|le tarif|le prix|la salle|les places|tous|toutes|[0-9]+)\b").is_match(&continuation) || continuation.split_whitespace().next().and_then(integer).is_some() => (),
                _ => {
                    subject = None;
                    continue;
                }
            }
            let Some(id) = subject else {
                continue;
            };
            let event = &mut self.events[id];
            // Resolve positive and negative references in the same correction
            // before changing either the current or the original room.
            let mut assigned = None;
            let mut excluded = Vec::new();
            for cap in room.captures_iter(sentence) {
                let name = cap.get(1)?.as_str();
                let prefix = &sentence[..cap.get(0)?.start()];
                let clause = rx!(r"(?i),|\bmais\b").split(prefix).last()?;
                if name.len() > 80 {
                    return None;
                }
                if rx!(r"(?i)\b(?:pas|non|jamais|ni|(?:ne |n')\w+ plus)(?:\s+(?:encore|déjà|toujours|[\pL]+ment))*\s*$").is_match(clause) {
                    excluded.push(name);
                } else if assigned.replace(name).is_some_and(|prior| prior != name) {
                    return None;
                }
            }
            if let Some(name) = assigned {
                if excluded.contains(&name) {
                    return None;
                }
                event.assign_room(name);
            } else if event
                .room
                .as_deref()
                .is_some_and(|name| excluded.contains(&name))
            {
                event.room = None;
            }
            event.update_people(&clause)?;
            event.update_time(&clause)?;
        }
        Some(())
    }
}

impl Event {
    fn update_people(&mut self, q: &str) -> Option<()> {
        let people = rx!(
            r"\b([\p{L}\d-]+) (?:(?:personnes?|places?|participants?|inscrits?|spectateurs?) )?(payant(?:e|es|s)?|invit[eé](?:e|es|s)?|gratuit(?:s|es)?|participants?|inscrits?|spectateurs?|personnes?|places?)\b"
        );
        // A movement is a relation to a quantity, not a keyword anywhere
        // in a sentence. Count all candidates before parsing any number.
        let quantities: Vec<_> = people.captures_iter(q).collect();
        let first = quantities.first();
        let movement = |group: &regex::Captures<'_>| {
            let span = group.get(0).expect("quantity");
            let before = &q[..span.start()];
            let after = &q[span.end()..];
            let arrival = rx!(r"\bajout(?:e|ent|er)(?:\s+[\pL-]+)?\s+$").is_match(before)
                || rx!(r"^\s+(?:(?:de |d')\w+ )?(?:en plus|supplémentaires?|s'ajout(?:e|ent))\b")
                    .is_match(after);
            let departure = rx!(r"\b(?:annul|retir)(?:e|ent|er)(?:\s+[\pL-]+)?\s+$")
                .is_match(before)
                || rx!(r"^\s+(?:(?:de |d')\w+ )?(?:se désist\w*|annul(?:e|ent))\b").is_match(after);
            (arrival, departure)
        };
        let signed = quantities
            .iter()
            .any(|group| movement(group) != (false, false));
        let negative_count = quantities.iter().any(|group| {
            let span = group.get(0).expect("quantity");
            let before = &q[..span.start()];
            let after = &q[span.end()..];
            rx!(r"\b(?:pas|jamais|ni|non)(?:\s+(?:de|encore|[\pL]+ment))*\s*$").is_match(before)
                || (signed && rx!(r"^[^,;]*\b(?:pas|jamais|ni|non)\b").is_match(after))
        });
        if negative_count
            || (first.is_some()
                && !signed
                && rx!(r"\b(?:désist\w*|annul\w*|retir\w*|s'ajout\w*)\b").is_match(q))
        {
            return None;
        }
        if signed {
            let change = first?;
            let (arrival, departure) = movement(&change);
            if quantities.len() != 1 || departure == arrival {
                return None;
            }
            let count = integer(&change[1])?;
            let kind = change.get(2)?.as_str();
            let delta = if departure { -count } else { count };
            let remaining = self.total?.checked_add(delta)?;
            if remaining < 0 {
                return None;
            }
            if kind.starts_with("payant") {
                if departure && self.paying()? < count {
                    return None;
                }
            } else if kind.starts_with("invit") || kind.starts_with("gratuit") {
                self.free = Some(self.free?.checked_add(delta)?);
            } else if arrival || self.free != Some(0) {
                self.free = None;
            }
            self.total = Some(remaining);
        } else if let Some(n) = first_number(
            q,
            rx!(r"\b([\p{L}\d-]+) (?:inscrits?|participants?|spectateurs?)\b"),
        ) {
            let total = rx!(r"^(?:inscrits?|participants?|spectateurs?)$");
            if quantities
                .iter()
                .filter(|group| total.is_match(&group[2]))
                .count()
                > 1
            {
                return None;
            }
            self.total = Some(n);
            self.free = if any(q, &["tous payants", "aucun invité", "toutes payantes"]) {
                Some(0)
            } else {
                first_number(
                    q,
                    rx!(r"\b([\p{L}\d-]+) (?:sont |est )?(?:invit[eé]s?|gratuit(?:s|es)?)\b"),
                )
            };
        } else if let Some(n) = first_number(q, rx!(r"\b([\p{L}\d-]+) (?:invités?|gratuits?)\b")) {
            if any(q, &["paient", "paie ", "deviennent payant"]) {
                self.free = Some(self.free? - n);
            } else if rx!(r"\b(?:compte|dénombre|comprend|accueille|a|il y a|passe à|désormais)\b")
                .is_match(q)
            {
                self.free = Some(n);
            } else {
                self.free = None;
            }
        }
        if self
            .free
            .is_some_and(|n| n < 0 || self.total.is_some_and(|t| t < n))
        {
            return None;
        }
        // A monetary amount in the event's clause is not enough to
        // change its ticket price. Require an explicit payment or price.
        let payment = rx!(
            r"\b(?:paient|paie|payant(?:e|es|s)? à|places?(?: [\pL'-]+){0,4} coûte(?:nt)?(?: [\pL'-]+){0,2}|(?:tarifs?|billets?|tickets?|entrées?|prix)(?: [\pL'-]+){0,6}) ([\d., ]+) *(?:€|euros?\b)"
        );
        let unit_price =
            rx!(r"\b(?:à|de) ([\d., ]+) *(?:€|euros?) par (?:place payante|billet|entrée)\b");
        if let Some(amount) = payment.captures(q).or_else(|| unit_price.captures(q)) {
            // The ticket ledger uses whole euros. Never keep a stale
            // integer if a later price has a fractional component.
            self.price = cents(&amount[1]).filter(|n| n % 100 == 0).map(|n| n / 100);
        }
        Some(())
    }

    fn update_time(&mut self, q: &str) -> Option<()> {
        let start = rx!(
            r"(?:commence(?:ra)?|débute(?:ra)?|prévu[e]?|début|démarre(?:ra)?)(?: finalement| désormais| est| fixé| maintenant)* à (\d{1,2}) ?[:h] ?(\d{2})\b"
        );
        if let Some(t) = start.captures(q) {
            let h = integer(&t[1])?;
            let m = integer(&t[2])?;
            if h >= 24 || m >= 60 {
                return None;
            }
            self.start = Some(h * 60 + m);
        }
        // Bind uncertainty to this duration, not to an audience, date or
        // budget mentioned elsewhere in the sentence.
        let duration = rx!(
            r"\b(?:pour|dure(?:ra)?|durée de|pendant) (?:(en moyenne|à peu près|environ|approximativement|au (?:moins|plus)|près de|plus ou moins|(?:au )?(?:maximum|minimum)) )?([\p{L}\d-]+) (heures?|h|minutes?|min)\b"
        );
        if let Some(h) = duration.captures(q) {
            let rest = &q[h.get(0)?.end()..];
            let after =
                rx!(r"^(?:et\s+)?(?:demie?|(?:un )?quart|trois quarts|\d+(?: min(?:utes?)?)?)\b")
                    .replace(rest.trim_start(), "");
            if h.get(1).is_some() || rx!(r"^(?:en moyenne|à peu près|environ|approximativement|au (?:moins|plus)|près de|plus ou moins|(?:au )?(?:maximum|minimum))\b").is_match(after.trim_start_matches([' ', ','])) {
                self.duration = None;
                return Some(());
            }
            if h[3].starts_with("min") {
                self.duration = integer(&h[2]);
                return Some(());
            }
            // Validate the entire modifier. An unsupported correction must
            // invalidate the old duration, never silently round to whole hours.
            // Stop at the next phrase, not at an arbitrary word inside
            // the duration. A location can follow any complete duration.
            let tail = rx!(r",\s+|\s+(?:en|dans|à|au|aux|avec|sans|pour|sur|chez)\b")
                .split(rest)
                .next()?
                .trim();
            let minutes = match tail.strip_prefix("et ").unwrap_or(tail) {
                "" => Some(0),
                "quart" | "un quart" => Some(15),
                "demie" | "demi" => Some(30),
                "trois quarts" => Some(45),
                value => integer(
                    value
                        .strip_suffix(" minutes")
                        .or_else(|| value.strip_suffix(" minute"))
                        .or_else(|| value.strip_suffix(" min"))
                        .unwrap_or(value),
                )
                .filter(|&m| m < 60),
            };
            self.duration = integer(&h[2]).zip(minutes).map(|(h, m)| h * 60 + m);
        }
        Some(())
    }
}
