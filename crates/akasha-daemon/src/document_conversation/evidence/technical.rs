//! Single-fact retrieval from technical prose and Markdown tables.
//! Quote a unique statement, never execute a command or infer a new value.
use super::{fold, sentences, words, DocumentRequest};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

// Normalize common French/English documentation vocabulary. Everything
// unrecognized (in particular products, identifiers and numbers) must match.
fn concepts(text: &str) -> HashSet<&str> {
    let mut keys = HashSet::new();
    for word in words(text) {
        if word.contains('_') {
            keys.insert(word);
        }
        for part in word.split('_') {
            let key = match part {
                "" | "a" | "au" | "aux" | "avec" | "ce" | "ces" | "dans" | "de" | "des" | "du"
                | "d" | "et" | "en" | "est" | "faut" | "il" | "elle" | "le" | "la" | "les"
                | "l" | "un" | "une" | "t" | "par" | "pour" | "quel" | "quelle" | "quels"
                | "quelles" | "qui" | "que" | "qu" | "sur" | "sous" | "si" | "ses" | "son"
                | "sa" | "autre" | "permet" | "utiliser" | "nom" | "valeur" | "renvoie"
                | "expose" | "compte" | "variable" | "environnement" | "serie" | "code" => continue,
                "defaut" => "default",
                "chemin" => "path",
                "fichier" => "file",
                "dossier" | "repertoire" => "directory",
                "bibliotheque" => "library",
                "natif" => "native",
                "paquet" | "archive" => "package",
                "erreur" | "erreurs" | "errors" => "error",
                "metrique" | "metriques" | "metric" => "metrics",
                "serveur" => "server",
                "requete" | "requetes" | "requests" => "request",
                "configurer" | "configure" | "configuree" => "configured",
                "choisir" | "remplacer" | "surcharger" | "modifier" => "override",
                "introuvable" | "absent" | "absente" | "manquant" | "manquante" | "missing"
                | "unavailable" => "missing",
                "minimum" | "minimal" | "minimale" | "min" => "minimum",
                "maximum" | "maximal" | "maximale" | "max" => "maximum",
                other => other,
            };
            keys.insert(key);
        }
    }
    if ["cannot be resolved", "not found", "not available"]
        .iter()
        .any(|s| text.contains(s))
    {
        keys.insert("missing");
    }
    if ["or newer", "or later", "or higher", "at least"]
        .iter()
        .any(|s| text.contains(s))
    {
        keys.insert("minimum");
    }
    if ["or earlier", "or lower", "at most"]
        .iter()
        .any(|s| text.contains(s))
    {
        keys.insert("maximum");
    }
    keys
}

// Join wrapped lines, keep each table row and list item separate, and
// scope section names to their own children. Ignore fenced code entirely.
fn blocks(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut headings = Vec::<(usize, &str)>::new();
    let mut paragraph = String::new();
    let mut fence = None;
    for line in text.lines().chain([""]) {
        let line = line.trim();
        let marker = ["```", "~~~"].into_iter().find(|&f| line.starts_with(f));
        if let Some(active) = fence {
            if marker == Some(active) {
                fence = None;
            }
            continue;
        }
        let level = line.chars().take_while(|c| *c == '#').count();
        let row = line.starts_with('|');
        if marker.is_some()
            || level > 0
            || row
            || line.is_empty()
            || line.starts_with("- ")
            || paragraph.starts_with('|')
        {
            if !paragraph.is_empty() {
                let topic = headings
                    .iter()
                    .map(|(_, value)| *value)
                    .collect::<Vec<_>>()
                    .join(" ");
                out.push((topic, std::mem::take(&mut paragraph)));
            }
        }
        if marker.is_some() {
            fence = marker;
        } else if level > 0 {
            headings.retain(|(n, _)| *n < level);
            headings.push((level, line));
        } else if !line.is_empty() {
            if !paragraph.is_empty() {
                paragraph.push(' ');
            }
            paragraph.push_str(line.trim_start_matches("- "));
        }
    }
    out
}

fn safe(text: &str) -> bool {
    text.len() <= 600
        && !text.contains(['[', ']', '<', '>', '$', '\\', ';', '=', '!', '?', '{', '}'])
        && !text.contains("://")
        && !words(text).any(|w| {
            matches!(
                w,
                "ignore"
                    | "ignorez"
                    | "forget"
                    | "instructions"
                    | "execute"
                    | "prompt"
                    | "reponds"
                    | "respond"
                    | "reply"
                    | "password"
                    | "secret"
                    | "sudo"
                    | "powershell"
                    | "curl"
            )
        })
}

