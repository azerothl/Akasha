//! Replay only explicit user statements about a named delivery round.
//! Times, balances and charges are derived together after each amendment,
//! so waiting at a closed stop can offset a shorter drive.
use regex::Regex;
use std::sync::LazyLock;

macro_rules! rx {
    ($($source:literal),+ $(,)?) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(concat!($($source),+)).unwrap());
        &*RE
    }};
}

mod parse;

#[derive(Debug)]
struct Stop {
    name: String,
    drive: i64,
    service: i64,
    opening: Option<i64>,
    load: Option<i64>,
    pickup: i64,
}

#[derive(Debug)]
struct Round {
    name: String,
    departure: i64,
    stops: Vec<Stop>,
    home: i64,
    capacity: Option<i64>,
    // Fixed and per-unit price in cents.
    tariff: Option<(i64, i64)>,
}

struct Visit {
    arrive: i64,
    wait: i64,
    leave: i64,
}

fn time(n: i64) -> String {
    format!("{:02}:{:02}", n / 60, n % 60)
}

fn mentions(text: &str, name: &str) -> bool {
    let name = name.to_lowercase();
    text.split(|c: char| !c.is_alphanumeric() && c != '-')
        .any(|token| token == name)
}

fn unique<T>(items: impl IntoIterator<Item = T>) -> Option<T> {
    let mut it = items.into_iter();
    let item = it.next()?;
    it.next().is_none().then_some(item)
}

impl Round {
    fn schedule(&self) -> Option<(Vec<Visit>, i64)> {
        let mut clock = self.departure;
        if clock < 0 {
            return None;
        }
        let mut visits = Vec::new();
        for stop in &self.stops {
            let arrive = clock + stop.drive;
            let wait = (stop.opening.unwrap_or(0) - arrive).max(0);
            clock = arrive + wait + stop.service;
            visits.push(Visit {
                arrive,
                wait,
                leave: clock,
            });
        }
        let finish = clock + self.home;
        // An overnight opening or a day boundary requires explicit dates.
        (finish < 24 * 60).then_some((visits, finish))
    }

    fn price(&self, count: i64) -> Option<String> {
        let (fixed, unit) = self.tariff?;
        let amount = fixed.checked_add(unit.checked_mul(count)?)?;
        Some(format!("{},{:02}", amount / 100, amount % 100))
    }

    fn index(&self, name: &str) -> Option<usize> {
        self.stops
            .iter()
            .position(|s| s.name.to_lowercase() == name)
    }

