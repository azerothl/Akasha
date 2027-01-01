//! Independent, versioned media records. Public credits never fall back to
//! a person's private identity. Dates are frozen at scheduling time.
use super::*;

#[derive(Clone, Default)]
struct Record {
    title: String,
    owner: Option<String>,
    codes: Vec<String>,
    credit: Option<String>,
    unsigned: bool,
    original_voice: Option<bool>,
    seconds: Option<i32>,
    head: i32,
    tail: i32,
    version: Option<i32>,
    original_day: Option<i32>,
    day: Option<i32>,
}
impl Record {
    fn total(&self) -> Option<i32> {
        self.seconds?.checked_add(self.head)?.checked_add(self.tail)
    }
    fn version(&self) -> Option<String> {
        Some(format!("V{}", self.version?))
    }
}
struct Series {
    rows: Vec<Record>,
    ceiling: Option<i32>,
    month: Option<i32>,
    conservation: Option<(String, i32)>,
    listening: Option<String>,
    edits_known: bool,
    last_change: Option<usize>,
}
fn names(s: &str) -> impl Iterator<Item = &str> {
    rx!(r"\b[\p{Lu}][\p{L}-]*\b")
        .find_iter(s)
        .map(|m| m.as_str())
}
fn codes(s: &str) -> impl Iterator<Item = &str> {
    rx!(r"\b[A-Z]+-\d+\b").find_iter(s).map(|m| m.as_str())
}
fn unique(mut it: impl Iterator<Item = usize>) -> Option<usize> {
    let id = it.next()?;
    it.all(|x| x == id).then_some(id)
}
fn month_of(s: &str) -> Option<i32> {
    "janvier février mars avril mai juin juillet août septembre octobre novembre décembre"
        .split_whitespace()
        .position(|v| v == s)
        .map(|v| v as i32 + 1)
}
fn dates(s: &str) -> Vec<(i32, i32)> {
    rx!(r"\b(\d{1,2}) ([a-zéû]+)\b")
        .captures_iter(s)
        .filter_map(|c| {
            let day = amount(&c[1])?;
            let m = month_of(&c[2])?;
            (day > 0 && day <= days(m)).then_some((day, m))
        })
        .collect()
}
fn days(month: i32) -> i32 {
    match month {
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}
impl Series {
    fn parse(s: &str) -> Option<Self> {
        let list=rx!(r"(?i)(?:épisodes|pistes|morceaux|séquences|chapitres) (?:portent les titres|sont|se nomment|s'appellent|intitulés?|intitulées?)\s*:?\s*([^.?!;]+)").captures(s)?;
        let mut rows: Vec<Record> = Vec::new();
        for title in rx!(r",\s*| et ").split(&list[1]) {
            let title = title.trim();
            if names(title).next() != Some(title)
                || rows.len() >= 32
                || rows.iter().any(|r| r.title == title)
            {
                return None;
            }
            rows.push(Record {
                title: title.to_owned(),
                ..Default::default()
            })
        }
        if rows.len() < 2 {
            return None;
        }
        Some(Self {
            rows,
            ceiling: None,
            month: None,
            conservation: None,
            listening: None,
            edits_known: true,
            last_change: None,
        })
    }
    fn title(&self, name: &str) -> Option<usize> {
        self.rows.iter().position(|r| r.title == name)
    }
    fn owner(&self, name: &str) -> Option<usize> {
        unique(
            self.rows
                .iter()
                .enumerate()
                .filter_map(|(i, r)| (r.owner.as_deref() == Some(name)).then_some(i)),
        )
    }
    fn code(&self, code: &str) -> Option<usize> {
        unique(
            self.rows.iter().enumerate().filter_map(|(i, r)| {
                (r.codes.last().map(String::as_str) == Some(code)).then_some(i)
            }),
        )
    }
    fn credit(&self, name: &str) -> Option<usize> {
        unique(
            self.rows
                .iter()
                .enumerate()
                .filter_map(|(i, r)| (r.credit.as_deref() == Some(name)).then_some(i)),
        )
    }
    fn target(&self, s: &str) -> Option<usize> {
        unique(
            names(s)
                .filter_map(|n| {
                    self.title(n)
                        .or_else(|| self.owner(n))
                        .or_else(|| self.credit(n))
                })
                .chain(codes(s).filter_map(|k| self.code(k))),
        )
    }
    fn by_date(&self, q: &str) -> Option<usize> {
        let dates = dates(q);
        let &[(d, m)] = dates.as_slice() else {
            return None;
        };
        if self.month != Some(m) {
            return None;
        }
        unique(
            self.rows
                .iter()
                .enumerate()
                .filter_map(|(i, r)| (r.day == Some(d)).then_some(i)),
        )
    }
    fn publication(&self) -> Option<Vec<usize>> {
        let mut order: Vec<usize> = (0..self.rows.len()).collect();
        if self.rows.iter().any(|r| r.day.is_none()) {
            return None;
        }
        order.sort_by_key(|i| self.rows[*i].day);
        order
            .windows(2)
            .all(|p| self.rows[p[0]].day != self.rows[p[1]].day)
            .then_some(order)
    }
    fn timing(&self) -> Option<Vec<(i32, usize)>> {
        if !self.edits_known {
            return None;
        }
        let mut totals: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| Some((r.total()?, i)))
            .collect::<Option<_>>()?;
        totals.sort_unstable();
        Some(totals)
    }
    fn schedule(&mut self, q: &str) -> Option<()> {
        if q.contains("plus court") && q.contains("plus long") && q.contains("tous les") {
            let step = amount(&rx!(r"tous les (\w+) jours").captures(q)?[1])?;
            let ds = dates(q);
            let &[(first, m), (last, m2)] = ds.as_slice() else {
                return None;
            };
            if m != m2
                || first + step * (self.rows.len() as i32 - 1) != last
                || step == 0
                || q.find("plus court")? > q.find("plus long")?
            {
                return None;
            }
            let times = self.timing()?;
            if times.windows(2).any(|p| p[0].0 == p[1].0) {
                return None;
            }
            self.month = Some(m);
            for (k, (_, i)) in times.into_iter().enumerate() {
                let day = Some(first + k as i32 * step);
                self.rows[i].original_day = day;
                self.rows[i].day = day;
            }
        }
        if any(
            q,
            &[
                "repoussé de",
                "décalé de",
                "annule le report",
                "avancé de",
                "reporté de",
            ],
        ) {
            let re = rx!(
                r"\b(premier|deuxième|second|troisième|quatrième|dernier) (?:épisode|morceau|chapitre)"
            );
            let id = if let Some(c) = re.captures(q) {
                let index = match &c[1] {
                    "premier" => 0,
                    "deuxième" | "second" => 1,
                    "troisième" => 2,
                    "quatrième" => 3,
                    _ => self.rows.len() - 1,
                };
                let mut ids: Vec<_> = (0..self.rows.len()).collect();
                ids.sort_by_key(|i| self.rows[*i].original_day);
                *ids.get(index)?
            } else {
                unique(
                    self.rows
                        .iter()
                        .enumerate()
                        .filter_map(|(i, r)| q.contains(&r.title.to_lowercase()).then_some(i)),
                )?
            };
            let r = &mut self.rows[id];
            let d = if q.contains("annule le report") {
                r.original_day?
            } else {
                let c = rx!(r"(repoussé|décalé|avancé|reporté) de (\w+) jours?").captures(q)?;
                r.day? + if &c[1] == "avancé" { -1 } else { 1 } * amount(&c[2])?
            };
            if d <= 0 || d > days(self.month?) {
                return None;
            }
            r.day = Some(d);
            self.last_change = Some(id);
        }
        Some(())
    }
    fn assignments(&mut self, s: &str, q: &str) -> Option<()> {
        if any(
            q,
            &[
                "au montage",
                "monte ",
                "s'occupe de",
                "chargé du montage",
                "prend en charge",
            ],
        ) {
            let re = rx!(
                r"\b([\p{Lu}][\p{L}-]*) (?:prend(?: en charge)? |monte |s'occupe de |est chargé[e]? du montage de |de )([\p{Lu}][\p{L}-]*)"
            );
            for c in re.captures_iter(s) {
                if let Some(i) = self.title(&c[2]) {
                    if !self.rows.iter().any(|r| r.title == c[1]) {
                        self.rows[i].owner = Some(c[1].to_owned())
                    }
                }
            }
        }
        if any(q, &["permutent", "échangent"]) && any(q, &["montages", "épisodes", "pistes"]) {
            let ids: Vec<_> = names(s.split('.').next()?)
                .filter_map(|n| self.owner(n))
                .collect();
            let &[a, b] = ids.as_slice() else { return None };
            let tmp = self.rows[a].owner.take();
            self.rows[a].owner = self.rows[b].owner.take();
            self.rows[b].owner = tmp;
        }
        let re = rx!(
            r"\b([\p{Lu}][\p{L}-]*) reprend (?:son montage|le montage (?:de|que) ([\p{Lu}][\p{L}-]*))"
        );
        if let Some(c) = re.captures(s) {
            let i = if let Some(old) = c.get(2) {
                self.owner(old.as_str())
                    .or_else(|| self.title(old.as_str()))?
            } else {
                unique(names(&s[..c.get(0)?.start()]).filter_map(|n| self.owner(n)))?
            };
            self.rows[i].owner = Some(c[1].to_owned());
            self.last_change = Some(i);
        }
        Some(())
    }
    fn metadata(&mut self, s: &str, q: &str) -> Option<()> {
        if let Some(c) = rx!(r"conservation [^.]*?\b([A-Z][A-Z0-9]+)\b[^.]*?(\d+) kHz").captures(s)
        {
            self.conservation = Some((c[1].to_owned(), amount(&c[2])?));
        }
        if q.contains("copie d'écoute") {
            if let Some(c) =
                rx!(r"[Cc]opie d'écoute(?: de [^.]*\.[^.]*? en)? (?:un |en )?([A-Z][A-Z0-9]+)")
                    .captures(s)
            {
                self.listening = Some(c[1].to_owned());
            }
        }
        if any(q, &["inversés", "inverse-les", "chiffres inversés"]) && q.contains("cote") {
            let old = codes(s).next()?;
            let i = self.code(old)?;
            let (letters, num) = old.split_once('-')?;
            if num.len() != 2 {
                return None;
            }
            self.rows[i].codes.push(format!(
                "{letters}-{}",
                num.chars().rev().collect::<String>()
            ));
            self.last_change = Some(i);
        }
        if let Some(c) =
            rx!(r"(?:cote|référence) ([A-Z]+-\d+) (?:devient|est remplacée par) ([A-Z]+-\d+)")
                .captures(s)
        {
            let i = self.code(&c[1])?;
            self.rows[i].codes.push(c[2].to_owned());
            self.last_change = Some(i)
        }
        let mut context = None;
        for clause in s.split(['.', '?', ';']) {
            let part = clause.to_lowercase();
            if let Some(i) = unique(names(clause).filter_map(|n| self.title(n))) {
                context = Some(i)
            }
            let Some(i) = context else { continue };
            let r = &mut self.rows[i];
            if let Some(c) =
                rx!(r"(?:[Ss]a cote est|porte la cote|est coté[e]?|a pour cote) ([A-Z]+-\d+)")
                    .captures(clause)
            {
                r.codes.push(c[1].to_owned());
            }
            if any(
                &part,
                &["voix de substitution", "refuse sa voix", "voix remplacée"],
            ) {
                r.original_voice = Some(false)
            } else if any(&part, &["accepte sa voix", "autorise sa voix"]) {
                r.original_voice = Some(true)
            }
            if any(
                &part,
                &[
                    "refuse toute signature",
                    "retire l'autorisation",
                    "refuse la signature",
                    "refuse son nom",
                ],
            ) {
                r.credit = None;
                r.unsigned = true
            }
            if let Some(c) =
                rx!(r"\b([\p{Lu}][\p{L}-]+ [\p{Lu}][\p{L}-]+) autorise son nom complet")
                    .captures(clause)
            {
                r.credit = Some(c[1].to_owned());
            }
            if let Some(c) =
                rx!(r"(?:pseudonyme|signature(?: publique| fictive)?) (?:est )?([\p{Lu}][\p{L}-]+)")
                    .captures(clause)
            {
                if !any(
                    &part,
                    &[
                        "refuse",
                        "interdit",
                        "retire",
                        "ancienne",
                        "était",
                        "n'est pas",
                    ],
                ) {
                    r.credit = Some(c[1].to_owned());
                }
            }
            if part.contains("pseudonyme") || part.contains("signature") {
                if let Some(c) = rx!(r"remplacé[e]? par ([\p{Lu}][\p{L}-]+)").captures(clause) {
                    r.credit = Some(c[1].to_owned())
                }
            }
            if r.credit.is_some() {
                r.unsigned = false
            }
        }
        Some(())
    }

    fn edit(&mut self, s: &str, q: &str) -> Option<()> {
        for c in rx!(r"\b([\p{Lu}][\p{L}-]+) (?:dure |fait |: )?(\d{1,3}:\d\d)\b").captures_iter(s)
        {
            if let Some(i) = self.title(&c[1]) {
                self.rows[i].seconds = Some(clock(&c[2])?);
            }
        }
        let seconds = rx!(r"\b(\w+) secondes? (?:de |d')?(générique|crédits|introduction)");
        if any(
            q,
            &[
                "de chacun",
                "à chacun",
                "par épisode",
                "à chaque",
                "pour chaque",
            ],
        ) && q.contains("ajoute")
        {
            for c in seconds.captures_iter(q) {
                let n = amount(&c[1])?;
                for r in &mut self.rows {
                    if &c[2] == "crédits" {
                        r.tail += n
                    } else {
                        r.head += n
                    }
                }
            }
        }
        if let Some(c) =
            rx!(r"plafond (?:de |à |est de |fixé à )(\w+) minutes?(?: et (\w+) secondes?)?")
                .captures(q)
        {
            self.ceiling = Some(
                amount(&c[1])? * 60
                    + match c.get(2) {
                        Some(t) => amount(t.as_str())?,
                        None => 0,
                    },
            )
        }
        if let Some(c) =
            rx!(r"(?:s'appellent|passent en|sont en|sont tous en|démarrent en) V([0-9]+)")
                .captures(s)
        {
            if !q.contains("version") {
                return None;
            }
            let version = amount(&c[1])?;
            for row in &mut self.rows {
                row.version = Some(version)
            }
        }
        if q.contains("raccourcit")
            && q.contains("plafond")
            && any(q, &["nécessaire", "dépasse", "dépassait"])
        {
            let limit = self.ceiling?;
            let i = unique(
                self.timing()?
                    .into_iter()
                    .filter_map(|(t, i)| (t > limit).then_some(i)),
            )?;
            let row = &mut self.rows[i];
            row.seconds = Some(limit - row.head - row.tail);
            self.last_change = Some(i);
            return self.bump(i);
        }
        if !any(
            q,
            &[
                "passe sonore",
                "générique",
                "crédits",
                "secondes",
                "passage",
            ],
        ) {
            return Some(());
        }
        let Some(i) = self.target(s) else {
            return Some(());
        };
        let r = &mut self.rows[i];
        let mut delta = 0;
        let mut changed = false;
        if any(
            q,
            &[
                "retire complètement son générique",
                "supprime le générique",
                "supprime son générique",
                "retire le générique",
            ],
        ) {
            r.head = 0;
            changed = true
        }
        if any(
            q,
            &[
                "double la durée de ses crédits",
                "double ses crédits",
                "double les crédits",
            ],
        ) {
            r.tail = r.tail.checked_mul(2)?;
            changed = true
        }
        if let Some(c) =
            rx!(r"(?:retire|supprime|coupe)[^.]*?de (\d+:\d\d) à (\d+:\d\d)").captures(q)
        {
            let (start, end) = (clock(&c[1])?, clock(&c[2])?);
            if end <= start || end > r.seconds? {
                return None;
            }
            delta -= end - start;
            changed = true
        }
        let replace = rx!(r"remplace [^.,]*?\b(\w+) secondes?[^.,]*? par [^.,]*?\b(\w+) secondes?");
        for c in replace.captures_iter(q) {
            let before = amount(&c[1])?;
            if before > r.seconds? {
                return None;
            }
            delta += amount(&c[2])? - before;
            changed = true
        }
        let change = rx!(
            r"\b(ajoute|insère|coupe|allonge|retire|enlève|supprime|raccourcit) ([^.,?:]*?)\b(\w+) secondes?\b"
        );
        for c in change.captures_iter(q) {
            let sign = if matches!(
                &c[1],
                "coupe" | "retire" | "enlève" | "supprime" | "raccourcit"
            ) {
                -1
            } else {
                1
            };
            let n = sign * amount(&c[3])?;
            if c[2].contains("crédits") {
                r.tail = r.tail.checked_add(n)?
            } else if c[2].contains("générique") {
                r.head = r.head.checked_add(n)?
            } else {
                delta += n
            }
            changed = true
        }
        if changed && q.contains("secondes") {
            if let Some(c) =
                rx!(r"\ben (retire|enlève|ajoute) (\w+) (?:ailleurs|ensuite|de plus)").captures(q)
            {
                let n = amount(&c[2])?;
                delta += if &c[1] == "ajoute" { n } else { -n };
            }
        }
        if changed {
            r.seconds = Some(r.seconds?.checked_add(delta)?);
            self.last_change = Some(i);
            self.bump(i)?
        } else if q.contains("nouvelle passe sonore") {
            self.edits_known = false
        }
        Some(())
    }
    fn bump(&mut self, i: usize) -> Option<()> {
        let r = &mut self.rows[i];
        if r.seconds? < 0 || r.head < 0 || r.tail < 0 || r.total()? > 86400 {
            return None;
        }
        if let Some(v) = &mut r.version {
            *v += 1
        }
        Some(())
    }
    fn apply(&mut self, s: &str) -> Option<()> {
        self.last_change = None;
        let q = s.to_lowercase();
        self.assignments(s, &q)?;
        self.metadata(s, &q)?;
        self.edit(s, &q)?;
        self.schedule(&q)
    }
    fn order(&self, s: &str, q: &str) -> Option<Vec<usize>> {
        if q.contains("alphabétique") && q.contains("prénom") {
            let mut ids = Vec::new();
            for (i, r) in self.rows.iter().enumerate() {
                let owner = r.owner.as_deref()?;
                if !owner.is_ascii() {
                    // Only compare unambiguous initial letters in this case.
                    let initial = owner.chars().next()?;
                    if !initial.is_ascii()
                        || self
                            .rows
                            .iter()
                            .filter(|o| o.owner.as_ref().is_some_and(|v| v.starts_with(initial)))
                            .count()
                            > 1
                    {
                        return None;
                    }
                }
                ids.push((owner, i))
            }
            ids.sort_unstable();
            return Some(ids.into_iter().map(|(_, i)| i).collect());
        }
        if q.contains("ordre")
            && any(q, &["parution", "diffusion", "chronologique"])
            && !q.contains("cotes")
        {
            return self.publication();
        }
        let part = s.split_once("ordre")?.1;
        let ids = if part.contains("cote") {
            codes(part)
                .map(|k| self.code(k))
                .collect::<Option<Vec<_>>>()?
        } else {
            names(part.split(['.', '?']).next()?)
                .filter(|n| !matches!(*n, "Les" | "Des"))
                .map(|n| self.title(n))
                .collect::<Option<Vec<_>>>()?
        };
        (!ids.is_empty()).then_some(ids)
    }
    fn project(&self, s: &str, q: &str) -> Option<String> {
        let target = self
            .last_change
            .or_else(|| self.target(s))
            .or_else(|| self.by_date(q));
        let current = || self.rows.get(target?);
        if q.contains("ordre")
            && any(q, &["titres", "signatures", "prénoms"])
            && !q.contains("version")
        {
            let sep = if q.contains("virgule") {
                ","
            } else if any(q, &["/", "barre oblique"]) {
                "/"
            } else {
                return None;
            };
            let ids = self.order(s, q)?;
            return Some(
                ids.iter()
                    .map(|&i| {
                        let r = &self.rows[i];
                        if q.contains("signatures") {
                            r.credit.clone()
                        } else if q.contains("prénoms") {
                            r.owner.clone()
                        } else {
                            Some(r.title.clone())
                        }
                    })
                    .collect::<Option<Vec<_>>>()?
                    .join(sep),
            );
        }
        if q.contains("prénom/prénom") {
            let ids: Vec<_> = names(s).filter_map(|v| self.credit(v)).collect();
            let &[a, b] = ids.as_slice() else { return None };
            return Some(format!(
                "{}/{}",
                self.rows[a].owner.as_ref()?,
                self.rows[b].owner.as_ref()?
            ));
        }
        if q.contains("cote/prénom") {
            let r = current()?;
            return Some(format!("{}/{}", r.codes.last()?, r.owner.as_ref()?));
        }
        if q.contains("titre/cote") {
            let r = current()?;
            return Some(format!("{}/{}", r.title, r.codes.last()?));
        }
        if q.contains("ancienne/nouvelle") && q.contains("cote") {
            let r = current()?;
            return Some(format!("{}/{}", r.codes.first()?, r.codes.last()?));
        }
        if q.contains("cote")
            && q.contains("voix")
            && any(q, &["remplacer", "substitution", "ne peut pas"])
        {
            if self.rows.iter().any(|r| r.original_voice.is_none()) {
                return None;
            }
            let i = unique(
                self.rows
                    .iter()
                    .enumerate()
                    .filter_map(|(i, r)| (r.original_voice == Some(false)).then_some(i)),
            )?;
            let r = &self.rows[i];
            if q.contains("cote/signature/codec") {
                return Some(format!(
                    "{}/{}/{}",
                    r.codes.last()?,
                    r.credit.as_ref()?,
                    self.listening.as_ref()?
                ));
            }
            if q.contains("cote seule") {
                return r.codes.last().cloned();
            }
        }
        if q.contains("conservation") && q.contains("codec") && q.contains("khz") && q.contains('/')
        {
            let (ext, rate) = self.conservation.as_ref()?;
            return Some(format!("{ext}/{rate}/{}", self.listening.as_ref()?));
        }
        if q.contains("signature") && q.contains("sinon") && q.contains("si elle est permise") {
            let r = current()?;
            if !r.unsigned {
                return r.credit.clone();
            }
            return rx!(r"(?:écris|indique|réponds) ([A-ZÀ-Ü]+)\b")
                .captures(s)
                .map(|c| c[1].to_owned());
        }
        if q.contains("combien")
            && q.contains("autorisent")
            && q.contains("voix originale")
            && q.contains("signature publique")
            && q.contains("à la fois")
            && q.contains("pseudonyme")
            && !q.contains("sans pseudonyme")
        {
            if self
                .rows
                .iter()
                .any(|r| r.original_voice.is_none() || (r.credit.is_none() && !r.unsigned))
            {
                return None;
            }
            return Some(
                self.rows
                    .iter()
                    .filter(|r| r.original_voice == Some(true) && r.credit.is_some())
                    .count()
                    .to_string(),
            );
        }
        if q.contains("signature/version") {
            let r = current()?;
            return Some(format!("{}/{}", r.credit.as_ref()?, r.version()?));
        }
        if q.contains("titre/jj-mm") {
            let r = current()?;
            let mut line = format!("{}/{:02}-{:02}", r.title, r.day?, self.month?);
            if q.contains("jj-mm/signature") {
                line.push('/');
                line.push_str(r.credit.as_ref()?)
            }
            return Some(line);
        }
        if q.contains("jours") && q.contains("séparent") && q.contains("virgule") {
            let ids = self.publication()?;
            return Some(
                ids.windows(2)
                    .map(|w| Some((self.rows[w[1]].day? - self.rows[w[0]].day?).to_string()))
                    .collect::<Option<Vec<_>>>()?
                    .join(","),
            );
        }
        if !self.edits_known {
            return None;
        }
        if q.contains("prénom/vn") {
            let r = current()?;
            return Some(format!("{}/{}", r.owner.as_ref()?, r.version()?));
        }
        if q.contains("qui monte") && q.contains("prénom") {
            let version = amount(&rx!(r"\ben V(\d+)").captures(s)?[1])?;
            let i = unique(
                self.rows
                    .iter()
                    .enumerate()
                    .filter_map(|(i, r)| (r.version == Some(version)).then_some(i)),
            )?;
            return self.rows[i].owner.clone();
        }
        if q.contains("version")
            && q.contains("oui ou non")
            && q.contains("plafond")
            && q.contains('/')
        {
            let r = current()?;
            return Some(format!(
                "{}/{}",
                r.version()?,
                if r.total()? > self.ceiling? {
                    "OUI"
                } else {
                    "NON"
                }
            ));
        }
        if q.contains("mm:ss/mm:ss") && q.contains("corps") {
            let r = current()?;
            return Some(format!("{}/{}", display(r.seconds?), display(r.total()?)));
        }
        if q.contains("vn/mm:ss") {
            let r = current()?;
            return Some(format!("{}/{}", r.version()?, display(r.total()?)));
        }
        if q.contains("durée des crédits")
            && q.contains("durée totale")
            && q.contains("virgule")
            && q.contains("secondes")
        {
            let r = current()?;
            return Some(format!("{},{}", r.tail, r.total()?));
        }
        if q.contains("têtes/fins") && q.contains("additionne") {
            let heads: i32 = self.rows.iter().map(|r| r.head).sum();
            let tails: i32 = self.rows.iter().map(|r| r.tail).sum();
            return Some(format!("{heads}/{tails}"));
        }
        if q.contains("secondes") && q.contains("corps seul") && !q.contains("mm:ss") {
            return Some(current()?.seconds?.to_string());
        }
        if q.contains("mm:ss") && target.is_some() && !q.contains("hh:mm:ss") {
            let r = current()?;
            if any(q, &["hors habillage", "corps seul"]) {
                return Some(display(r.seconds?));
            }
            if any(
                q,
                &[
                    "avec crédits",
                    "épisode habillé",
                    "durée totale",
                    "durée habillée",
                ],
            ) {
                return Some(display(r.total()?));
            }
        }
        let totals = self.timing()?;
        let sum: i32 = totals.iter().map(|entry| entry.0).sum();
        if q.contains("plafond") {
            let cap = self.ceiling?;
            let excess: Vec<_> = totals.iter().filter(|e| e.0 > cap).collect();
            if q.contains("titre/secondes") && q.contains("dépasse") {
                let &[&(t, i)] = excess.as_slice() else {
                    return None;
                };
                return Some(format!("{}/{}", self.rows[i].title, t - cap));
            }
            if q.contains("nombre/secondes") && q.contains("trop longs") {
                return Some(format!(
                    "{}/{}",
                    excess.len(),
                    excess.iter().map(|e| e.0 - cap).sum::<i32>()
                ));
            }
            if q.contains("marge cumulée") && q.contains("secondes") {
                return Some((cap * totals.len() as i32 - sum).to_string());
            }
        }
        if q.contains("titre/écart") && q.contains("plus court") && totals[0].0 < totals[1].0 {
            return Some(format!(
                "{}/{}",
                self.rows[totals[0].1].title,
                totals[1].0 - totals[0].0
            ));
        }
        if q.contains("mm:ss")
            && !q.contains("hh:mm:ss")
            && any(
                q,
                &[
                    "additionne",
                    "série habillée",
                    "durée cumulée",
                    "total des durées",
                ],
            )
        {
            if q.contains("hors habillage") {
                return Some(display(
                    self.rows.iter().map(|r| r.seconds).sum::<Option<i32>>()?,
                ));
            }
            return Some(display(sum));
        }
        if q.contains("durée cumulée")
            && q.contains("habillés")
            && q.contains("secondes")
            && q.contains("entier")
        {
            return Some(sum.to_string());
        }
        if q.contains("hh:mm:ss") && q.contains("sans pause") && q.contains("diffusion") {
            let c = rx!(r"\b(\d\d?):(\d\d:\d\d)\b").captures(q)?;
            let h = amount(&c[1])?;
            let ms = clock(&c[2])?;
            if h >= 24 || ms >= 3600 {
                return None;
            }
            let intro = if q.contains("bande-annonce") {
                clock(&rx!(r"bande-annonce[^.]*dure (\d+:\d\d)\b").captures(q)?[1])?
            } else {
                0
            };
            let end = (h * 3600 + ms + intro + sum) % 86400;
            return Some(format!("{:02}:{}", end / 3600, display(end % 3600)));
        }
        if q.contains("parution")
            && rx!(r"titre[^.]*version[^.]*durée habillée en secondes").is_match(q)
            && q.contains("barres obliques")
            && q.contains('|')
            && q.contains("total")
        {
            let mut out = Vec::new();
            for i in self.publication()? {
                let r = &self.rows[i];
                out.push(format!("{}/{}/{}", r.title, r.version()?, r.total()?));
            }
            out.push(sum.to_string());
            return Some(out.join("|"));
        }
        None
    }
}
pub(super) fn answer(turns: &[String], q: &str) -> Option<String> {
    let mut series = Series::parse(turns.first()?)?;
    for turn in turns {
        series.apply(turn)?
    }
    series.project(turns.last()?, q)
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROOT:&str="Les quatre pistes portent les titres Avion, Mousse, Roche et Canard. La copie de conservation sera un FLAC stéréo à 96 kHz, la copie d'écoute un OGG mono.";
    const MAPPING:&str="Au montage, Océane prend Avion, Camille s'occupe de Mousse, Sophie de Roche et Abel de Canard.";
    const TIMES: &str =
        "Durées du corps des pistes. Avion dure 05:50, Mousse 03:40, Roche 04:32 et Canard 05:10.";
    const WRAP: &str = "On ajoute à chacun 6 secondes de générique et 8 secondes de crédits.";
    const SCHEDULE: &str =
        "On publie tous les cinq jours. Le plus court le 3 février, le plus long le 18 février.";
    const VERSION: &str = "Les pistes passent en V4. Chaque passe sonore crée une version.";
    #[test]
    fn assignment_and_history() {
        let mut h = vec![ROOT, MAPPING];
        assert_eq!(resolve(&h,"Trie les titres des pistes par ordre alphabétique du prénom. Utilise des virgules.").as_deref(),Some("Canard,Mousse,Avion,Roche"));
        h.push("Abel et Camille permutent leurs montages.");
        h.push("Pour Canard, le témoin demande le pseudonyme Rose. Sa cote est U-82.");
        assert_eq!(
            resolve(&h, "Témoin signé Rose. Format cote/prénom.").as_deref(),
            Some("U-82/Camille")
        );
        h.push("La cote U-82 devient N-15.");
        h.push("Ancien brouillon « La cote N-15 devient K-12. »");
        assert_eq!(
            resolve(&h, "Pour Canard, donne la cote ancienne/nouvelle.").as_deref(),
            Some("U-82/N-15")
        );
        h.push("Pour Canard, le pseudonyme Rose est remplacé par Lilas.");
        assert_eq!(resolve(&h, "Témoin signé Rose. Format cote/prénom."), None);
        assert_eq!(
            resolve(&h, "Témoin signé Lilas. Format cote/prénom.").as_deref(),
            Some("N-15/Camille")
        );
    }
    #[test]
    fn schedule_freezes_and_reverts() {
        let mut h = vec![ROOT, TIMES, WRAP, SCHEDULE];
        assert_eq!(
            resolve(
                &h,
                "Donne les titres des pistes par ordre de parution, séparés par /."
            )
            .as_deref(),
            Some("Mousse/Roche/Canard/Avion")
        );
        assert_eq!(
            resolve(
                &h,
                "Combien de secondes de corps seul dure la piste du 8 février ?"
            )
            .as_deref(),
            Some("272")
        );
        h.push("Le troisième morceau est repoussé de deux jours.");
        assert_eq!(
            resolve(
                &h,
                "Combien de jours séparent les parutions ? Sépare par une virgule."
            )
            .as_deref(),
            Some("5,7,3")
        );
        assert_eq!(
            resolve(
                &h,
                "Le calendrier annule le report du troisième morceau. Format titre/JJ-MM."
            )
            .as_deref(),
            Some("Canard/13-02")
        );
    }
    #[test]
    fn versions_include_duration_neutral_edits() {
        let mut h = vec![ROOT, MAPPING, TIMES, WRAP, VERSION];
        let edit="La personne qui monte Roche remplace 4 secondes de bruit par 4 secondes de musique. Format prénom/Vn.";
        assert_eq!(resolve(&h, edit).as_deref(), Some("Sophie/V5"));
        h.push(edit);
        h.push("Simulation. Roche enlève dix secondes de son.");
        h.push("Sur Roche, le pseudonyme choisi est Perle.");
        assert_eq!(
            resolve(&h, "Pour Roche, version et durée au format Vn/MM:SS.").as_deref(),
            Some("V5/04:46")
        );
        let cut="Roche reçoit une nouvelle passe sonore. On coupe 9 secondes et on allonge les crédits de 4 secondes. Donne la durée des crédits et la durée totale en secondes, séparées par une virgule.";
        assert_eq!(resolve(&h, cut).as_deref(), Some("12,281"));
        h.push(cut);
        assert_eq!(
            resolve(&h, "Qui monte la seule piste en V6 ? Prénom seul.").as_deref(),
            Some("Sophie")
        );
        assert_eq!(
            resolve(&h, "Qui monte la seule piste en V4 ? Prénom seul."),
            None
        );
        assert_eq!(resolve(&h,"Une nouvelle passe sonore sur Roche ajoute neuf secondes puis en retire deux ailleurs. Version au format Vn/MM:SS.").as_deref(),Some("V7/04:48"));
    }
    #[test]
    fn timing_edits_are_validated() {
        let h = [ROOT, TIMES, WRAP];
        assert_eq!(resolve(&h,"Dans Mousse, on retire le passage de 00:25 à 01:10 et on insère un son de 12 secondes. Donne le corps et la durée au format MM:SS/MM:SS.").as_deref(),Some("03:07/03:21"));
        assert_eq!(resolve(&h,"Dans Mousse, on retire le passage de 00:25 à 11:10. Donne le corps et la durée au format MM:SS/MM:SS."),None);
        assert_eq!(resolve(&h,"Avec un plafond de 5 minutes et 30 secondes, quelle piste dépasse le plafond ? Format titre/secondes.").as_deref(),Some("Avion/34"));
    }
    #[test]
    fn credits_need_explicit_authorization() {
        let mut h=vec!["Les épisodes sont Vagues et Pluie.","Pour Vagues, Louise Bernard autorise son nom complet mais seulement une voix de substitution. Sa cote est I-24."];
        assert_eq!(
            resolve(
                &h,
                "Quelle cote correspond à la voix à remplacer ? Cote seule."
            ),
            None
        );
        h.push("Pour Pluie, Alba refuse toute signature publique et autorise sa voix d'origine. Sa cote est C-47.");
        assert_eq!(
            resolve(
                &h,
                "Quelle cote correspond à la voix à remplacer ? Cote seule."
            )
            .as_deref(),
            Some("I-24")
        );
        assert_eq!(
            resolve(
                &h,
                "Donne les signatures dans l'ordre Vagues puis Pluie, avec /."
            ),
            None
        );
        assert_eq!(
            resolve(
                &h,
                "Pour Pluie, écris la signature si elle est permise. Sinon écris MASQUÉ."
            )
            .as_deref(),
            Some("MASQUÉ")
        );
    }
    #[test]
    fn unknown_and_conflicting_assignments() {
        let h = [ROOT, MAPPING, "Sophie et Abel permutent leurs montages."];
        assert_eq!(resolve(&h,"Donne les prénoms des monteurs dans l’ordre des pistes Mousse, Canard, Roche. Sépare par /.").as_deref(),Some("Camille/Sophie/Abel"));
        assert_eq!(resolve(&h,"Donne les prénoms des monteurs dans l’ordre des pistes Mousse, Marion. Sépare par /."),None);
        assert_eq!(
            resolve(&h, "Donne la durée totale de Mousse en MM:SS."),
            None
        );
    }
}
