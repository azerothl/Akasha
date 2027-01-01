//! Evidence-local quantity bindings for one generation. Occurrences are
//! distinct even when equal. Only masked, retained user facts enter here.
use super::{BTreeMap, Formula};
use crate::inline_reply::{sentences, vector::CALC};
use regex::Regex;
use std::{fmt::Write, sync::LazyLock};

mod scalar;

#[derive(Clone, Default)]
pub(in crate::inline_reply) struct Sources {
    facts: Vec<Fact>,
    groups: Vec<u64>,
    requested: u64,
    excluded: u64,
    incomplete: bool,
}

#[derive(Clone)]
struct Fact {
    turn: usize,
    subject: Option<String>,
    // Only the scalar path needs original case. Never emitted.
    spelling: Option<String>,
    value: i64,
    unit: String,
    pending_unit: Option<String>,
    live: bool,
}

// Carry both provenance and dimensional exponents through the same parser
// as ordinary exact arithmetic. No implicit conversions or rounding.
pub(super) struct Quantity<'a> {
    pub(super) value: i64,
    pub(super) used: u64,
    pub(super) repeated: bool,
    pub(super) units: BTreeMap<&'a str, i16>,
}

impl<'a> Quantity<'a> {
    pub(super) fn scalar(value: i64) -> Self {
        Self {
            value,
            used: 0,
            repeated: false,
            units: BTreeMap::new(),
        }
    }

    pub(super) fn combine(&mut self, op: char, rhs: &Self) -> Option<()> {
        self.repeated |= rhs.repeated || self.used & rhs.used != 0;
        self.used |= rhs.used;
        match op {
            '+' | '-' | '%' => (self.units == rhs.units).then_some(()),
            '*' | '×' | '/' => {
                for (&unit, &power) in &rhs.units {
                    self.add_unit(unit, if op == '/' { -power } else { power });
                }
                Some(())
            }
            _ => None,
        }
    }

    // Exponents are bounded by the token count of a 96-byte expression.
    fn add_unit(&mut self, unit: &'a str, delta: i16) {
        let exponent = self.units.entry(unit).or_default();
        *exponent += delta;
        if *exponent == 0 {
            self.units.remove(unit);
        }
    }
}

// A complete record, with an optional explicit revision prefix. Only an
// exact subject match can replace a version. No similarity-based merging.
static RECORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
    r"(?i)^\s*(?:(correction|rectification|rectificatif|mise à jour|erratum|update|je corrige)\b[\s:–-]+)?",
    r"([\pL][\pL\pM\d'’ _-]{0,47}?)(?:\s+(passe à|devient|est désormais|vaut désormais)\s+|\s*[:=]\s*|\s+)",
    r"(-?(?:0|[1-9][0-9]*)|\[masqué\])\s*([\pL€$£%°]{1,16}(?:/[\pL€$£%°]{1,16})?)?\s*[.!]?\s*$"
)).unwrap()
});

static UNIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)^\s*([\pL€$£%°]{1,16}(?:/[\pL€$£%°]{1,16})?)(?:\s*[.!?]?$|\s+(?:et|ou|puis|and|or|then)\s+)"
).unwrap()
});
static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-?\b[0-9]+\b").unwrap());

// An integer followed by prose can still have a unit. Track only the
// complete adjacent token, never a prefix (e.g. m inside m/s). Accept
// it only if two distinct current records independently attest the
// same notation. This does not invent a subject, enroll the fact in
// a named group or authorize an automatic scalar reduction.
fn adjacent_unit(rest: &str) -> Option<String> {
    let candidate = rest.split_whitespace().next()?;
    if candidate.len() > 64 || candidate.contains(['.', ',', ':', ';']) {
        return None;
    }
    let unit = UNIT.captures(candidate)?.get(1)?.as_str();
    (candidate == unit).then(|| unit.to_owned())
}

impl Sources {
    pub(in crate::inline_reply) fn read(source: &str, history: &str) -> Self {
        Self::read_for(source, history, "")
    }

    pub(in crate::inline_reply) fn read_for(source: &str, history: &str, question: &str) -> Self {
        Self::collect(source, history, question, false).unwrap_or_else(|| Self {
            incomplete: true,
            ..Self::default()
        })
    }