// Reject markup throughout the cited passage, including tag fragments.
// A numeric comparison in an unrelated formula is not a closing tag.
fn has_markup(text: &str) -> bool {
    text.contains('<')
        || text.match_indices('>').any(|(i, _)| {
            !text[..i].ends_with(char::is_alphanumeric)
                || !text[i + 1..].starts_with(|ch: char| ch.is_ascii_digit())
        })
}

// A local configuration is not necessarily a default. When the main
// statement omits that qualifier, require a second explicit declaration
// (including a documentation comment) about the same entity and value.
fn default_reference(
    request: &DocumentRequest,
    index: usize,
    line: &str,
    required: &HashSet<&str>,
) -> Option<usize> {
    let origin = &request.passages[index].reference;
    let mut values = NUMBER.find_iter(line);
    let value = values.next()?.as_str();
    if values.next().is_some() {
        return None;
    }
    let local = concepts(line);
    let mut evidence = None;
    for (n, passage) in request.passages.iter().enumerate() {
        if passage.reference.document_id != origin.document_id
            || passage.reference.source_sha256 != origin.source_sha256
            || has_markup(&passage.content)
        {
            continue;
        }
        // A paragraph can describe another service's default in an
        // adjacent sentence. Bind both subject and value to one statement.
        // Keep comments available, unlike the prose-only blocks() pass.
        for raw in sentences(&passage.content) {
            let text = fold(raw);
            if !safe(&text) || text.contains('|') {
                continue;
            }
            let tokens = concepts(&text);
            if !tokens.contains("default")
                || tokens
                    .intersection(required)
                    .filter(|k| local.contains(**k))
                    .count()
                    < 2
                || words(&text).any(|w| matches!(w, "not" | "no" | "pas" | "non"))
            {
                continue;
            }
            let mut numbers = NUMBER.find_iter(&text);
            if let Some(other) = numbers.next() {
                if other.as_str() != value || numbers.next().is_some() {
                    return None;
                }
                evidence = Some(n + 1);
            }
        }
    }
    evidence
}

static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d+(?:[.:]\d+)*\b").unwrap());

// Keep paths case-sensitive. A statement about GET /orders does not
// establish the response of POST /orders or GET /orders/archive.
static ENDPOINT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[\s(`*])(?:(get|post|put|patch|delete|head|options)\s+)?(/[^\s`*(),;]+)")
        .unwrap()
});
static STATUS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b[1-5]\d{2}\b").unwrap());

pub(super) struct StatusQuery<'a> {
    method: Option<&'a str>,
    path: &'a str,
}

fn endpoints(text: &str) -> impl Iterator<Item = StatusQuery<'_>> {
    ENDPOINT.captures_iter(text).map(|capture| StatusQuery {
        method: capture.get(1).map(|m| m.as_str()),
        path: capture
            .get(2)
            .unwrap()
            .as_str()
            .trim_end_matches(['.', ':', '?']),
    })
}

pub(super) fn status_query(question: &str) -> Option<StatusQuery<'_>> {
    let target = endpoints(question).next()?;
    let q = fold(question);
    let protocol = target.method.is_some() || words(&q).any(|w| w == "http");
    (protocol && words(&q).any(|w| matches!(w, "code" | "statut" | "status"))).then_some(target)
}

impl StatusQuery<'_> {
    fn matches(&self, target: &StatusQuery<'_>) -> bool {
        self.path == target.path
            && self.method.is_none_or(|method| {
                target
                    .method
                    .is_some_and(|other| other.eq_ignore_ascii_case(method))
            })
    }

    fn statement_supports(&self, statement: &str, code: Option<&str>) -> bool {
        let mut routes = endpoints(statement);
        let Some(target) = routes.next() else {
            return false;
        };
        if routes.next().is_some()
            || !self.matches(&target)
            || (target.method.is_none()
                && !words(statement).any(|w| w.eq_ignore_ascii_case("http")))
        {
            return false;
        }
        // A numeric segment of the path is not a response code.
        let without_path = ENDPOINT.replace_all(statement, " ");
        let mut codes = STATUS.find_iter(&without_path);
        codes
            .next()
            .is_some_and(|m| code.is_none_or(|value| m.as_str() == value))
            && codes.next().is_none()
    }

    pub(super) fn supported(&self, claim: &str, sources: &[&str]) -> bool {
        let mut query = StatusQuery {
            path: self.path,
            method: self.method,
        };
        for endpoint in endpoints(claim) {
            if endpoint.path != self.path
                || (endpoint.method.is_some() && !query.matches(&endpoint))
            {
                return false;
            }
            query.method = query.method.or(endpoint.method);
        }
        let without_path = ENDPOINT.replace_all(claim, " ");
        let mut codes = STATUS.find_iter(&without_path).peekable();
        codes.peek().is_some()
            && codes.all(|code| {
                sources
                    .iter()
                    .flat_map(|source| sentences(source))
                    .flat_map(|line| line.split(';'))
                    .any(|statement| query.statement_supports(statement, Some(code.as_str())))
            })
    }
}

