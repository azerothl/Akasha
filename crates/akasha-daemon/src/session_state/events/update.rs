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
            let text = &q[start..end];
            let Some(amount) =
                rx!(r"^[^\d.!?;€+-]{0,64}([+\d-][^!?;€\pL]*)(?:€|euros?\b)").captures(text)
            else {
                continue;
            };
            let target = if label.get(1).is_some() {
                &mut self.cap
            } else if label.get(2).is_some() {
                &mut self.fixed
            } else {
                &mut self.variable
            };
            *target = cents(&amount[1]);
        }
        self.set_gap(q);
    }

    pub(super) fn apply(&mut self, text: &str, q: &str) -> Option<()> {
        if let Some(found) = rx!(r"(?:absent|manquant|inconnu)[^.!?]{0,48}(?:écris|indique|réponds|utilise) ([\p{Lu}\d_-]+)\b").captures(text) {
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
        let facts = q.split('?').next()?;
        self.discover(text.split('?').next()?)?;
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

        if any(facts, &["transféré", "transfère"]) && facts.contains("payant") {
            let n = first_number(
                facts,
                rx!(r"\b([\p{L}\d-]+) (?:personnes? |places? )?payant"),
            )?;
            let next = *ids.get(1)?;
            if self.events[first].paying()? < n {
                return None;
            }
            self.events[first].total = Some(self.events[first].total? - n);
            self.events[next].total = Some(self.events[next].total? + n);
            return Some(());
        }
        let room = rx!(
            r"(?:en salle |[Ss]alle (?:est |devient |passe à )|(?:déplacée? |transférée? )?dans (?:la salle )?)([\p{Lu}\d][\p{L}\d_-]*)\b"
        );
        // A follow-up clause can use "il" or "elle" within the same
        // message. Never carry an implicit subject across separate turns.
        let mut subject = None;
        for sentence in text.split('?').next()?.split(['.', '!', ';']) {
            let clause = sentence.to_lowercase();
            match self.mentions(&clause).as_slice() {
                [id] => subject = Some(*id),
                [] => (),
                _ => {
                    subject = None;
                    continue;
                }
            }
            let Some(id) = subject else {
                continue;
            };
            let event = &mut self.events[id];
            if let Some(cap) = room.captures(sentence) {
                if cap[1].len() > 80 {
                    return None;
                }
                event.assign_room(&cap[1]);
            }
            event.update_people(&clause)?;
            event.update_time(&clause)?;
        }
        Some(())
    }
}

impl Event {
    fn update_people(&mut self, q: &str) -> Option<()> {
        if let Some(n) = first_number(
            q,
            rx!(r"\b([\p{L}\d-]+) (?:inscrits?|participants?|spectateurs?)\b"),
        ) {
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
            } else if any(q, &["en plus", "supplémentaire", "ajoute", "s'ajoutent"]) {
                self.total = Some(self.total? + n);
                self.free = Some(self.free? + n);
            }
        } else if let Some(n) =
            first_number(q, rx!(r"\b([\p{L}\d-]+) (?:personnes? |places? )?payant"))
        {
            if any(q, &["désist", "annulent", "annule ", "retire"]) {
                self.total = Some(self.total? - n);
            }
        }
        if self
            .free
            .is_some_and(|n| n < 0 || self.total.is_some_and(|t| t < n))
        {
            return None;
        }
        if !q.contains("par inscrit") {
            // No cent rounding: if a decimal price is supplied, the previous
            // integer value is no longer evidence for a new receipt.
            if rx!(r"\d+,\d+ *(?:€|euros?)").is_match(q) {
                self.price = None;
            } else if let Some(n) = first_number(
                q,
                rx!(r"(?:paient|paie|coûte|à|tarif de|tarif est de) (\d+) *(?:€|euros?)"),
            ) {
                self.price = Some(n);
            }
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
        if let Some(n) = first_number(
            q,
            rx!(r"\b(?:pour|dure(?:ra)?|durée de|pendant) ([\p{L}\d-]+) minutes?\b"),
        ) {
            self.duration = Some(n);
        }
        if let Some(h) =
            rx!(r"\b(?:pour|dure(?:ra)?|durée de|pendant) ([\p{L}\d-]+) (?:heures?|h)\b")
                .captures(q)
        {
            // Validate the entire modifier. An unsupported correction must
            // invalidate the old duration, never silently round to whole hours.
            // Stop at the next phrase, not at an arbitrary word inside
            // the duration. A location can follow any complete duration.
            let tail = rx!(r",\s+|\s+(?:en|dans|à|au|aux|avec|sans|pour|sur|chez)\b")
                .split(&q[h.get(0)?.end()..])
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
            self.duration = integer(&h[1]).zip(minutes).map(|(h, m)| h * 60 + m);
        }
        Some(())
    }
}