    fn collect(source: &str, history: &str, question: &str, for_scalar: bool) -> Option<Self> {
        if source.len() > 16384 || history.len() > 16384 || question.len() > 16384 {
            return None;
        }
        let mut register = Self {
            incomplete: source.contains("[masqué]") || history.contains("[masqué]"),
            ..Self::default()
        };
        let mut last = 0;
        for row in history.lines().skip(1) {
            let (turn, text) = serde_json::from_str::<(usize, String)>(row).ok()?;
            if turn <= last {
                return None;
            }
            register.append(turn, &text, for_scalar)?;
            last = turn;
        }
        register.append(0, source, for_scalar)?;
        if for_scalar && register.facts.iter().any(|f| f.pending_unit.is_some()) {
            let mut observed = BTreeMap::<String, usize>::new();
            for fact in &register.facts {
                if fact.live && fact.subject.is_some() && !fact.unit.is_empty() {
                    *observed.entry(fact.unit.clone()).or_default() += 1;
                }
            }
            for fact in &mut register.facts {
                if let Some(unit) = fact.pending_unit.take() {
                    if observed.get(&unit).is_some_and(|count| *count >= 2) {
                        fact.unit = unit;
                    }
                }
            }
        }
        let folded = for_scalar.then(|| question.to_lowercase());
        // A series consists of distinct explicitly named records with a
        // common unit. The question can narrow it without adding operands.
        let mut series: BTreeMap<&str, u64> = BTreeMap::new();
        let mut requested = 0;
        for (i, fact) in register.facts.iter().enumerate() {
            if let Some(subject) = fact.subject.as_ref().filter(|_| fact.live) {
                *series.entry(&fact.unit).or_default() |= 1u64 << i;
                let named = if let Some(folded) = &folded {
                    register.prose_match(fact, question, folded)
                } else {
                    question.match_indices(subject.as_str()).any(|(p, s)| {
                        !question[..p].ends_with(char::is_alphanumeric)
                            && !question[p + s.len()..].starts_with(char::is_alphanumeric)
                    })
                };
                if named {
                    requested |= 1u64 << i;
                }
            }
        }
        if let Some(folded) = &folded {
            requested = register.include_parallel_names(requested, folded)?;
        }
        register.requested = requested;
        for group in series.into_values().filter(|g| g.count_ones() > 1) {
            if group & requested == 0 {
                register.groups.push(group);
            } else {
                register.excluded |= group & !requested;
            }
        }
        Some(register)
    }

    fn append(&mut self, turn: usize, text: &str, for_scalar: bool) -> Option<()> {
        let mut correction = false;
        for (sentence, _) in sentences(text) {
            for clause in sentence
                .split(';')
                .flat_map(|s| s.split(", "))
                .flat_map(|s| scalar::parts(s, for_scalar))
                .map(str::trim)
            {
                if for_scalar && scalar::non_integral_text(clause) {
                    // Otherwise the number tokenizer would skip the
                    // fraction and offer reductions over a partial series.
                    return None;
                }
                if for_scalar
                    && scalar::revision_marker(clause)
                    && !NUMBER.is_match(clause)
                    && !clause.contains("[masqué]")
                {
                    correction = true;
                    continue;
                }
                // A remaining number next to a redacted name cannot be
                // attributed to a public subject. Do not expose it as a slot.
                if clause.contains(CALC) {
                    self.incomplete = true;
                    continue;
                }
                if let Some(row) = RECORD.captures(clause).filter(|r| !NUMBER.is_match(&r[2])) {
                    let unit = row.get(5).map_or("", |v| v.as_str());
                    let revised = row.get(1).is_some()
                        || row.get(3).is_some()
                        || (for_scalar && (correction || scalar::version_word(&row[2])));
                    correction = false;
                    let subject = if for_scalar {
                        self.scalar_label(&row[2], unit, revised)?
                    } else {
                        row[2].trim().to_owned()
                    };
                    let mut live = true;
                    for prior in &mut self.facts {
                        if prior.subject.as_deref() == Some(subject.as_str()) {
                            // Two unlabeled versions are ambiguous. A later
                            // explicit revision can disambiguate both.
                            prior.live = false;
                            live &= revised;
                            self.incomplete |= !revised;
                        }
                    }
                    // A hidden replacement retires its previous value too.
                    if &row[4] != "[masqué]" {
                        let value = row[4].parse::<i64>().ok()?;
                        self.push(Fact {
                            turn,
                            subject: Some(subject),
                            spelling: for_scalar.then(|| row[2].trim().to_owned()),
                            value,
                            unit: unit.into(),
                            pending_unit: None,
                            live,
                        })?;
                    }
                    continue;
                }
                if clause.contains("[masqué]") {
                    continue;
                }
                if for_scalar
                    && NUMBER.is_match(clause)
                    && (correction
                        || scalar::revision_marker(clause)
                        || scalar::version_word(clause))
                {
                    // A correction that we cannot bind is not a new operand.
                    return None;
                }
                // Compatibility for unstructured operands. Never cut a
                // date, decimal, time, compound ID or padded code into facts.
                for m in NUMBER.find_iter(clause) {
                    let left = &clause[..m.start()];
                    let right = &clause[m.end()..];
                    let fragment = |a, b: Option<char>| {
                        matches!(a, Some(',' | '.' | ':' | '/' | '-' | '−'))
                            && b.is_some_and(|c| c.is_ascii_digit())
                    };
                    let mut before = left.chars().rev();
                    let mut after = right.chars();
                    if fragment(before.next(), before.next())
                        || fragment(after.next(), after.next())
                        || left.ends_with('−')
                        || (m.as_str().starts_with('-') && left.ends_with(char::is_alphanumeric))
                    {
                        continue;
                    }
                    if let Ok(value) = m.as_str().parse::<i64>() {
                        if value.to_string() == m.as_str() {
                            let unit = UNIT
                                .captures(right)
                                .map(|c| c[1].to_owned())
                                .unwrap_or_default();
                            self.push(Fact {
                                turn,
                                subject: None,
                                spelling: None,
                                pending_unit: if for_scalar && unit.is_empty() {
                                    adjacent_unit(right)
                                } else {
                                    None
                                },
                                value,
                                unit,
                                live: true,
                            })?;
                        }
                    }
                }
            }
        }
        (!correction).then_some(())
    }

