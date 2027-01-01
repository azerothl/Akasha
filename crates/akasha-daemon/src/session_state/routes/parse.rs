//! Grammar for a restricted subset of French route descriptions.
use super::{LazyLock, Regex, Round, Stop};

pub(super) fn clock(s: &str) -> Option<i64> {
    let (h, m) = s.split_once([':', 'h'])?;
    let (h, m) = (h.parse::<i64>().ok()?, m.parse::<i64>().ok()?);
    ((0..24).contains(&h) && (0..60).contains(&m)).then_some(60 * h + m)
}

fn amount(s: &str) -> Option<i64> {
    let (whole, frac) = s.split_once([',', '.']).unwrap_or((s, "0"));
    Some(number(whole)? * 100 + number(frac)? * if frac.len() == 1 { 10 } else { 1 })
}

fn number(s: &str) -> Option<i64> {
    const SMALL: [&str; 17] = [
        "zéro", "un", "deux", "trois", "quatre", "cinq", "six", "sept", "huit", "neuf", "dix",
        "onze", "douze", "treize", "quatorze", "quinze", "seize",
    ];
    match s {
        "une" => Some(1),
        "vingt" => Some(20),
        "trente" => Some(30),
        _ => SMALL
            .iter()
            .position(|&w| w == s)
            .map(|i| i as i64)
            .or_else(|| {
                s.parse::<i64>()
                    .ok()
                    .filter(|n| (0..=1_000_000).contains(n))
            }),
    }
}

fn sequence(s: &str) -> Option<Vec<i64>> {
    s.replace(" et ", ", ")
        .split(',')
        .map(|n| number(n.trim()))
        .collect()
}

pub(super) fn definition(text: &str) -> Option<Round> {
    let title = rx!(
        r"(?i)\btournée (?:fictive |de livraison |indépendante )?(?:appelée ",
        r"|nommée |baptisée )?([\pL0-9-]+)",
    )
    .captures(text)?;
    let start = rx!(
        r"(?i)(?:part|quitte|départ)(?: de| du| le)? ",
        r"(?:dépôt|garage|centre) à (\d{1,2}[:h]\d\d)",
    )
    .captures(text)?;
    let departure = clock(&start[1])?;
    let desc = &text[start.get(0)?.end()..];
    let (names, mut legs, service) = if let Some(c) = rx!(
        r"(?i)(?:roule|conduit) (\w+) minutes? jusqu'(?:à la seule étape, ",
        r"|à |au )([\pL0-9-]+), (?:y |sur place )?(?:passe|reste) (\w+) ",
        r"minutes? puis (?:rentre|revient|retourne)(?: directement)? en ",
        r"(\w+) minutes?",
    )
    .captures(desc)
    {
        (
            vec![c[2].to_owned()],
            vec![number(&c[1].to_lowercase())?, number(&c[4].to_lowercase())?],
            vec![number(&c[3].to_lowercase())?],
        )
    } else {
        let line = desc.split(['.', ';']).next()?;
        let names: Vec<_> = rx!(r"(?i)(?:pour |vers |puis )(?:à )?([\pL0-9-]+)")
            .captures_iter(line)
            .map(|c| c[1].to_owned())
            .filter(|n| !matches!(n.as_str(), "rentre" | "retour" | "revient"))
            .collect();
        let lower = desc.to_lowercase();
        let driving = rx!(
            r"(?:trajets|temps de conduite|tronçons) (?:durent|sont ",
            r"de|prennent) (?:respectivement )?([^.;]+?) minutes?",
        )
        .captures(&lower)?;
        let stops = rx!(
            r"(?:service|services|arrêts)(?: sur place)? ",
            r"(?:prend|prennent|dure|durent|est de|sont de) (?:respectivement ",
            r")?([^.;]+?) minutes?",
        )
        .captures(&lower)?;
        (names, sequence(&driving[1])?, sequence(&stops[1])?)
    };
    let home = legs.pop()?;
    if names.is_empty()
        || names.len() > 32
        || names.len() != legs.len()
        || names.len() != service.len()
    {
        return None;
    }
    let mut stops: Vec<Stop> = Vec::new();
    for ((name, drive), service) in names.into_iter().zip(legs).zip(service) {
        if stops
            .iter()
            .any(|s| s.name.to_lowercase() == name.to_lowercase())
        {
            return None;
        }
        stops.push(Stop {
            name,
            drive,
            service,
            opening: None,
            load: None,
            pickup: 0,
        });
    }
    Some(Round {
        name: title[1].to_owned(),
        departure,
        stops,
        home,
        capacity: None,
        tariff: None,
    })
}

impl Round {
    fn leg(&mut self, from: &str, to: &str) -> Option<&mut i64> {
        let i = self.index(from)?;
        if self.index(to)? != i + 1 {
            return None;
        }
        Some(&mut self.stops[i + 1].drive)
    }

