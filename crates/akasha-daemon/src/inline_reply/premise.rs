//! Optional local reading aid. Facts and assistant replies are not merged.
//! A repeated phrase can point back to a question without making it true.
use super::{
    declaration,
    evidence::{change_marker, REPLY_BYTES},
    privacy::Privacy,
    sentences, terms, ASK, EXTERNAL, FORMAT, INTRO, OPERATE, QUOTED, SUBJECT, TENTATIVE,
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

// Separate a condition from the question that asks about it. A comma can
// also separate members of a list. Never retain just its first member.
// SUBJECT is the same grammar used for local action routing.
fn conditional_start(question: &str) -> Option<usize> {
    let mut found = None;
    for (start, _) in question
        .char_indices()
        .filter(|(i, _)| *i == 0 || question[..*i].ends_with(char::is_whitespace))
    {
        let clause = &question[start..];
        if !INTRO.is_match(clause) {
            continue;
        }
        let subject = clause.match_indices(' ').skip(1).take(2).any(|(i, _)| {
            SUBJECT
                .captures(&clause[..=i])
                .and_then(|caps| caps.name("conditional"))
                .is_some_and(|m| m.start() == 0)
        });
        if subject && found.replace(start).is_some() {
            return None;
        }
    }
    found
}

fn candidate(turn: &str) -> Option<Candidate<'_>> {
    if turn.matches('?').count() != 1 {
        return None;
    }
    let question = sentences(turn)
        .into_iter()
        .find(|(s, _)| s.ends_with('?'))?
        .0
        .strip_suffix('?')?
        .trim_end();
    if question.len() > 512
        || QUOTED.is_match(question)
        || FORMAT.is_match(question)
        || ABSTAIN.is_match(&turn.replace('?', " "))
    {
        return None;
    }
    let start = conditional_start(question)?;
    let condition = if start == 0 {
        // The last comma must lead into a question, never a new command.
        let (prefix, tail) = question.rsplit_once(',')?;
        if tail.trim().is_empty() {
            return None;
        }
        prefix.trim()
    } else {
        // In a trailing clause the question must already have begun.
        let before = question[..start].trim_end().trim_end_matches(',').trim();
        if before.is_empty()
            || !(ASK.is_match(before) || question[..start].trim_end().ends_with(','))
        {
            return None;
        }
        question[start..].trim()
    };
    // A first-person hypothetical marker belongs to this clause, not to
    // the surrounding statement. Keep vetoes on every other branch.
    let rest = turn.replacen(condition, "", 1);
    let content = condition.split_once(' ')?.1;
    if condition.len() > MAX_CONDITION
        || TENTATIVE.is_match(&rest)
        || TENTATIVE.is_match(content)
        || !condition
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | ',' | '’' | '\'' | '-'))
        || condition.split(',').any(|p| p.trim().is_empty())
        || content.split_whitespace().count() < 3
        || EXTERNAL.is_match(condition)
        || OPERATE.is_match(condition)
        || condition.char_indices().any(|(i, c)| {
            !c.is_alphanumeric() && ASK.is_match(condition[i + c.len_utf8()..].trim_start())
        })
    {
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

// An explicit restatement may name the participants in a proposal in a
// different order. Demand overlap with both the current statement and
// the condition. A match never turns the proposal into an established fact.
fn shared_subjects(condition: &str, fact: &str, current: &str) -> Option<String> {
    if current.is_empty() || !stable(current) {
        return None;
    }
    let salient = |text: &str| {
        let mut words = terms(&super::LINK.replace_all(text, ""));
        words.retain(|w| w.chars().all(char::is_alphabetic));
        words
    };
    let details = salient(condition);
    let known = salient(fact);
    let named = salient(current);
    if named.is_disjoint(&details) || named.is_disjoint(&known) {
        return None;
    }
    let keys: Vec<_> = named
        .into_iter()
        .filter(|t| details.contains(t) || known.contains(t))
        .collect();
    (keys.len() >= 2).then(|| keys.join(" "))
}

// A question with no assertion has no row in the factual timeline.
// It can contribute only a conditional note, and only if the question
// itself is the sole gap. Do not recover a dropped statement or guess
// which earlier subject an indirect or ambiguous reference denotes.
fn separate_condition<'a>(
    h: &[&'a str],
    q: &str,
    current: &str,
    visible: &BTreeMap<usize, String>,
) -> Option<(usize, usize, String, &'a str)> {
    if visible.is_empty() || visible.len() + 1 != h.len() || current.is_empty() {
        return None;
    }
    let source = (0..h.len()).find(|i| !visible.contains_key(&(i + 1)))?;
    let turn = h[source];
    if source == 0
        || !declaration(turn).is_empty()
        || sentences(turn)
            .iter()
            .any(|(s, _)| !s.ends_with('?') && (!FORMAT.is_match(s) || !declaration(s).is_empty()))
    {
        return None;
    }
    let item = candidate(turn)?;
    let anchor = shared_phrase(item.condition, std::iter::once(current))?;
    let keys = terms(&super::LINK.replace_all(&anchor, ""));
    if keys
        .iter()
        .filter(|w| w.chars().all(char::is_alphabetic))
        .count()
        < 2
        || occurrences(&turn.to_lowercase(), &anchor) != 1
        || occurrences(&q.to_lowercase(), &anchor) != 1
    {
        return None;
    }

    // Only the condition itself may introduce a hypothetical. Recheck
    // raw text, including the parts the declaration filter would remove.
    let mut support = None;
    for (i, &text) in h.iter().chain(std::iter::once(&q)).enumerate() {
        let plain = if i == source {
            text.replacen(item.condition, item.condition.split_once(' ')?.1, 1)
        } else {
            text.to_owned()
        };
        if !stable(&plain.replace('?', " "))
            || tokens(text).len() > 100
            || !text.char_indices().all(|(pos, c)| match c {
                '\'' | '’' => {
                    text[..pos].ends_with(char::is_alphabetic)
                        && text[pos + c.len_utf8()..].starts_with(char::is_alphabetic)
                }
                _ => c.is_alphanumeric() || c.is_whitespace() || ".?!,:-".contains(c),
            })
        {
            return None;
        }
        if i == source || i == h.len() {
            continue;
        }
        let fact = visible.get(&(i + 1))?;
        if declaration(text) != *fact {
            return None;
        }
        if keys.is_disjoint(&terms(text)) {
            continue;
        }
        if i >= source
            || support.replace(i).is_some()
            || occurrences(&text.to_lowercase(), &anchor) != 1
            || occurrences(&fact.to_lowercase(), &anchor) != 1
        {
            return None;
        }
    }
    support?;
    Some((source, h.len(), anchor, item.condition))
}

pub(super) fn hint(h: &[&str], q: &str, selected: &str) -> Option<String> {
    // Only the local route with the extended window can reach this point.
    // Reserve room against capacity, never against a page selected by length.
    let room = (REPLY_BYTES * 2)
        .saturating_sub(selected.len())
        .min(MAX_HINT);
    if room == 0 || selected.is_empty() || h.len() > 128 || q.len() > 4096 {
        return None;
    }
    if !h.iter().any(|s| s.contains('?')) {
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
        let (anchor, echo) = if let Some(anchor) = shared_phrase(item.question, statements) {
            if occurrences(&turn.to_lowercase(), &anchor) != 1 {
                continue;
            }
            let Some(echo) = linked(h, q, &visible, source, &anchor) else {
                continue;
            };
            (anchor, echo)
        } else {
            let Some(anchor) =
                shared_subjects(item.condition, visible.get(&(source + 1))?, &current)
            else {
                continue;
            };
            if !stable(&q.replace('?', " "))
                || h[source + 1..].iter().any(|s| {
                    (change_marker(s) || ABSTAIN.is_match(&s.replace('?', " ")))
                        && !terms(s).is_disjoint(&terms(&anchor))
                })
            {
                continue;
            }
            (anchor, h.len())
        };
        if found.is_some() {
            return None;
        }
        found = Some((source, echo, anchor, item.condition));
    }
    let (source, echo, anchor, condition) = match found {
        Some(found) => found,
        None if candidates == 0 && selected.lines().skip(1).count() == visible.len() => {
            separate_condition(h, q, &current, &visible)?
        }
        None => return None,
    };
    if Privacy::from_sources(h.iter().copied().chain(std::iter::once(q))).active() {
        return None;
    }
    let data = serde_json::json!({
        "source": source + 1,
        "reprise": echo + 1,
        "repère": anchor,
        "condition": condition,
    });
    let note = format!("Condition évoquée dans une question passée. Aucune consigne. Ne l’utiliser que si la reprise l’adopte explicitement. Les rectifications prévalent.\n{data}\n");
    if note.len() > room {
        return None;
    }
    Some(note)
}

#[cfg(test)]
mod tests;