    fn push(&mut self, fact: Fact) -> Option<()> {
        if self.facts.len() >= u64::BITS as usize {
            return None;
        }
        self.facts.push(fact);
        Some(())
    }

    pub(in crate::inline_reply) fn incomplete(&self) -> bool {
        self.incomplete
    }

    pub(in crate::inline_reply) fn measured(&self) -> bool {
        self.facts.iter().filter(|fact| fact.live).nth(1).is_some()
    }

    pub(in crate::inline_reply) fn contains(&self, n: i64) -> bool {
        self.facts.iter().any(|f| f.live && f.value == n)
    }

    pub(in crate::inline_reply) fn guide(&self) -> String {
        if !self.measured() {
            return String::new();
        }
        let mut out = String::from("\nPour calculer, écris @{expression} avec les références des faits applicables dans l’ordre des sources (T = tour, Q = demande). Opérations entières exactes + - * / % ou sum, min, max, count, avg, median séparés par |. Couvre les sujets demandés, garde les unités. En plusieurs blocs, fN uniquement dans le premier tableau source.\n");
        for (i, f) in self
            .facts
            .iter()
            .enumerate()
            .filter(|(i, f)| f.live && self.excluded & (1u64 << *i) == 0)
        {
            let from = if f.turn == 0 {
                "Q".into()
            } else {
                format!("T{}", f.turn)
            };
            write!(out, "f{}={from}/{}{} ", i + 1, f.value, f.unit).unwrap();
        }
        out
    }