    pub(super) fn amend(&mut self, text: &str) -> Option<bool> {
        let mut shifted = false;
        for c in rx!(
            r"(?:service|arrêt) (?:de |d'|à )([\pL0-9-]+) (?:dure|prend|passe ",
            r"à) (?:désormais )?(\w+) minutes?",
        )
        .captures_iter(text)
        {
            let i = self.index(&c[1])?;
            self.stops[i].service = number(&c[2])?;
            shifted = true;
        }
        for c in rx!(
            r"(?:ouverture (?:de |d')([\pL0-9-]+)|([\pL0-9-]+) ",
            r"(?:ouvre|ouvrira|est ouvert))(?: finalement| désormais)? à ",
            r"(\d{1,2}[:h]\d\d)",
        )
        .captures_iter(text)
        {
            let i = self.index(c.get(1).or_else(|| c.get(2))?.as_str())?;
            shifted = true;
            self.stops[i].opening = Some(clock(&c[3])?);
        }
        if let Some(c) = rx!(
            r"départ (?:est )?(?:désormais |finalement )?(?:fixé |déplacé )?à ",
            r"(\d{1,2}[:h]\d\d)",
        )
        .captures(text)
        {
            shifted = true;
            self.departure = clock(&c[1])?;
        }
        if let Some(c) = rx!(r"départ (?:est )?(repoussé|retardé|décalé|avancé) de (\w+) minutes?")
            .captures(text)
        {
            shifted = true;
            self.departure += number(&c[2])? * if &c[1] == "avancé" { -1 } else { 1 };
        }
        for c in rx!(
            r"(?:trajet|tronçon) (?:de |d'|entre )([\pL0-9-]+) (?:à|et) ",
            r"([\pL0-9-]+) (?:dure|prend|passe à) (?:désormais |maintenant ",
            r")?(\w+) minutes?",
        )
        .captures_iter(text)
        {
            shifted = true;
            *self.leg(&c[1], &c[2])? = number(&c[3])?;
        }
        if let Some(c) = rx!(
            r"(raccourci(?:rait|t)|allonge(?:rait)?) de (\w+) minutes? le ",
            r"trajet (?:entre |de )([\pL0-9-]+) (?:et|à) ([\pL0-9-]+)",
        )
        .captures(text)
        {
            shifted = true;
            let leg = self.leg(&c[3], &c[4])?;
            *leg += number(&c[2])? * if c[1].starts_with("raccour") { -1 } else { 1 };
            if *leg < 0 {
                return None;
            }
        }
        if let Some(c) = rx!(
            r"(?:accepte|contient|capacité de|peut (?:transporter|charger)) ",
            r"(\w+) (?:caisses|colis|cartons|places)",
        )
        .captures(text)
        {
            self.capacity = Some(number(&c[1])?);
        }
        if [
            "transporte",
            "livre",
            "charge",
            "caisses pour",
            "colis pour",
            "cartons pour",
        ]
        .iter()
        .any(|p| text.contains(p))
        {
            for c in rx!(r"\b([0-9]+)(?: caisses?| colis| cartons?)? pour ([\pL0-9-]+)")
                .captures_iter(text)
            {
                let i = self.index(&c[2])?;
                self.stops[i].load = Some(number(&c[1])?);
            }
        }
        for c in rx!(
            r"(?:quantité|commande|celle|livraison) (?:de |d')([\pL0-9-]+) ",
            r"(?:par|à|passe à) (\w+)",
        )
        .captures_iter(text)
        {
            let i = self.index(&c[1])?;
            self.stops[i].load = Some(number(&c[2])?);
        }
        for c in rx!(
            r"\b([\pL0-9-]+) (?:commande |reçoit |demande )?(\w+) (?:caisses? ",
            r"|colis |cartons? )?de (plus|moins)",
        )
        .captures_iter(text)
        {
            let i = self.index(&c[1])?;
            let load = self.stops[i].load? + number(&c[2])? * if &c[3] == "plus" { 1 } else { -1 };
            if load < 0 {
                return None;
            }
            self.stops[i].load = Some(load);
        }
        for c in rx!(
            r"\bà ([\pL0-9-]+),? [^.;!?]{0,80}?(?:récupère|reprend|collecte) ",
            r"(?:aussi )?(\w+) (?:caisses|cartons|colis) vides",
        )
        .captures_iter(text)
        {
            let i = self.index(&c[1])?;
            self.stops[i].pickup += number(&c[2])?;
        }
        if let Some(c) = rx!(
            r"([0-9]+(?:[.,][0-9]{1,2})?) (?:€|euros?) (?:plus|\+) ",
            r"([0-9]+(?:[.,][0-9]{1,2})?) (?:€|euros?) par ",
            r"(?:caisse|carton|colis)\b",
        )
        .captures(text)
        {
            self.tariff = Some((amount(&c[1])?, amount(&c[2])?));
        }
        // A revised rate changes just the stated component. Do not silently
        // treat an unknown fixed or per-unit charge as free.
        for c in rx!(
            r"(forfait|tarif unitaire|prix par (?:caisse|carton|colis)) ",
            r"(?:passe à|est (?:désormais )?de) ([0-9]+(?:[.,][0-9]{1,2})?) ",
            r"(?:€|euros?)",
        )
        .captures_iter(text)
        {
            let Some((fixed, unit)) = self.tariff.as_mut() else {
                return None;
            };
            if &c[1] == "forfait" {
                *fixed = amount(&c[2])?;
            } else {
                *unit = amount(&c[2])?;
            }
        }
        Some(shifted)
    }
}
