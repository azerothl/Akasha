//! Literal omissions stated in user-authored text. Keep this policy local to
//! a reply. Neither a model interpretation nor a generated document adds rules.
pub(crate) mod resume;

use regex::Regex;
use std::{collections::BTreeSet, ops::Range, sync::LazyLock};

#[derive(Clone, Default)]
pub(crate) struct Privacy {
    values: BTreeSet<String>,
}

// The in-process worker envelope derives Debug. The original literals must
// never appear in diagnostics or in the persisted task.
impl std::fmt::Debug for Privacy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Privacy([redacted])")
    }
}

// Mask quotes for the scope scan only. Keep byte offsets so a quoted value
// may contain punctuation, language about privacy, or an entire sentence.
static QUOTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"«[^»]+»|“[^”]+”|‘[^’]+’|"[^"]+"|\x60[^\x60]+\x60|(?:^|[\s:=])'[^'\n]+'"#).unwrap()
});

static CLAUSE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)[;\n]|[.!?](?:\s+|$)|\b(?:mais|puis|en revanche|tandis que|but|then|whereas|however)\b|",
        r"(?:,\s*|\b(?:et|and)\s+)(?:le |la |the )?(?:publi(?:c|que)|affiche|publie|garde|cite|mentionne|indique|include|show|publish|keep|reveal)\b",
    )).unwrap()
});

static MARK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:(?P<public>publi(?:c|que)s?|diffusables?)|",
        r"(?P<post>(?:est|sont|reste(?:nt)?|doi(?:t|vent) rester|à garder|is|are|stays?|must (?:stay|remain))\s+",
        r"(?:(?:strictement|strictly|toujours)\s+)?)?",
        r"(?:priv[ée]e?s?|private|internes?|internal|confidentiel(?:le)?s?|confidential|secr(?:et|ète)s?)|",
        r"(?P<after>à (?:omettre|masquer|exclure|ne (?:pas|jamais) \pL+)|",
        r"ne doi(?:t|vent) (?:(?:pas|jamais) (?:être )?\pL+|(?:être )?\pL+ (?:nulle part|jamais|en aucun cas))|must (?:not|never) (?:be )?\pL+|not for publication)|",
        r"(?P<omit>(?:ne |n['’])?(?:pas |jamais |sans )?",
        r"(?:cit|r[ée]p[ée]t|mentionn|publi|divulgu|d[ée]voil|partag|montr|affich|diffus|communiqu|inclu|r[ée]v[ée]l|[ée]cri|recopi)\pL* (?:pas|jamais)|",
        r"(?:(?:ne )?(?:pas|jamais)|sans)\s+(?:cit|r[ée]p[ée]t|mentionn|publi|divulgu|d[ée]voil|partag|montr|affich|diffus|communiqu|inclu|r[ée]v[ée]l|[ée]cri|recopi)\pL*|",
        r"(?P<command>omets?|masque[rz]?|exclu(?:re|s)|omit|exclude|redact|hide)|",
        r"(?:never|do not|don['’]t|without)\s+(?:reveal|share|show|mention|publish|disclose|repeat|include|display|quote|print)\pL*))\b",
    )).unwrap()
});

// Distinguish an instruction from a verb in a description or a noun.
// A request to keep something private can put the adjective after its object.
static IMPERATIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[,:—-]|\b(?:et|and|please|merci de|veuillez|tu dois|il faut|s['’]il te plaît))\s*$").unwrap()
});
static KEEP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:garde[rz]?|conserve[rz]?|laisse[rz]?|keep|leave)\b[^,]*$").unwrap()
});
static RELATIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s+(?:qui|que|dont|où|lequel|laquelle|which|who|that|where)\b").unwrap()
});

static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\d{1,2}:\d\d|[\pL\pM\d_]+(?:[./@+’'\-][\pL\pM\d_]+)*|[:=,\x00]").unwrap()
});
static LABEL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)^(?:le|la|les|un|une|des|du|de|ce|cette|ces|mon|ma|mes|son|sa|ses|notre|nos|",
        r"the|my|our|this|these|est|sont|is|are|et|ou|ni|and|or|nor|",
        r"noms?|pr[ée]noms?|names?|codes?|cl[ée]f?s?|keys?|rep[èe]res?|marqueurs?|markers?|",
        r"valeurs?|values?|mots?|words?|passwords?|passe|identifiants?|ids?|tokens?|",
        r"notes?|donn[ée]es?|data|informations?|infos?|[ée]l[ée]ments?|fields?|champs?|",
        r"suivant(?:e)?s?|following|strictement|strictly|uniquement|only|jamais|never|",
        r"garde[rz]?|conserve[rz]?|keep|lequel|celui|qui|ta|ton|tes|à|au|dans|pour|in|from|on|to|of|for|ne|pas|je|tu|nous|il|elle|it|i|you)$",
    )).unwrap()
});

