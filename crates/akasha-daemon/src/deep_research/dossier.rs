//! Evidence is always copied from extracted source text, never from a model summary.
use super::types::ResearchFinding;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub struct Dossier {
    pub compact: bool,
    pub sources: Vec<Rank>,
    pub facts: Vec<Fact>,
    pub coverage: Vec<Cell>,
    pub conflicts: Vec<Conflict>,
    pub review: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Conflict {
    pub left: usize,
    pub right: usize,
    pub detail: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rank {
    pub url: String,
    pub kind: String,
    pub score: u8,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fact {
    pub source: usize,
    pub excerpt: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cell {
    pub question: String,
    pub subject: String,
    pub facts: Vec<usize>,
    pub status: String,
}

pub fn compact(provider: &str, model: &str) -> bool {
    static SIZE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    provider == "akasha_embedded"
        || SIZE
            .get_or_init(|| regex::Regex::new(r"(?i)(?:^|[^\d.])(\d+(?:\.\d+)?)b(?:\W|$)").unwrap())
            .captures(model)
            .and_then(|c| c[1].parse::<f32>().ok())
            .is_some_and(|s| s > 0.0 && s <= 10.0)
}
fn terms(text: &str) -> BTreeSet<String> {
    text.split_whitespace()
        .filter(|s| !s.contains("://"))
        .flat_map(|s| s.split(|c: char| !c.is_alphanumeric()))
        .map(str::to_lowercase)
        .filter(|s| {
            s.chars().count() >= 3
                && !matches!(
                    s.as_str(),
                    "the"
                        | "and"
                        | "for"
                        | "des"
                        | "les"
                        | "aux"
                        | "une"
                        | "avec"
                        | "sur"
                        | "dans"
                        | "pour"
                        | "par"
                        | "qui"
                        | "que"
                        | "quels"
                        | "quelles"
                        | "quel"
                        | "sont"
                        | "cette"
                        | "entre"
                        | "comment"
                        | "compare"
                        | "français"
                        | "what"
                        | "how"
                        | "est"
                        | "explique"
                        | "plus"
                        | "leur"
                        | "ses"
                        | "desquels"
                        | "ces"
                )
        })
        .map(|w| match w.as_str() {
            "tâches" | "tâche" | "tasks" => "task".into(),
            "mémoire" => "memory".into(),
            "modèles" | "modèle" | "models" => "model".into(),
            "clavier" => "keyboard".into(),
            "libellés" | "labels" => "label".into(),
            "erreurs" | "errors" => "error".into(),
            "lecture" | "lectures" | "reading" | "readers" => "read".into(),
            "écriture" | "écritures" | "writing" | "writers" => "write".into(),
            _ => w.chars().take(6).collect(),
        })
        .collect()
}
fn host(raw: &str) -> String {
    url::Url::parse(raw)
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|s| s.trim_start_matches("www.").to_owned())
        })
        .unwrap_or_default()
}
fn project(raw: &str) -> Option<String> {
    let u = url::Url::parse(raw).ok()?;
    if !matches!(
        u.host_str(),
        Some("github.com" | "raw.githubusercontent.com")
    ) {
        return None;
    }
    let mut path = u.path_segments()?;
    Some(format!("{}/{}", path.next()?, path.next()?).to_lowercase())
}
pub struct Criteria {
    seeds: Vec<String>,
    keywords: BTreeSet<String>,
    subjects: Vec<(String, String)>,
}
impl Criteria {
    pub fn new(topic: &str) -> Self {
        let seeds = super::parse::question_source_urls(topic, 28);
        let mut subjects = Vec::new();
        let lower = topic.to_lowercase();
        if ["compar", " vs ", " versus ", "différences entre"]
            .iter()
            .any(|k| lower.contains(k))
        {
            for url in &seeds {
                if let Some(key) = project(url) {
                    let label = key
                        .split('/')
                        .nth(1)
                        .unwrap_or_default()
                        .replace(['-', '_'], " ");
                    if !subjects.iter().any(|(s, _)| s == &key) {
                        subjects.push((key, label));
                    }
                }
            }
        }
        if !(2..=4).contains(&subjects.len()) {
            subjects.clear();
            // Without explicit repositories, use only clearly delimited comparison pairs.
            static PAIR: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
            let pair = PAIR.get_or_init(|| regex::Regex::new(
                r"(?i)(?:\b(?:compare[rz]?|comparaison entre|différences entre|compare and contrast)\s+|^)([\w.+-]+(?: [\w.+-]+){0,3}?) (?:vs\.?|versus|et|and|avec|with) ([\w+-]+(?: [\w+-]+){0,3}?)(?:[.,:;?!]|$| (?:pour|sur|for|in|selon|dans|en|au|https?://))"
            ).unwrap());
            if let Some(pair) = pair.captures(topic.trim()) {
                let explicit = ["compar", " vs ", " vs. ", " versus ", "différences entre"]
                    .iter()
                    .any(|k| lower.contains(k));
                if explicit && pair[1] != pair[2] {
                    subjects.extend([1, 2].map(|i| (String::new(), pair[i].to_lowercase())));
                }
            }
        }
        Self {
            seeds,
            keywords: terms(topic),
            subjects,
        }
    }
    pub fn rank(&self, url: &str, title: &str, text: &str) -> Rank {
        let h = host(url);
        let repo = project(url);
        let path = url::Url::parse(url)
            .ok()
            .map(|u| u.path().to_lowercase())
            .unwrap_or_default();
        let pinned = self.seeds.iter().any(|s| s == url);
        let related = self.seeds.iter().any(|s| {
            if let Some(key) = repo.as_ref() {
                project(s).as_ref() == Some(key)
            } else {
                !h.is_empty() && h == host(s)
            }
        });
        let community = path.contains("/issues/")
            || path.contains("/discussions/")
            || matches!(
                h.as_str(),
                "reddit.com" | "stackoverflow.com" | "gist.github.com"
            );
        let (kind, base) = if pinned {
            ("provided", 65)
        } else if community {
            ("community", 15)
        } else if related {
            ("same_origin", 52)
        } else if h.ends_with(".gov")
            || h.ends_with(".gouv.fr")
            || matches!(h.as_str(), "w3.org" | "rfc-editor.org" | "ietf.org")
        {
            ("institution", 48)
        } else if h.starts_with("docs.") || path.contains("/docs/") || path.ends_with("readme.md") {
            ("documentation", 38)
        } else {
            ("web", 23)
        };
        let overlap = terms(&format!("{title} {text}"))
            .intersection(&self.keywords)
            .count()
            .min(6);
        let score = base + 5 * overlap as u8 + if text.len() > 300 { 5 } else { 0 };
        Rank {
            url: url.to_owned(),
            kind: kind.into(),
            score,
        }
    }
    pub fn sort(&self, hits: &mut [(String, String, String)]) {
        hits.sort_by_cached_key(|(title, url, desc)| {
            std::cmp::Reverse(self.rank(url, title, desc).score)
        })
    }
    pub fn build(
        &self,
        questions: &[String],
        findings: &[ResearchFinding],
        small: bool,
    ) -> Dossier {
        let mut d = Dossier {
            compact: small,
            ..Default::default()
        };
        let mut seen = HashSet::new();
        let mut corpus = Vec::new();
        for f in findings {
            let Some(text) = f.evidence.as_deref().filter(|_| !f.url.is_empty()) else {
                continue;
            };
            let source = d.sources.len();
            d.sources.push(self.rank(&f.url, &f.title, text));
            for line in text
                .lines()
                .map(str::trim)
                .filter(|l| (45..=1250).contains(&l.len()))
                .take(48)
            {
                if !seen.insert(
                    line.split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .to_lowercase(),
                ) {
                    continue;
                }
                corpus.push((source, line, terms(line)));
            }
        }
        let mut mapped = std::collections::HashMap::new();
        let mut subjects = self.subjects.clone();
        if subjects.is_empty() {
            subjects.push((String::new(), String::new()))
        }
        for question in questions.iter().take(8) {
            let mut keys = terms(question);
            for (_, label) in &subjects {
                for term in terms(label) {
                    keys.remove(&term);
                }
            }
            for (repo, subject) in &subjects {
                let mut candidates = Vec::new();
                for (i, (source, _, words)) in corpus.iter().enumerate() {
                    let rank = &d.sources[*source];
                    if repo.is_empty() && !subject.is_empty() {
                        let label = subject.replace(' ', "");
                        let name = host(&rank.url);
                        let named = name.split('.').any(|part| part.replace('-', "") == label)
                            || project(&rank.url).is_some_and(|key| {
                                key.split('/')
                                    .nth(1)
                                    .unwrap_or_default()
                                    .replace(['-', '_'], "")
                                    == label
                            })
                            || corpus[i].1.to_lowercase().contains(subject.as_str());
                        if !named {
                            continue;
                        }
                    }
                    if !repo.is_empty()
                        && project(&rank.url).as_ref() != Some(repo)
                        && host(&rank.url).split('.').next()
                            != Some(subject.replace(' ', "").as_str())
                    {
                        continue;
                    }
                    let hits = words.intersection(&keys).count();
                    if hits > 0 {
                        candidates.push((i, hits.min(5) * 12 + rank.score as usize));
                    }
                }
                candidates.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
                let mut facts = Vec::new();
                let mut origins = HashSet::new();
                for (i, _) in candidates {
                    let (source, line, _) = &corpus[i];
                    let url = &d.sources[*source].url;
                    let origin = project(url).unwrap_or_else(|| host(url));
                    if !origins.insert(origin) {
                        continue;
                    }
                    let id = *mapped.entry(i).or_insert_with(|| {
                        d.facts.push(Fact {
                            source: *source,
                            excerpt: line.to_string(),
                        });
                        d.facts.len() - 1
                    });
                    facts.push(id);
                    if facts.len() == 3 {
                        break;
                    }
                }
                let status = match facts.len() {
                    0 => "missing",
                    1 => "single",
                    _ => "multiple",
                };
                d.coverage.push(Cell {
                    question: question.clone(),
                    subject: subject.clone(),
                    facts,
                    status: status.into(),
                });
            }
        }
        // Preserve a representative passage even for a source outside the plan.
        let mut represented = d.facts.iter().map(|f| f.source).collect::<HashSet<_>>();
        for (source, line, _) in &corpus {
            if represented.insert(*source) && d.facts.len() < 64 {
                d.facts.push(Fact {
                    source: *source,
                    excerpt: line.to_string(),
                });
            }
        }
        d
    }
}
impl Dossier {
    pub fn gaps(&self) -> Vec<String> {
        let mut cells = self
            .coverage
            .iter()
            .filter(|c| c.facts.len() < 2)
            .collect::<Vec<_>>();
        cells.sort_by_key(|c| c.facts.len());
        cells
            .into_iter()
            .take(3)
            .map(|c| {
                format!("{} {}", c.subject, c.question)
                    .split_whitespace()
                    .filter(|w| !w.contains("://"))
                    .take(15)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .filter(|q| !q.is_empty())
            .collect()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn named_comparison_without_urls() {
        let c = Criteria::new("Compare Hermes Agent et Akasha pour une équipe");
        assert_eq!(c.subjects.len(), 2);
        assert_eq!(c.subjects[1].1, "akasha");
        assert!(Criteria::new("Lecture et écriture").subjects.is_empty());
    }
    #[test]
    fn model_profiles() {
        assert!(compact("ollama", "qwen3.5:9b"));
        assert!(!compact("ollama", "qwen3:32b"));
        assert!(!compact("ollama", "unknown"));
    }
    #[test]
    fn coverage_is_per_project_and_ignores_model_summaries() {
        let a = "https://github.com/x/alpha";
        let b = "https://github.com/y/beta";
        let c = Criteria::new(&format!("Compare Alpha et Beta {a} {b}"));
        let line = "Les documents sont indexés et organisés dans des dossiers locaux.";
        let f = ResearchFinding {
            url: a.into(),
            title: String::new(),
            summary: "automatisation".into(),
            evidence: Some(line.into()),
            image_url: None,
        };
        let d = c.build(&["documents".into(), "automatisation".into()], &[f], true);
        assert_eq!(d.facts[0].excerpt, line);
        assert_eq!(d.coverage.len(), 4);
        assert_eq!(d.coverage[0].status, "single");
        assert_eq!(d.coverage[1].status, "missing");
        assert_eq!(d.coverage[2].status, "missing");
        assert_eq!(d.gaps()[0], "beta documents");
        assert!(c.rank(a, "", "").score > c.rank("https://reddit.com/x", "", "").score);
    }
}