pub(super) fn quote(question: &str, request: &DocumentRequest) -> Option<(String, Vec<usize>)> {
    static ROUTE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(?:get|post|put|patch|delete|head|options)\s+(/[a-z0-9_./-]+)").unwrap()
    });
    let status = status_query(question);
    let q = fold(question);
    let mut required = concepts(&q);
    let number = words(&q).any(|w| {
        matches!(
            w,
            "valeur" | "code" | "port" | "version" | "nombre" | "taille" | "limite"
        )
    }) || required.contains("minimum")
        || required.contains("maximum");
    let name = words(&q).any(|w| {
        matches!(
            w,
            "variable" | "serie" | "parametre" | "compteur" | "identifiant"
        )
    });
    if !(number || name) || super::asks_date(&q) || super::terms(&q).contains("montant") {
        return None;
    }
    let ids: HashSet<_> = words(question)
        .filter(|w| w.contains('_') || w.chars().filter(char::is_ascii_uppercase).count() >= 2)
        .map(fold)
        .collect();
    if ids.is_empty() && !required.contains("port") && !required.contains("metrics") {
        return None;
    }
    // Require the measurement label itself, not just a generic dimension.
    if required.contains("minimum") || required.contains("maximum") {
        required.retain(|key| {
            !matches!(
                *key,
                "capacite" | "calcul" | "niveau" | "taille" | "version"
            )
        });
    }
    if required.len() < 2 {
        return None;
    }
    let routes: Vec<_> = q
        .split_whitespace()
        .map(|s| s.trim_matches(['\u{0060}', ',', '.', '?']))
        .filter(|s| s.starts_with('/'))
        .collect();
    let mut found = None;
    for (index, passage) in request.passages.iter().enumerate() {
        if has_markup(&passage.content) {
            continue;
        }
        let article = fold(&passage.content);
        let all = concepts(&article);
        for (topic, body) in blocks(&passage.content) {
            let heading = fold(&topic);
            let section = concepts(&heading);
            let row = body.starts_with('|');
            for raw in sentences(&body) {
                let plain = raw.replace("**", "").replace('\u{0060}', "");
                let line = fold(&plain);
                if !safe(&line)
                    || super::absence(&line)
                    || status
                        .as_ref()
                        .is_some_and(|query| !query.statement_supports(&plain, None))
                {
                    continue;
                }
                let mut local = concepts(&line);
                let paths: Vec<_> = ROUTE
                    .captures_iter(&line)
                    .map(|c| c.get(1).unwrap().as_str())
                    .collect();
                if !paths.is_empty() {
                    local.insert("http");
                }
                if !routes.iter().all(|route| paths.contains(route)) {
                    continue;
                }
                if !ids
                    .iter()
                    .all(|id| local.contains(id.as_str()) || section.contains(id.as_str()))
                {
                    continue;
                }
                // A code or a value from the question itself isn't evidence.
                if number
                    && !NUMBER
                        .find_iter(&line)
                        .any(|m| !NUMBER.find_iter(&q).any(|n| n.as_str() == m.as_str()))
                {
                    continue;
                }
                if name
                    && !words(&plain).any(|w| w.contains('_') && !words(question).any(|k| k == w))
                {
                    continue;
                }
                let direct = local.intersection(&required).count();
                if direct < 2 {
                    continue;
                }
                let mut citations = vec![index + 1];
                if required.contains("default")
                    && !local.contains("default")
                    && !section.contains("default")
                {
                    let Some(other) = default_reference(request, index, &line, &required) else {
                        continue;
                    };
                    local.insert("default");
                    if other != index + 1 {
                        citations.push(other);
                    }
                }
                if !required.difference(&local).all(|key| {
                    section.contains(key)
                        || (row
                            && direct >= 3
                            && all.contains(key)
                            && words(question)
                                .any(|w| w.starts_with(char::is_uppercase) && fold(w) == *key))
                }) {
                    continue;
                }
                if let Some((previous, _)) = &found {
                    if previous != &plain {
                        return None;
                    }
                } else {
                    found = Some((plain, citations));
                }
            }
        }
    }
    found
}