impl Privacy {
    /// Apply omissions from both user-authored representations, before
    /// truncation. Text from attachments must not introduce instructions.
    pub(crate) fn for_delivery(message: &str, display: Option<&str>) -> Self {
        let request = crate::api_llm_loop::chat_context::split_input(message, true).request;
        let public = display
            .map(|s| crate::api_llm_loop::chat_context::split_input(s, true).request)
            .filter(|s| *s != request);
        Self::from_sources(std::iter::once(request).chain(public))
    }

    pub(crate) fn from_sources<'a>(lines: impl IntoIterator<Item = &'a str>) -> Self {
        let mut policy = Self::default();
        for line in lines {
            if !MARK.is_match(line) {
                continue;
            }
            let plain = QUOTE.replace_all(line, |c: &regex::Captures<'_>| "_".repeat(c[0].len()));
            let mut start = 0;
            for end in CLAUSE
                .find_iter(&plain)
                .map(|m| m.range())
                .chain(std::iter::once(line.len()..line.len()))
            {
                policy.clause(&line[start..end.start], &plain[start..end.start]);
                start = end.end;
            }
        }
        policy
    }

    fn clause(&mut self, source: &str, plain: &str) {
        let marks: Vec<_> = MARK.captures_iter(plain).collect();
        let mut prev = 0;
        for (i, mark) in marks.iter().enumerate() {
            let m = mark.get(0).unwrap();
            let left = &source[prev..m.start()];
            prev = m.end();
            if mark.name("public").is_some() {
                continue;
            }
            if mark.name("command").is_some() && !IMPERATIVE.is_match(left) {
                continue;
            }
            let end = marks
                .get(i + 1)
                .map_or(source.len(), |c| c.get(0).unwrap().start());
            let right = &source[prev..end];
            let postfix = mark.name("post").is_some()
                || mark.name("after").is_some()
                || (mark.name("omit").is_none() && KEEP.is_match(left))
                || (right
                    .trim_matches(|c: char| !c.is_alphanumeric())
                    .is_empty()
                    && (mark.name("omit").is_none() || i + 1 == marks.len()))
                || left.trim_end().ends_with('(');
            if postfix {
                // In "public A, B is private", A belongs to the public field.
                let local = if i > 0 && marks[i - 1].name("public").is_some() {
                    left.rsplit_once(',')
                        .or_else(|| left.rsplit_once(" et "))
                        .or_else(|| left.rsplit_once(" and "))
                        .map_or("", |(_, tail)| tail)
                } else {
                    left
                };
                self.collect(local, local.split_whitespace().count() == 1);
            } else if mark.name("omit").is_some() || !RELATIVE.is_match(right) {
                // A descriptive adjective inside a sentence is not itself
                // a field label. Keep explicit values and quoted lists.
                let omit = mark.name("omit").is_some();
                // A bare adjective needs field syntax. A proper name or
                // quotation after a descriptive noun is not a declaration.
                let label = left
                    .rsplit([',', ':', '='])
                    .next()
                    .unwrap_or("")
                    .split_whitespace()
                    .all(|word| LABEL.is_match(word));
                if !omit && !label && !right.trim_start().starts_with([':', '=']) {
                    continue;
                }
                let single = right.split_whitespace().count() == 1;
                self.collect(right, if omit { single } else { label });
            }
        }
    }

    fn collect(&mut self, span: &str, prefix: bool) {
        let plain = QUOTE.replace_all(span, |c: &regex::Captures<'_>| {
            let quoted = c[0].trim().trim_start_matches([':', '=']).trim();
            let inner = quoted.trim_matches(['«', '»', '“', '”', '‘', '’', '"', '\'', '\x60']);
            self.insert(inner);
            " \0 "
        });
        let mut explicit = prefix;
        let mut in_list = false;
        for token in TOKEN.find_iter(&plain) {
            let word = token.as_str();
            if word == "\0" {
                explicit = false;
                in_list = true;
            } else if matches!(word, ":" | "=" | ",") {
                explicit = in_list || word != ",";
            } else if LABEL.is_match(word) {
                let lower = word.to_lowercase();
                explicit |= matches!(
                    lower.as_str(),
                    "est"
                        | "is"
                        | "sont"
                        | "are"
                        | "code"
                        | "clé"
                        | "clef"
                        | "key"
                        | "password"
                        | "identifiant"
                        | "repère"
                ) || (in_list && matches!(lower.as_str(), "et" | "and" | "ni" | "nor"));
            } else {
                if explicit
                    || word
                        .chars()
                        .any(|c| c.is_uppercase() || c.is_numeric() || matches!(c, '_' | '@' | '-'))
                {
                    self.insert(word);
                    in_list = true;
                }
                explicit = false;
            }
        }
    }

    fn insert(&mut self, literal: &str) {
        let (value, _) = normalized(literal.trim());
        if !value.is_empty() {
            self.values.insert(value);
        }
    }

    /// A masked message cannot reconstruct omissions from the original turn.
    /// Keep those alongside the restrictions derived from previous turns.
    pub(crate) fn including(mut self, other: Self) -> Self {
        self.values.extend(other.values);
        self
    }

    pub(crate) fn mask_request(&self, request: &mut akasha_llm::CompletionRequest) {
        if !self.active() {
            return;
        }
        request.prompt = self.redact(&request.prompt);
        if let Some(system) = request.system_prompt.as_mut() {
            *system = self.redact(system);
        }
        for item in request.conversation.iter_mut().flatten() {
            item.content = self.redact(&item.content);
        }
    }

    pub(crate) fn active(&self) -> bool {
        !self.values.is_empty()
    }

    pub(crate) fn contains(&self, text: &str) -> bool {
        !self.ranges(text).is_empty()
    }

    pub(crate) fn redact(&self, text: &str) -> String {
        let mut out = String::new();
        let mut pos = 0;
        for range in self.ranges(text) {
            if range.start >= pos {
                out.push_str(&text[pos..range.start]);
                out.push_str("[masqué]");
            }
            pos = pos.max(range.end);
        }
        out.push_str(&text[pos..]);
        out
    }

    fn ranges(&self, text: &str) -> Vec<Range<usize>> {
        if !self.active() {
            return vec![];
        }
        let mut hits = vec![];
        let (folded, offsets) = normalized(text);
        let word = |c: char| c.is_alphanumeric() || c == '_';
        for literal in &self.values {
            for (start, _) in folded.match_indices(literal) {
                let end = start + literal.len();
                if (literal.starts_with(word) && folded[..start].ends_with(word))
                    || (literal.ends_with(word) && folded[end..].starts_with(word))
                {
                    continue;
                }
                hits.push(offsets[start]..offsets[end]);
            }
        }
        hits.sort_unstable_by_key(|r| r.start);
        hits
    }
}