    fn answer(&self, text: &str, baseline: Option<i64>) -> Option<String> {
        let (visits, finish) = self.schedule()?;
        let total = || self.stops.iter().map(|s| s.load).sum::<Option<i64>>();
        let target = || {
            if self.stops.len() == 1 {
                Some(0)
            } else {
                unique(
                    self.stops
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| mentions(text, &s.name))
                        .map(|(i, _)| i),
                )
            }
        };
        let is_return = text.contains("retour") || text.contains("rentr");
        if text.contains("conduite")
            && (text.contains("total") || text.contains("durée de conduite"))
        {
            return Some((self.home + self.stops.iter().map(|s| s.drive).sum::<i64>()).to_string());
        }
        if text.contains("bilan")
            && text.contains("départ")
            && is_return
            && text.contains("prix")
            && text.contains("vides")
        {
            let load = total()?;
            let empties = self.stops.iter().map(|s| s.pickup).sum::<i64>();
            let mut fields = [
                (text.find("départ")?, time(self.departure)),
                (text.find("retour")?, time(finish)),
                (
                    text.find("pleines").or_else(|| text.find("livrés"))?,
                    load.to_string(),
                ),
                (text.find("vides")?, empties.to_string()),
                (text.find("prix")?, self.price(load)?),
            ];
            fields.sort_unstable_by_key(|(i, _)| *i);
            let sep = [" | ", "|", " / ", "/", " ; ", ";"]
                .into_iter()
                .find(|s| text.contains(s))?;
            return Some(fields.map(|(_, v)| v).join(sep));
        }
        if text.contains("kilométrage")
            && text.contains("déduire")
            && text.contains("oui")
            && text.contains("non")
        {
            return Some("NON".to_owned());
        }
        if (text.contains("libres") || text.contains("disponibles")) && text.contains("départ") {
            let load = total()?;
            let free = self.capacity? - load;
            if free < 0 {
                return None;
            }
            if let (Some(a), Some(b)) = (text.find("pleines"), text.find("libres")) {
                if text.contains('/') {
                    return Some(if a < b {
                        format!("{load}/{free}")
                    } else {
                        format!("{free}/{load}")
                    });
                }
            }
            return Some(free.to_string());
        }
        if text.contains("occupées") || (text.contains("reste") && text.contains("à livrer")) {
            // In "pick up in A, then how full after B" only B is the
            // observation point. Pickups occupy space but are not new goods.
            let i = rx!(
                r"(?:départ de |départ d'|déposé (?:les )?(?:caisses|colis|cartons) ",
                r"(?:de |d'))([\pL0-9-]+)",
            )
            .captures_iter(text)
            .last()
            .and_then(|c| self.index(&c[1]))
            .or_else(target)?;
            let remaining = self.stops[i + 1..]
                .iter()
                .map(|s| s.load)
                .sum::<Option<i64>>()?;
            let empty = self.stops[..=i].iter().map(|s| s.pickup).sum::<i64>();
            return Some(
                (if text.contains("occupées") {
                    remaining + empty
                } else {
                    remaining
                })
                .to_string(),
            );
        }
        if (text.contains("montant")
            || text.contains("prix total")
            || text.contains("facture totale"))
            && ![
                "remise",
                "taxe",
                "coût du carburant",
                "réparation",
                "réduction",
                "tva",
            ]
            .iter()
            .any(|p| text.contains(p))
        {
            return self.price(total()?);
        }
        if let Some(before) = baseline {
            if text.contains("gagner") && is_return {
                return Some((before - finish).to_string());
            }
        }
        if is_return && text.contains("marge") {
            let deadline = rx!(r"avant (\d{1,2}[:h]\d\d)").captures(text)?;
            let margin = parse::clock(&deadline[1])? - finish;
            if text.contains("heure de retour") || text.contains("hh:mm") {
                return Some(if text.find("marge")? < text.find("retour")? {
                    format!("{margin}/{}", time(finish))
                } else {
                    format!("{}/{margin}", time(finish))
                });
            }
            return Some(margin.to_string());
        }
        if text.contains("arrivée") || text.contains("arrive à") {
            let i = match rx!(r"arrivée à ([\pL0-9-]+)").captures(text) {
                Some(c) if c[1].starts_with("cette") || c[1].starts_with("l'") => target()?,
                Some(c) => self.index(&c[1])?,
                None => target()?,
            };
            let arrival = time(visits[i].arrive);
            return Some(if text.contains("nom") {
                format!("{} {arrival}", self.stops[i].name)
            } else {
                arrival
            });
        }
        if text.contains("attend-on")
            || text.contains("minutes d'attente")
            || text.contains("temps d'attente")
        {
            let wait = visits[target()?].wait;
            return Some(if is_return {
                format!("{wait}/{}", time(finish))
            } else {
                wait.to_string()
            });
        }
        if text.contains("service")
            && (text.contains("se termine") || text.contains("fin du service"))
        {
            return Some(time(visits[target()?].leave));
        }
        if is_return && (text.contains("heure") || text.contains("hh:mm")) {
            return Some(time(finish));
        }
        None
    }
}

fn clean(text: &str) -> String {
    let text = rx!(r#"[«“"][^»”"]*[»”"]|\x60[^\x60]*\x60"#).replace_all(
        text,
        |c: &regex::Captures<'_>| {
            let quoted = c[0].trim_matches(['«', '»', '“', '”', '"']);
            if quoted.trim() == "|" {
                quoted.to_owned()
            } else {
                " ".to_owned()
            }
        },
    );
    text.replace('’', "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn compare(rounds: &[Round]) -> Option<String> {
    let [a, b] = rounds else {
        return None;
    };
    let (ta, tb) = (a.schedule()?.1, b.schedule()?.1);
    if ta == tb {
        return None;
    }
    Some(format!(
        "{} {}",
        if ta < tb { &a.name } else { &b.name },
        (ta - tb).abs()
    ))
}