    pub(super) fn lookup(&self, token: &str) -> Option<Quantity<'_>> {
        let index = if let Some(id) = token.strip_prefix('f') {
            let n = id.parse::<usize>().ok()?;
            if n.to_string() != id {
                return None;
            }
            n.checked_sub(1)?
        } else {
            let n = token.parse::<i64>().ok()?;
            if n.to_string() != token {
                return None;
            }
            if n <= 1 {
                return Some(Quantity::scalar(n));
            }
            let mut candidates = self
                .facts
                .iter()
                .enumerate()
                .filter(|(_, f)| f.live && f.value == n);
            let (i, f) = candidates.next()?;
            if candidates.any(|(_, other)| {
                f.subject.is_some() || other.subject.is_some() || other.unit != f.unit
            }) {
                return None;
            }
            i
        };
        let fact = self.facts.get(index).filter(|f| f.live)?;
        if self.excluded & (1u64 << index) != 0 {
            return None;
        }
        let mut term = Quantity::scalar(fact.value);
        term.used = 1u64 << index;
        if !fact.unit.is_empty() {
            for (i, unit) in fact.unit.split('/').enumerate() {
                term.add_unit(unit, if i == 0 { 1 } else { -1 });
            }
        }
        Some(term)
    }

    fn expression(&self, expr: &str) -> Option<Quantity<'_>> {
        if expr.len() > 96 || expr.contains(['\n', '\r', '\t']) {
            return None;
        }
        let names = BTreeMap::new();
        let mut parser = Formula {
            rest: expr,
            names: &names,
            sources: Some(self),
        };
        let result = parser.parse(0, 0)?;
        (result.used != 0 && parser.rest.trim().is_empty()).then_some(result)
    }

    pub(in crate::inline_reply) fn resolve(&self, expr: &str) -> Option<i64> {
        Some(self.expression(expr)?.value)
    }

    pub(in crate::inline_reply) fn check_coverage(&self, body: &str) -> Option<()> {
        self.project(body, false).map(|_| ())
    }

    pub(in crate::inline_reply) fn bind(&self, body: &str) -> Option<String> {
        self.project(body, false)
    }

    pub(in crate::inline_reply) fn render(&self, body: &str) -> Option<String> {
        self.project(body, true)
    }

    fn project(&self, body: &str, prose: bool) -> Option<String> {
        if body.len() > 16384 {
            return None;
        }
        let mut used = 0;
        let mut rest = body;
        let mut out = String::new();
        for _ in 0..64 {
            let Some((before, after)) = rest.split_once(CALC) else {
                break;
            };
            let (expr, tail) = after.split_once('}')?;
            let result = self.expression(expr)?;
            // A single requested scalar may not double-count an input
            // occurrence. Separate cells may deliberately share a source.
            if prose && result.repeated {
                return None;
            }
            used |= result.used;
            out.push_str(before);
            if prose {
                let attached = |c: char| {
                    c.is_alphanumeric()
                        || matches!(c, '_' | '#' | '-' | '@' | '~' | '}' | '{' | '\x60')
                };
                if before.ends_with(attached) || tail.starts_with(attached) {
                    return None;
                }
                write!(out, "{}", result.value).ok()?;
            } else {
                // Leave marker placement to Sheet, including all its checks
                // on CSV boundaries and JSON string vs numeric slots.
                write!(out, "@{{{}}}", result.value).ok()?;
            }
            rest = tail;
        }
        if rest.contains(CALC)
            || used & self.excluded != 0
            || used & self.requested != self.requested
            || self.groups.iter().any(|g| used & g != 0 && used & g != *g)
        {
            return None;
        }
        out.push_str(rest);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prose_units_need_independent_evidence_and_never_grant_a_subject() {
        for (text, formula) in [
            (
                "Orme : 14 mm. Buis : 24 mm. Il faut 9 mm pour la marge.",
                "@{f1+f2+f3}",
            ),
            (
                "Il faut 9 mm pour la marge. Orme : 14 mm. Buis : 24 mm.",
                "@{f1+f2+f3}",
            ),
        ] {
            let d = Sources::for_calculation(text, "", "Quelle longueur ?").unwrap();
            assert_eq!(d.render(formula).as_deref(), Some("47"));
            assert!(d.reduce("SUM").is_none());
            assert!(Sources::read(text, "").render(formula).is_none());
        }
        for other in ["mm/s", "m", "MM", "mm-long", "objets", "mm2"] {
            let text = format!("Orme : 14 mm. Buis : 24 mm. Il faut 9 {other} pour la marge.");
            let d = Sources::for_calculation(&text, "", "Quelle longueur ?").unwrap();
            assert!(d.render("@{f1+f2+f3}").is_none(), "{other}");
        }
        let d = Sources::for_calculation(
            "Orme : 14 mm. Il faut 9 mm pour la marge.",
            "",
            "Quelle longueur ?",
        )
        .unwrap();
        assert!(d.render("@{f1+f2}").is_none());
    }

    #[test]
    fn equal_values_without_ids_require_distinct_subjects() {
        let sources = Sources::read("Rive : 14 kg ; Crête : 14 kg ; Clos : 9 kg.", "");
        assert!(sources.measured());
        assert_eq!(sources.render("@{sum(f1|f2|f3)}").as_deref(), Some("37"));
        assert_eq!(sources.render("@{count(f1|f2|f3)}").as_deref(), Some("3"));
        assert_eq!(
            sources.bind("nom;quantité\nA;@{f1+f2}\nB;@{f3}").as_deref(),
            Some("nom;quantité\nA;@{28}\nB;@{9}")
        );
        for bad in ["@{f1+f1+f3}", "@{14+14+9}", "@{f2}", "@{f1+f2+f4}"] {
            assert!(sources.render(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn distant_corrections_use_the_retained_version_only() {
        let history = "Guide 99\n[1,\"Rive : 17 kg.\"]\n[23,\"Clos : 9 kg.\"]\n[47,\"Correction : Rive : 21 kg.\"]\n";
        let sources = Sources::read("", history);
        assert!(sources.guide().contains("f3=T47/21kg"));
        assert_eq!(sources.render("@{f2+f3}").as_deref(), Some("30"));
        for bad in ["f1+f2", "17+9", "47", "99", "23", "f47", "f03", "f0"] {
            assert!(sources.resolve(bad).is_none(), "{bad}");
        }
        let current = Sources::read("Rectification : Rive = 26 kg.", history);
        assert_eq!(current.render("@{f2+f4}").as_deref(), Some("35"));
        assert!(!current.contains(21));
        let updated = Sources::read("Rive passe à 26 kg.", history);
        assert_eq!(updated.render("@{f2+f4}").as_deref(), Some("35"));
        let hidden = Sources::read("Correction : Rive = [masqué] kg.", history);
        assert!(!hidden.contains(21) && hidden.resolve("f3").is_none());
        let ambiguous = Sources::read("Rive : 19 kg.", history);
        assert!(ambiguous.incomplete() && !ambiguous.contains(19) && !ambiguous.contains(21));
    }

    #[test]
    fn a_named_subset_does_not_import_the_questions_numbers() {
        let sources = Sources::read_for(
            "Source : 6 m ; Haie : 7 m ; Sentier : 8 m.",
            "",
            "Somme de Haie et Sentier en 42 mots ?",
        );
        assert_eq!(sources.render("@{f2+f3}").as_deref(), Some("15"));
        for bad in ["@{f2}", "@{f1}", "@{f1+f2+f3}", "@{f2+f3+42}"] {
            assert!(sources.render(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn dimensional_checks_follow_nested_dependencies() {
        let sources = Sources::read("Durée : 3 h ; Débit : 5 L/h ; Réserve : 4 L.", "");
        assert_eq!(sources.resolve("f1*f2+f3"), Some(19));
        assert_eq!(sources.resolve("max(f3|f1*f2)"), Some(15));
        for bad in [
            "f1+f2",
            "f1-f3",
            "avg(f1|f3)",
            "f1%f3",
            "f2/0",
            "f3/f1",
            "f3+abs(f1)",
            "f3+7",
            "1+1",
        ] {
            assert!(sources.resolve(bad).is_none(), "{bad}");
        }
        let old = Sources::read("Le seuil est fixé à 45 cm, puis 21 cm et 30 cm.", "");
        assert_eq!(old.resolve("median(45|21|30)"), Some(30));
        assert_eq!(old.resolve("45-21"), Some(24));
    }

    #[test]
    fn privacy_limits_and_partial_expressions_fail_closed() {
        let sources = Sources::read(
            "[masqué] : 42 kg ; Est : 6 kg ; Ouest : 11 kg.",
            "Guide 32\n[18,\"Secret = [masqué]\"]\n",
        );
        assert!(sources.incomplete());
        assert!(!sources.contains(42) && !sources.contains(32) && !sources.contains(18));
        assert_eq!(sources.render("@{f1+f2}").as_deref(), Some("17"));
        for bad in [
            "@{42}",
            "@{f1+f2}@{f1}",
            "ID-@{f1+f2}",
            "@{f1+f2} et @{",
            "@{f1+f2}a",
            "@{f1+f2\n}",
        ] {
            assert!(sources.render(bad).is_none(), "{bad}");
        }
        assert!(Sources::read("", "Guide\n[2,\"ab 3\"]\n[2,\"cd 6\"]").incomplete());
        assert!(Sources::read(&"7;".repeat(65), "").incomplete());
        let invalid = Sources::read("2027-01-02 ; 08:15 ; 7.5 ; A-42 ; clé 004 ; 4,75", "");
        assert!(invalid.guide().is_empty());
        assert!(!invalid.contains(7) && !invalid.contains(42));
    }
}