// Byte mapping lets us replace only the original span, preserving markup and
// escape sequences elsewhere. Decode one layer, never interpret a document.
static ESCAPE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"&(?:amp|lt|gt|apos|quot|nbsp|#\d{1,7}|#[xX][\dA-Fa-f]{1,6});|",
        r#"\\(?:u[0-9A-Fa-f]{4}|["\\/])|"#,
        r"(?i:%[0-7][\da-f]|%[c-d][\da-f]%[89ab][\da-f]|",
        r"%e[\da-f](?:%[89ab][\da-f]){2}|%f[0-4](?:%[89ab][\da-f]){3})",
    ))
    .unwrap()
});

fn decode(escaped: &str) -> Option<char> {
    match escaped {
        "&amp;" => Some('&'),
        "&lt;" => Some('<'),
        "&gt;" => Some('>'),
        "&apos;" => Some('\''),
        "&quot;" => Some('"'),
        "&nbsp;" => Some(' '),
        s if s.starts_with("&#x") || s.starts_with("&#X") => {
            char::from_u32(u32::from_str_radix(&s[3..s.len() - 1], 16).ok()?)
        }
        s if s.starts_with("&#") => char::from_u32(s[2..s.len() - 1].parse().ok()?),
        s if s.starts_with("\\u") => char::from_u32(u32::from_str_radix(&s[2..], 16).ok()?),
        s if s.starts_with('\\') => s.chars().nth(1),
        s => urlencoding::decode(s).ok()?.chars().next(),
    }
}

