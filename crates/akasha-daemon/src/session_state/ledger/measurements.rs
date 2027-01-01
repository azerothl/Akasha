//! Fixed-cadence sampling. Clock corrections belong to instruments, while
//! volumes and rejected readings belong to physical sampling sites.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
struct Site {
    name: String,
    operator: String,
    instrument: i32,
    times: Vec<i32>,
    rejected: BTreeSet<i32>,
    ml: Option<i32>,
}
impl Site {
    fn valid(&self) -> impl Iterator<Item = i32> + '_ {
        self.times
            .iter()
            .copied()
            .filter(|t| !self.rejected.contains(t))
    }
    fn count(&self) -> i32 {
        self.valid().count() as i32
    }
    fn volume(&self) -> Option<i64> {
        Some(i64::from(self.count()) * i64::from(self.ml?))
    }
}
struct Plan {
    initial: Vec<Site>,
    sites: Vec<Site>,
    offsets: BTreeMap<i32, i32>,
    step: i32,
}
fn hour(t: i32) -> String {
    display(t.rem_euclid(24 * 60))
}
fn mentions(s: &str, sites: &[Site]) -> Vec<usize> {
    rx!(r"[\p{L}-]+")
        .find_iter(s)
        .filter_map(|m| sites.iter().position(|v| v.name == m.as_str()))
        .collect()
}
fn instrument(s: &str) -> Option<i32> {
    amount(&rx!(r"(?i)\b(?:sonde|capteur|appareil)\s+([0-9]+)\b").captures(s)?[1])
}
impl Plan {
    fn parse(s: &str) -> Option<Self> {
        let c =
            rx!(r"(?i)toutes les (\w+) minutes (?:de|entre) (\d\d?:\d\d) (?:à|et) (\d\d?:\d\d)")
                .captures(s)?;
        let step = amount(&c[1])?;
        let (start, end) = (clock(&c[2])?, clock(&c[3])?);
        if step == 0
            || end < start
            || end >= 1440
            || (end - start) % step != 0
            || !s.contains("inclus")
        {
            return None;
        }
        let mut sites = Vec::<Site>::new();
        for row in rx!(r"(?i:poste|station|site) ([\p{Lu}][\p{L}-]*) (?:est (?:confié|attribué|affecté)e? )?à ([\p{Lu}][\p{L}-]*) avec (?:la sonde|le capteur|l'appareil) (\d+)").captures_iter(s){
            let id=amount(&row[3])?;
            if sites.len()>=32 || sites.iter().any(|v|v.name==row[1]||v.instrument==id) {return None}
            sites.push(Site{name:row[1].to_owned(),operator:row[2].to_owned(),instrument:id,
                times:(start..=end).step_by(step as usize).collect(),rejected:BTreeSet::new(),ml:None});
        }
        let bindings = rx!(r"avec (?:la sonde|le capteur|l'appareil) \d+")
            .find_iter(s)
            .count();
        if sites.is_empty() || bindings != sites.len() {
            return None;
        }
        Some(Self {
            initial: sites.clone(),
            sites,
            step,
            offsets: BTreeMap::new(),
        })
    }
    fn apply(&mut self, s: &str) -> Option<()> {
        let q = s.to_lowercase();
        if any(&q, &["échangent", "permutent", "intervertissent"]) {
            let pair = mentions(s.split(['.', '?']).next()?, &self.sites);
            let &[a, b] = pair.as_slice() else {
                return None;
            };
            if a == b {
                return None;
            }
            let (i, j) = (a.min(b), a.max(b));
            let (left, right) = self.sites.split_at_mut(j);
            if any(&q, &["leurs sondes", "leurs capteurs", "leurs appareils"]) {
                std::mem::swap(&mut left[i].instrument, &mut right[0].instrument)
            } else if any(&q, &["personnes", "opérateurs", "techniciens", "équipes"]) {
                std::mem::swap(&mut left[i].operator, &mut right[0].operator)
            } else {
                return None;
            }
        }
        if let Some(c) = rx!(r"(\w+) minutes? de (plus|moins) que l'heure réelle").captures(&q) {
            let sign = if &c[2] == "plus" { 1 } else { -1 };
            self.offsets.insert(instrument(s)?, sign * amount(&c[1])?);
        }
        for clause in s.split(['.', '?', ';']) {
            let lower = clause.to_lowercase();
            let ids = mentions(clause, &self.sites);
            if let Some(c) =
                rx!(r"(\w+) (?:relevés?|prélèvements?|mesures?) supplémentaires?").captures(&lower)
            {
                let &[id] = ids.as_slice() else { return None };
                let site = &mut self.sites[id];
                let count = amount(&c[1])?;
                if count > 1440 || *site.times.last()? + count * self.step >= 1440 {
                    return None;
                }
                for _ in 0..count {
                    site.times.push(*site.times.last()? + self.step)
                }
            }
            if let Some(c) = rx!(r"\b([0-9]+)\s*ml\b").captures(&lower) {
                if any(&lower, &["chaque", "par flacon", "par échantillon"]) {
                    let volume = amount(&c[1])?;
                    match ids.as_slice() {
                        [] => {
                            for site in &mut self.sites {
                                site.ml = Some(volume)
                            }
                        }
                        &[id] => self.sites[id].ml = Some(volume),
                        _ => return None,
                    }
                }
            }
            if any(
                &lower,
                &[
                    "inutilisable",
                    "est rejeté",
                    "sont rejetés",
                    "est invalide",
                    "sont invalides",
                ],
            ) {
                let &[id] = ids.as_slice() else { return None };
                let site = &mut self.sites[id];
                let mut bad = Vec::new();
                if lower.contains("premier") {
                    bad.push(*site.times.first()?)
                }
                if lower.contains("dernier") {
                    bad.push(*site.times.last()?)
                }
                for t in rx!(r"\d\d?:\d\d").find_iter(&lower) {
                    let time = clock(t.as_str())?;
                    if !site.times.contains(&time) {
                        return None;
                    }
                    bad.push(time);
                }
                if bad.is_empty() {
                    return None;
                }
                site.rejected.extend(bad);
            }
            if let Some(c) =
                rx!(r"(?:exclu\w*|retir\w*).*strictement après (\d\d?:\d\d)").captures(&lower)
            {
                let cutoff = clock(&c[1])?;
                if !ids.is_empty() {
                    return None;
                }
                for site in &mut self.sites {
                    site.rejected
                        .extend(site.times.iter().copied().filter(|t| *t > cutoff))
                }
            }
        }
        Some(())
    }
    fn project(&self, s: &str) -> Option<String> {
        let q = s.to_lowercase();
        let indices = mentions(s, &self.sites);
        let id = instrument(s);
        let by_name = || {
            let i = *indices.first()?;
            indices.iter().all(|v| *v == i).then_some(&self.sites[i])
        };
        let by_id = || self.sites.iter().find(|v| Some(v.instrument) == id);
        let count: i32 = self.sites.iter().map(Site::count).sum();
        if q.contains("initialement") && q.contains("finalement") && q.contains("verticale") {
            let fields = rx!(
                r"(?i)(?:numéro de (?:sonde|capteur)|prénom|poste|station) (?:prévu |retenu |équipé )?(?:initialement|finalement) (?:prévu |retenu |équipé )?(?:à |de la sonde |du capteur )([\p{L}0-9-]+)"
            );
            let mut out = Vec::new();
            for c in fields.captures_iter(s) {
                let pool = if c[0].contains("initialement") {
                    &self.initial
                } else {
                    &self.sites
                };
                let site = pool
                    .iter()
                    .find(|v| v.name == c[1] || Some(v.instrument) == amount(&c[1]))?;
                out.push(if c[0].starts_with("numéro") {
                    site.instrument.to_string()
                } else if c[0].starts_with("prénom") {
                    site.operator.clone()
                } else {
                    site.name.clone()
                });
            }
            return (out.len() >= 2
                && out.len()
                    == q.matches("initialement").count() + q.matches("finalement").count())
            .then(|| out.join("|"));
        }
        if q.contains("dans cet ordre")
            && q.contains("verticale")
            && q.contains("chaque poste")
            && q.contains("par /")
            && rx!(
                r"nom[^.]*numéro de sonde[^.]*prénom[^.]*flacons valides[^.]*volume cumulé en ml"
            )
            .is_match(&q)
        {
            if indices.len() != self.sites.len()
                || indices.iter().collect::<BTreeSet<_>>().len() != indices.len()
            {
                return None;
            }
            let mut rows = Vec::new();
            for i in indices {
                let site = &self.sites[i];
                rows.push(format!(
                    "{}/{}/{}/{}/{}",
                    site.name,
                    site.instrument,
                    site.operator,
                    site.count(),
                    site.volume()?
                ))
            }
            return Some(rows.join("|"));
        }
        if q.contains("numéros") && q.contains("ordre") && q.contains("espaces simples") {
            let order = mentions(s.rsplit_once("ordre")?.1, &self.sites);
            return (!order.is_empty()).then(|| {
                order
                    .iter()
                    .map(|&i| self.sites[i].instrument.to_string())
                    .collect::<Vec<_>>()
                    .join(" ")
            });
        }
        if q.contains("prénom") && q.contains("numéro de sonde") && q.contains('/') {
            let v = by_name()?;
            return Some(format!("{}/{}", v.operator, v.instrument));
        }
        if q.contains("qui ") && q.contains("prénom") && id.is_some() {
            return Some(by_id()?.operator.clone());
        }
        if q.contains("concentration corrigée")
            && q.contains("une décimale")
            && q.contains("virgule")
            && q.contains("poste")
            && q.contains("espace")
        {
            let site = by_id()?;
            let bias =
                rx!(r"\b(surestime|sous-estime) [^.]*?de (\d+)(?:,(\d))? mg/l").captures(&q)?;
            let reading = rx!(r"\bindique (\d+)(?:,(\d))? mg/l").captures(&q)?;
            let tenths = |c: &regex::Captures<'_>, base: usize| -> Option<i32> {
                Some(
                    amount(&c[base])? * 10
                        + match c.get(base + 1) {
                            Some(v) => amount(v.as_str())?,
                            None => 0,
                        },
                )
            };
            let delta = tenths(&bias, 2)?;
            let result = tenths(&reading, 1)?
                + if &bias[1] == "surestime" {
                    -delta
                } else {
                    delta
                };
            if result < 0 {
                return None;
            }
            return Some(format!("{} {},{}", site.name, result / 10, result % 10));
        }
        if q.contains("affich") || q.contains("heure limite") {
            let site = by_name().or_else(by_id)?;
            if id.is_some_and(|id| id != site.instrument) {
                return None;
            }
            let t = if q.contains("premier") && q.contains("valide") {
                site.valid().next()?
            } else if q.contains("dernier") && q.contains("valide") {
                site.valid().last()?
            } else if q.contains("dernier") {
                *site.times.last()?
            } else {
                return None;
            };
            if q.contains("heure limite") {
                let delay = rx!(r"(\w+) minutes? après").captures(&q)?;
                return Some(hour(t + amount(&delay[1])?));
            }
            let shown = hour(t + self.offsets.get(&site.instrument)?);
            return if q.matches("hh:mm").count() == 1
                && q.contains("deux heures")
                && q.contains('/')
            {
                Some(format!("{}/{}", hour(t), shown))
            } else if q.contains("hh:mm") {
                Some(shown)
            } else {
                None
            };
        }
        if !indices.is_empty()
            && !any(
                &q,
                &["tous postes", "ensemble des postes", "au total", "en tout"],
            )
        {
            return None;
        }
        if q.contains("litres") && q.contains("prél") && q.contains("décimales") {
            let total: i64 = self
                .sites
                .iter()
                .map(|v| Some(v.times.len() as i64 * i64::from(v.ml?)))
                .sum::<Option<_>>()?;
            if total % 10 != 0 || !q.contains("deux décimales") || q.contains("millilitres") {
                return None;
            }
            return Some(format!("{},{:02}", total / 1000, (total % 1000) / 10));
        }
        if q.contains("volume total") && q.contains("millilitres") && q.contains("valides") {
            return Some(
                self.sites
                    .iter()
                    .map(Site::volume)
                    .sum::<Option<i64>>()?
                    .to_string(),
            );
        }
        if q.contains("valides")
            && q.contains("places libres")
            && q.contains("minimum")
            && q.contains("virgule")
        {
            let size = amount(&rx!(r"(?:caisses|boîtes|bacs) de (\w+) places").captures(&q)?[1])?;
            if size == 0 {
                return None;
            }
            let n = (count + size - 1) / size;
            return Some(format!("{n},{}", n * size - count));
        }
        if any(
            &q,
            &[
                "combien de relevés",
                "combien de flacons valides",
                "combien de prélèvements valides",
            ],
        ) && q.contains("entier")
            && any(&q, &["au total", "ensemble des postes"])
        {
            return Some(
                if q.contains("valides") {
                    count
                } else {
                    self.sites.iter().map(|v| v.times.len() as i32).sum()
                }
                .to_string(),
            );
        }
        None
    }
}
pub(super) fn answer(turns: &[String], _: &str) -> Option<String> {
    let mut plan = Plan::parse(turns.first()?)?;
    for turn in turns.iter().skip(1) {
        plan.apply(turn)?
    }
    plan.project(turns.last()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    const INIT:&str="La station Nord est confiée à Lise avec le capteur 8 et la station Sud à Éric avec le capteur 2. Mesures toutes les 15 minutes de 08:00 à 09:00, bornes incluses.";
    #[test]
    fn readings_are_site_local() {
        let changes = [
            INIT,
            "Les stations Nord et Sud échangent leurs capteurs.",
            "Chaque prélèvement contient 80 mL.",
            "À Nord, le dernier flacon est inutilisable.",
            "Simulation. On exclurait les flacons strictement après 08:15.",
        ];
        assert_eq!(
            resolve(
                &changes,
                "Quel est le volume total des flacons valides en millilitres ?"
            )
            .as_deref(),
            Some("720")
        );
        assert_eq!(
            resolve(&changes, "Qui manipule le capteur 2 ? Prénom seul.").as_deref(),
            Some("Lise")
        );
        assert_eq!(
            resolve(&changes, "Qui manipule la sonde 17 ? Prénom seul."),
            None
        );
    }
    #[test]
    fn a_sensor_moves_without_its_operator() {
        let h = [INIT, "Les stations Nord et Sud échangent leurs capteurs."];
        assert_eq!(resolve(&h,"Le capteur 8 sous-estime la concentration de 1,4 mg/L. Il indique 7,9 mg/L. Quel poste et quelle concentration corrigée ? Une espace et une décimale avec virgule.").as_deref(),Some("Sud 9,3"));
        assert_eq!(
            resolve(&h, "Qui manipule le capteur 8 ? Prénom seul.").as_deref(),
            Some("Éric")
        );
    }
    #[test]
    fn corrections_replace_offsets() {
        let changes = [
            INIT,
            "Le capteur 8 affiche sept minutes de plus que l'heure réelle.",
            "Le capteur 8 affiche deux minutes de moins que l'heure réelle.",
        ];
        assert_eq!(
            resolve(
                &changes,
                "Que va afficher le capteur 8 au dernier relevé ? HH:MM."
            )
            .as_deref(),
            Some("08:58")
        );
    }
}
