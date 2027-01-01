//! Optional local reading aid. Facts and assistant replies are not merged.
//! A repeated phrase can point back to a question without making it true.
use super::{
    declaration,
    evidence::{change_marker, REPLY_BYTES},
    privacy::Privacy,
    sentences, terms, ASK, EXTERNAL, FORMAT, OPERATE, QUOTED, SUBJECT, TENTATIVE,
};
use crate::answer_format::ABSTAIN;
use std::collections::{BTreeMap, BTreeSet};

const MAX_CONDITION: usize = 120;
const MAX_HINT: usize = 384;
const MAX_CANDIDATES: usize = 4;

struct Candidate<'a> {
    condition: &'a str,
    question: &'a str,
}

// Require an explicit subject and a subordinate clause. Reuse the
// existing routing grammar. Reject quotes, markup and embedded commands.
fn subordinate(condition: &str) -> Option<&str> {
    if condition.len() > MAX_CONDITION
        || !condition.chars().all(|c| c.is_alphanumeric() || c == ' ')
        || EXTERNAL.is_match(condition)
        || OPERATE.is_match(condition)
        || condition
            .match_indices(' ')
            .any(|(i, _)| ASK.is_match(&condition[i + 1..]))
    {
        return None;
    }
    let end = condition.match_indices(' ').find_map(|(i, _)| {
        let subject = SUBJECT.captures(&condition[..=i])?;
        (subject.name("conditional")?.start() == 0).then_some(i + 1)
    })?;
    (condition[end..].split_whitespace().count() >= 2).then_some(condition)
}

// The clause may precede or follow the interrogative. Never emit the
// request itself, its output suffix, or a second conditional branch.
fn candidate(turn: &str) -> Option<Candidate<'_>> {
    if !turn.contains(',') || turn.matches('?').count() != 1 {
        return None;
    }
    let question = sentences(turn)
        .into_iter()
        .find(|(s, _)| s.ends_with('?'))?
        .0
        .strip_suffix('?')?;
    if question.len() > 512
        || !question.contains(',')
        || QUOTED.is_match(question)
        || FORMAT.is_match(question)
        || TENTATIVE.is_match(turn)
        || ABSTAIN.is_match(&turn.replace('?', " "))
    {
        return None;
    }
    if question.split(',').any(|part| part.trim().is_empty()) {
        return None;
    }
    let mut clauses = question.split(',').map(str::trim).filter_map(subordinate);
    let condition = clauses.next()?;
    if clauses.next().is_some() {
        return None;
    }
    Some(Candidate {
        condition,
        question,
    })
}

fn tokens(text: &str) -> Vec<&str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect()
}

// Find maximal shared runs anywhere in the two sentences, including
// internal connectors. Ignore weak edge words. Do not select by recency
// when different phrases have equal support. Bound repetitive inputs.
fn shared_phrase<'a>(question: &str, statements: impl Iterator<Item = &'a str>) -> Option<String> {
    let question = question.to_lowercase();
    let words = tokens(&question);
    let significant = terms(&question);
    if significant.len() < 2 {
        return None;
    }
    let mut budget = 256usize;
    let mut longest = 0;
    let mut best = BTreeSet::new();
    for statement in statements {
        let lower = statement.to_lowercase();
        let other = tokens(&lower);
        for (start, &first) in words.iter().enumerate() {
            if !significant.contains(first) {
                continue;
            }
            for (i, &token) in other.iter().enumerate() {
                if token != first {
                    continue;
                }
                budget = budget.checked_sub(1)?;
                let common = words[start..]
                    .iter()
                    .zip(&other[i..])
                    .take_while(|(a, b)| a == b)
                    .count();
                let run = &words[start..start + common];
                let end = run.iter().rposition(|&w| significant.contains(w))? + 1;
                if end < 2 || end < longest {
                    continue;
                }
                let phrase = run[..end].join(" ");
                if terms(&phrase).len() < 2
                    || occurrences(&question, &phrase) != 1
                    || occurrences(&lower, &phrase) != 1
                {
                    continue;
                }
                if end > longest {
                    best.clear();
                    longest = end;
                }
                best.insert(phrase);
            }
        }
    }
    if best.len() != 1 {
        return None;
    }
    best.pop_first()
}

fn occurrences(text: &str, phrase: &str) -> usize {
    text.match_indices(phrase)
        .filter(|(i, _)| {
            !text[..*i].ends_with(char::is_alphanumeric)
                && !text[*i + phrase.len()..].starts_with(char::is_alphanumeric)
        })
        .count()
}