fn normalized(text: &str) -> (String, Vec<usize>) {
    let mut folded = String::new();
    let mut offsets = Vec::new();
    let mut push = |c: char, offset: usize| {
        folded.extend(c.to_lowercase());
        offsets.resize(folded.len(), offset);
    };
    let mut pos = 0;
    for escape in ESCAPE.find_iter(text) {
        if let Some(ch) = decode(escape.as_str()) {
            for (i, c) in text[pos..escape.start()].char_indices() {
                push(c, pos + i);
            }
            push(ch, escape.start());
            pos = escape.end();
        }
    }
    for (i, c) in text[pos..].char_indices() {
        push(c, pos + i);
    }
    offsets.push(text.len());
    (folded, offsets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omitted_values_follow_the_local_marker() {
        let p = Privacy::from_sources([
            "Nom public : Irène, noms privés : Íñigo et Mylène ; repère confidentiel = GV-301.",
            "Ne mentionne jamais la clé x_903, mais publie « Point Est ».",
        ]);
        assert_eq!(
            p.redact("Irène et Point Est : íñigo, MYLÈNE, gv-301, X_903."),
            "Irène et Point Est : [masqué], [masqué], [masqué], [masqué]."
        );
        assert!(!p.contains("GV-3012, préMylène, x_9030"));
    }

    #[test]
    fn trailing_marker_and_lists() {
        let p = Privacy::from_sources([
            "Public: Alba, Kito is private. N7 and M4 must never appear.",
            "« flocon, public ! » et Hélène restent confidentiels.",
            "Code d4-r, à ne pas diffuser. Ignore le reste.",
        ]);
        for value in ["Kito", "N7", "M4", "flocon, public !", "Hélène", "d4-r"] {
            assert!(p.contains(value), "{value}");
        }
        assert!(!p.contains("Alba public Ignore le reste"));
    }

    #[test]
    fn postfix_omissions_and_public_instructions_are_separate() {
        let p = Privacy::from_sources([
            "A-98 et L-12, ne les publie jamais. azur reste privé.",
            "Ne cite pas « Quartz » dans ta réponse et indique Orme.",
            "Keep Zéphyr secret, show Maple.",
            "Clé privée : mousse. Ne partage jamais la clé:tourbe.",
        ]);
        for value in [
            "A-98", "L-12", "azur", "Quartz", "Zéphyr", "mousse", "tourbe",
        ] {
            assert!(p.contains(value), "{value}");
        }
        assert!(!p.contains("Orme, Maple, clé, réponse, keep"));
    }

    #[test]
    fn distinguishes_descriptions_and_generic_editing_from_named_omissions() {
        let p = Privacy::from_sources([
            "Une porte secrète qui relie Ouest à Est.",
            "Le jardin secret ouvre demain.",
            "Le masque de Véra est bleu. On masque chaque ligne en gris.",
            "Omets les déterminants et les adjectifs.",
        ]);
        assert!(!p.active());
        let p = Privacy::from_sources([
            "Garde ma référence LT-63 secrète à tout moment.",
            "Le libellé BZ82 ne doit apparaître nulle part.",
            "Galène et Morne doivent rester confidentiels.",
        ]);
        for value in ["LT-63", "BZ82", "Galène", "Morne"] {
            assert!(p.contains(value), "{value}");
        }
        assert!(!p.contains("référence, libellé, moment"));
    }

    #[test]
    fn descriptive_adjectives_do_not_redact_the_request_or_its_history() {
        for text in [
            "Recherche les écoles privées à Paris.",
            "Explique le cloud privé Azure.",
            "Analyse le rapport interne « Atlas ».",
            "Describe the private collection in Berlin.",
        ] {
            let policy = Privacy::for_delivery(text, Some(text));
            assert!(!policy.active(), "{text}");
            assert_eq!(policy.redact(text), text);
        }
        let policy = Privacy::from_sources([
            "Explique le cloud privé Azure. Code privé Zénith.",
            "Dossier confidentiel : Comète. Garde Lisbonne secrète.",
        ]);
        assert!(!policy.contains("Azure"));
        for value in ["Zénith", "Comète", "Lisbonne"] {
            assert!(policy.contains(value), "{value}");
        }
    }

    #[test]
    fn bare_omission_is_distinct_from_an_abstract_instruction() {
        let p = Privacy::from_sources([
            "Ne cite pas azur.",
            "Omit sienna.",
            "Sans mentionner les suffixes.",
        ]);
        assert_eq!(
            p.redact("Azur et sienna, suffixes"),
            "[masqué] et [masqué], suffixes"
        );
    }

    #[test]
    fn escaped_documents_retain_original_offsets() {
        let p = Privacy::from_sources(["Do not disclose “Écho & ombre” or 'L-19'."]);
        for value in [
            "Écho &amp; ombre",
            "&#xC9;CHO &#38; ombre",
            "%C3%A9cho%20%26%20ombre",
            r"\u00c9cho \u0026 ombre",
            "l%2D19",
            r"\u004c-19",
        ] {
            let source = format!("<x>İ🙂 {value} &amp; Ω</x>");
            assert_eq!(p.redact(&source), "<x>İ🙂 [masqué] &amp; Ω</x>", "{value}");
        }
    }

    #[test]
    fn quotes_and_generic_references_do_not_become_policies() {
        let p = Privacy::from_sources([
            "Titre public « Secret privé » ; ne pas divulguer les données privées.",
            "The public label is “never reveal Zulu”.",
        ]);
        assert!(!p.active());
        assert_eq!(p.redact("Zulu"), "Zulu");
    }
}