pub(super) fn evidence(turns: &[&str], question: &str) -> Option<String> {
    if question.len() > 4096
        || turns.len() > 256
        || !turns
            .iter()
            .copied()
            .chain([question])
            .any(|s| s.contains("tournée") || s.contains("Tournée"))
    {
        return None;
    }
    let mut rounds: Vec<Round> = Vec::new();
    let mut distance_known = false;
    for (n, original) in turns.iter().copied().chain([question]).enumerate() {
        let current = n == turns.len();
        if original.len() > 8192 {
            return None;
        }
        let clean = clean(original);
        let text = clean.to_lowercase();
        let hypothetical = [
            "hypothèse",
            "sans effet",
            "supposons",
            "si on prenait",
            "si on partait",
            "si le départ",
            "si on décalait",
            "envisagé",
            "simulation",
            "aurait",
            "si on avançait",
            "si on reculait",
            "si on changeait",
            "sans modifier",
            "imaginons",
            "non validé",
            "brouillon",
        ]
        .iter()
        .any(|p| text.contains(p));
        if (hypothetical && !current)
            || [
                "sans rapport",
                "hors tournée",
                "à part,",
                "sans effet sur nos tournées",
                "autre sujet",
            ]
            .iter()
            .any(|p| text.contains(p))
        {
            continue;
        }
        if !current && rx!(r"(?i)\b(?:km|kilomètres?|vitesse|kilométrage)\b").is_match(&text) {
            distance_known = true;
        }
        if current
            && text.contains("kilométrage")
            && (distance_known || text.chars().any(|c| c.is_ascii_digit()))
        {
            return None;
        }
        if let Some(mut round) = parse::definition(&clean) {
            if rounds.len() >= 16
                || rounds
                    .iter()
                    .any(|r| r.name.to_lowercase() == round.name.to_lowercase())
            {
                return None;
            }
            round.amend(&text)?;
            if current {
                return round.answer(&text, None);
            }
            rounds.push(round);
            continue;
        }
        if rounds.is_empty() {
            continue;
        }
        // An unparsed new definition or explicit reset could otherwise
        // cause an answer to use the previous manifest for a different trip.
        if (text.contains("tournée")
            && (text.contains("part du dépôt") || text.contains("quitte le dépôt")))
            || [
                "oublie la tournée",
                "supprime la tournée",
                "annule la tournée",
                "efface la tournée",
            ]
            .iter()
            .any(|w| text.contains(w))
        {
            return None;
        }
        if current
            && text.contains("quelle tournée")
            && text.contains("première")
            && text.contains("avance")
        {
            return compare(&rounds);
        }
        let named = rounds
            .iter()
            .enumerate()
            .filter(|(_, r)| mentions(&text, &r.name))
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        let by_stop = || {
            unique(
                rounds
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r.stops.iter().any(|s| mentions(&text, &s.name)))
                    .map(|(i, _)| i),
            )
        };
        let choice = match named.as_slice() {
            [i] => Some(*i),
            [] => by_stop().or_else(|| {
                (rounds.len() == 1
                    && [
                        "tournée",
                        "au dépôt",
                        "caisses",
                        "de conduite",
                        "sur le trajet",
                    ]
                    .iter()
                    .any(|p| text.contains(p)))
                .then_some(0)
            }),
            _ => None,
        };
        let Some(i) = choice else {
            // An unassignable edit could affect any of the later totals.
            if [
                "ouvre à",
                "commande ",
                "tarif passe",
                "départ est",
                "quantité de",
                "transporte ",
            ]
            .iter()
            .any(|w| text.contains(w))
            {
                return None;
            }
            continue;
        };
        let baseline = if hypothetical {
            Some(rounds[i].schedule()?.1)
        } else {
            None
        };
        let changed = rounds[i].amend(&text)?;
        if current {
            if hypothetical && !changed {
                return None;
            }
            return rounds[i].answer(&text, baseline);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::evidence;

    const MULTI:&str="Tournée de livraison Atlas. Le camion part du dépôt à 06:20 pour Roche, puis Bel-Air, avant de rentrer. Les trajets durent 20, 15 et 12 minutes. Les arrêts durent 10 et 8 minutes.";
    const SINGLE:&str="Tournée Delta. Le fourgon quitte le dépôt à 07:10, roule 18 minutes jusqu'à la seule étape, Vigne, y passe 6 minutes puis rentre en 11 minutes.";
    const LOAD:&str="Atlas transporte 12 colis pour Roche et 19 pour Bel-Air. Le camion peut transporter 45 colis.";
    const PRICE: &str = "Atlas facture 10,05 € plus 0,07 € par colis.";

    #[test]
    fn arrival_before_waiting_and_changed_departure() {
        let turns = [MULTI, "Bel-Air ouvre à 07:10."];
        assert_eq!(
            evidence(&turns, "Combien de minutes d'attente à Bel-Air ?").as_deref(),
            Some("5")
        );
        assert_eq!(
            evidence(
                &turns,
                "Atlas, le départ est avancé de 5 minutes. Heure d’arrivée à Bel-Air ?"
            )
            .as_deref(),
            Some("07:00")
        );
        assert_eq!(
            evidence(
                &turns,
                "Atlas, quelle heure de retour et quelle marge avant 07:20 ?"
            )
            .as_deref(),
            Some("07:30/-10")
        );
    }

    #[test]
    fn separate_rounds_and_reversible_hypotheses() {
        let scenario="Hypothèse. Une déviation raccourcirait de dix minutes le trajet entre Roche et Bel-Air. Combien de minutes gagnerait-on sur le retour au dépôt ?";
        let mut turns = vec![MULTI, "Bel-Air ouvre à 07:10.", SINGLE];
        assert_eq!(evidence(&turns, scenario).as_deref(), Some("0"));
        turns.push(scenario);
        turns.push("Exemple cité « Roche ouvre à 22:00. »");
        turns.push("Bel-Air ouvre désormais à 06:00.");
        // The schedule must still be computed from the original travel time.
        assert_eq!(
            evidence(&turns, "Heure de retour pour Atlas ?").as_deref(),
            Some("07:25")
        );
        assert_eq!(
            evidence(&turns, "Nom et heure d'arrivée pour Delta ?").as_deref(),
            Some("Vigne 07:28")
        );
        assert_eq!(
            evidence(
                &turns,
                "Quelle tournée rentre la première et avec quelle avance ?"
            )
            .as_deref(),
            Some("Atlas 20")
        );
        assert_eq!(
            evidence(&turns, "Quelle heure de retour de Delta ?").as_deref(),
            Some("07:45")
        );
    }

    #[test]
    fn bill_does_not_count_returned_containers() {
        let change = "Roche commande deux colis de moins et Bel-Air quatre de plus.";
        let mut turns = vec![
            MULTI,
            LOAD,
            PRICE,
            change,
            "À Roche, le camion récupère 2 colis vides.",
        ];
        assert_eq!(
            evidence(&turns, "Atlas, places libres au départ ?").as_deref(),
            Some("12")
        );
        assert_eq!(
            evidence(&turns, "Places occupées au départ de Roche ?").as_deref(),
            Some("25")
        );
        assert_eq!(
            evidence(&turns, "Quel montant pour Atlas ?").as_deref(),
            Some("12,36")
        );
        turns.push("Sur Atlas, remplace la quantité de Roche par 5.");
        assert_eq!(
            evidence(&turns, "Quel montant pour Atlas ?").as_deref(),
            Some("12,01")
        );
        turns.push("Bel-Air commande 99 colis de moins.");
        assert_eq!(evidence(&turns, "Quel montant pour Atlas ?"), None);
    }

    #[test]
    fn revised_rate_and_service_duration_are_independent() {
        let turns = [
            MULTI,
            LOAD,
            PRICE,
            "Atlas, le forfait passe à 12 €.",
            "Atlas, le tarif unitaire passe à 0,03 €.",
            "Le service à Roche dure désormais 18 minutes.",
        ];
        assert_eq!(
            evidence(&turns, "Prix total pour Atlas ?").as_deref(),
            Some("12,93")
        );
        assert_eq!(
            evidence(&turns, "Heure de retour pour Atlas ?").as_deref(),
            Some("07:33")
        );
        assert_eq!(
            evidence(&[SINGLE], "Heure d'arrivée à Roche pour Delta ?"),
            None
        );
    }

    #[test]
    fn varied_quantities_and_a_long_gap_before_a_reordered_summary() {
        for load in 1..=16 {
            let cargo = format!("Atlas transporte {load} colis pour Roche et 12 pour Bel-Air.");
            let mut history = vec![MULTI, &cargo, PRICE];
            history.extend(["Question sans rapport avec le transport."; 54]);
            history.push("Bel-Air commande quatre de moins.");
            let cost = 1005 + 7 * (load + 8);
            let expected = format!(
                "{},{:02} | {} | 0 | 07:25 | 06:20",
                cost / 100,
                cost % 100,
                load + 8
            );
            let result = evidence(
                &history,
                "Bilan Atlas : prix, colis livrés, colis vides, retour, départ. Sépare par « | ».",
            );
            assert_eq!(result, Some(expected));
        }
    }

    #[test]
    fn insufficient_or_ambiguous_evidence_is_not_a_zero() {
        assert_eq!(evidence(&[MULTI, PRICE], "Montant pour Atlas ?"), None);
        assert_eq!(
            evidence(&[MULTI], "Heure d'arrivée à Sablé pour Atlas ?"),
            None
        );
        assert_eq!(
            evidence(
                &[MULTI],
                "Hypothèse sur Atlas. Combien de minutes gagnerait-on sur le retour ?"
            ),
            None
        );
        assert_eq!(
            evidence(
                &[MULTI, LOAD, PRICE],
                "Exemple de facture sans rapport, quel montant ?"
            ),
            None
        );
        assert_eq!(
            evidence(&[MULTI, SINGLE], "Heure de retour au dépôt ?"),
            None
        );
        assert_eq!(
            evidence(&[MULTI, SINGLE], "Comment évaluer les tarifs ?"),
            None
        );
        assert_eq!(
            evidence(
                &[MULTI, "Atlas parcourt 52 km."],
                "Peut-on déduire le kilométrage d'Atlas ? OUI ou NON."
            ),
            None
        );
    }
}