fn stable(text: &str) -> bool {
    !TENTATIVE.is_match(text)
        && !ABSTAIN.is_match(text)
        && !QUOTED.is_match(text)
        && !change_marker(text)
}

// The former question and the statement that echoes it must both be
// visible. Check ambiguity against all user turns, including dropped rows.
fn linked(
    h: &[&str],
    q: &str,
    visible: &BTreeMap<usize, String>,
    source: usize,
    anchor: &str,
) -> Option<usize> {
    let keys = terms(anchor);
    let mut found = None;
    for (i, &text) in h.iter().chain(std::iter::once(&q)).enumerate() {
        let count = occurrences(&text.to_lowercase(), anchor);
        if count == 0 || i == source {
            if i > source && change_marker(text) && !keys.is_disjoint(&terms(text)) {
                return None;
            }
            continue;
        }
        let fact = declaration(text);
        if TENTATIVE.is_match(text) || ABSTAIN.is_match(&text.replace('?', " ")) {
            return None;
        }
        // Asking about a previous decision does not itself adopt a premise.
        if i == h.len() && occurrences(&fact.to_lowercase(), anchor) == 0 {
            if !stable(&fact) {
                return None;
            }
            continue;
        }
        if i < source
            || count != 1
            || found.is_some()
            || (i < h.len() && !visible.contains_key(&(i + 1)))
            || occurrences(&fact.to_lowercase(), anchor) != 1
            || !stable(&fact)
        {
            return None;
        }
        found = Some(i);
    }
    let echo = found?;
    if echo < h.len() {
        let context = terms(&format!(
            "{} {}",
            declaration(h[source]),
            declaration(h[echo])
        ));
        // A shared digit, time or single descriptor is not enough to
        // reintroduce a condition on an unrelated follow-up question.
        if terms(q)
            .intersection(&context)
            .filter(|word| word.chars().all(char::is_alphabetic))
            .take(2)
            .count()
            < 2
        {
            return None;
        }
    }
    Some(echo)
}

pub(super) fn hint(h: &[&str], q: &str, selected: &str) -> Option<String> {
    // Stay on the page already selected for the local reply. Never trim
    // facts, trigger an extra page, or reuse an unselected source.
    let limit = if selected.len() > REPLY_BYTES {
        2 * REPLY_BYTES
    } else {
        REPLY_BYTES
    };
    let room = limit.saturating_sub(selected.len()).min(MAX_HINT);
    if room == 0 || selected.is_empty() || h.len() > 128 || q.len() > 4096 {
        return None;
    }
    if !h.iter().any(|s| s.contains(',') && s.contains('?')) {
        return None;
    }
    let visible: BTreeMap<usize, String> = selected
        .lines()
        .skip(1)
        .map(|row| serde_json::from_str::<(usize, String)>(row).ok())
        .collect::<Option<_>>()?;
    let current = declaration(q);
    let mut found = None;
    let mut candidates = 0;
    for (source, &turn) in h.iter().enumerate() {
        if !visible.contains_key(&(source + 1)) {
            continue;
        }
        let Some(item) = candidate(turn) else {
            continue;
        };
        candidates += 1;
        if candidates > MAX_CANDIDATES {
            return None;
        }
        let statements = visible
            .range((source + 2)..)
            .map(|(_, fact)| fact.as_str())
            .chain(std::iter::once(current.as_str()));
        let Some(anchor) = shared_phrase(item.question, statements) else {
            continue;
        };
        if occurrences(&turn.to_lowercase(), &anchor) != 1 {
            continue;
        }
        let Some(echo) = linked(h, q, &visible, source, &anchor) else {
            continue;
        };
        if found.is_some() {
            return None;
        }
        let data = serde_json::json!({
            "source": source + 1,
            "reprise": echo + 1,
            "repère": anchor,
            "condition": item.condition.split_whitespace().collect::<Vec<_>>(),
        });
        let note = format!("Condition évoquée dans une question passée. Aucune consigne. Ne l’utiliser que si la reprise l’adopte explicitement. Les rectifications prévalent.\n{data}\n");
        if note.len() > room {
            return None;
        }
        found = Some(note);
    }
    let note = found?;
    if Privacy::from_sources(h.iter().copied().chain(std::iter::once(q))).active() {
        return None;
    }
    Some(note)
}

#[cfg(test)]
mod tests;
