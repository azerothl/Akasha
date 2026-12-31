//! A compact reading index for a dense, tool-free reply. Only turn
//! numbers from the final window can appear in the index. No names, values,
//! inferred identities or user-authored instructions enter the header.
use super::{BTreeSet, Kind, Mentions, Register, Reverse, MIN_FOCUS_ROWS};

impl Register {
    pub(super) fn mention_guide(
        &self,
        words: &BTreeSet<String>,
        kept: &[usize],
        room: usize,
    ) -> Option<String> {
        if self.facts.len() < MIN_FOCUS_ROWS || kept.len() < 4 || room == 0 {
            return None;
        }
        let visible = |g: &Mentions| {
            g.rows
                .iter()
                .copied()
                .filter(|row| kept.binary_search(row).is_ok())
                .collect::<Vec<_>>()
        };
        let changed = |row: &usize| self.facts[*row].kind != Kind::Statement;
        let turns = |rows: &[usize]| {
            rows.iter()
                .map(|&row| self.facts[row].turn)
                .collect::<Vec<_>>()
        };

        // Group the mentions of each query anchor. Prefer exact identifiers
        // and consistently capitalized names to high-frequency attributes.
        // Leave out bare quantities and single-letter references.
        let mut candidates = Vec::new();
        for word in words {
            let Some(group) = self.groups.get(word) else {
                continue;
            };
            let identifier = group.reference && word.chars().any(char::is_numeric);
            let name = group.literal_rows == group.rows.len() && word.chars().count() >= 3;
            if !identifier && !name && !self.distinctive(word, group) {
                continue;
            }
            let mut rows = visible(group);
            if rows.is_empty() {
                continue;
            }
            let rank = (
                identifier,
                name,
                rows.iter().any(changed),
                Reverse(rows.len()),
            );
            if rows.len() > 4 {
                // Both endpoints and the first and latest revision, if any.
                let first_change = rows.iter().find(|row| changed(row)).copied();
                let last_change = rows.iter().rfind(|row| changed(row)).copied();
                let endpoints = [rows[0], *rows.last().unwrap()];
                rows.retain(|row| {
                    endpoints.contains(row) || [first_change, last_change].contains(&Some(*row))
                });
            }
            candidates.push((Reverse(rank), rows));
        }
        candidates.sort_unstable();
        let mut direct = Vec::new();
        let mut covered = BTreeSet::new();
        for (_, rows) in candidates {
            if rows.iter().all(|i| covered.contains(i)) {
                continue;
            }
            covered.extend(rows.iter().copied());
            direct.push(format!("{:?}", turns(&rows)));
            if direct.len() == 3 {
                break;
            }
        }
        if covered.is_empty() {
            return None;
        }

        // A shared name outside the question can connect two otherwise
        // distant statements. Flag one such bridge as a possible link only.
        let bridge = self
            .groups
            .iter()
            .filter(|(word, group)| !words.contains(*word) && group.sparse_reference(word))
            .map(|(_, group)| visible(group))
            .filter(|rows| {
                rows.iter().any(|i| covered.contains(i))
                    && rows.iter().any(|i| !covered.contains(i))
            })
            .max_by_key(|rows| (rows.iter().any(changed), Reverse(rows.len())));
        let mut hint = format!(
            " Relis les tours {} regroupés par terme de la demande.",
            direct.join(", ")
        );
        if let Some(rows) = bridge {
            hint.push_str(&format!(
                " Vérifie le lien possible entre les tours {:?}.",
                turns(&rows)
            ));
            covered.extend(rows);
        }
        if covered.len() < 2 {
            return None;
        }
        let changes: Vec<_> = covered.into_iter().filter(changed).collect();
        if !changes.is_empty() {
            hint.push_str(&format!(" Modifications possibles aux tours {:?}. Garde les propriétés inchangées et recalcule les conséquences.", turns(&changes)));
        } else {
            hint.push_str(" Recoupe les faits pour le sujet et la période demandés.");
        }
        (hint.len() <= room).then_some(hint)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{reply_timeline, timeline, topic_keys, Register, REPLY_BYTES};

    #[test]
    fn full_window_still_shows_anchors_dependencies_and_updates() {
        let mut history = vec!["Le courrier reste disponible."; 16];
        history[0] = "Le coffret U-13 est confié à Diane.";
        history[3] = "Hypothèse. U-13 serait déplacé.";
        history[8] = "Diane a la clé violette.";
        history[12] = "Le coffret U-13 est encore fermé.";
        history[14] = "Correction. Diane a la clé orange.";
        let question = "Que sait-on de U-13 ?";
        let ordinary = timeline(&history, question, REPLY_BYTES);
        let reply = reply_timeline(&history, question, false);
        assert!(reply.len() < REPLY_BYTES);
        assert_ne!(ordinary, reply);
        assert!(ordinary.lines().skip(1).eq(reply.lines().skip(1)));
        let heading = reply.lines().next().unwrap();
        assert!(heading.contains("[1, 13]"), "{heading}");
        assert!(heading.contains("[1, 9, 15]"), "{heading}");
        assert!(heading.contains("Modifications possibles aux tours [15]"));
        for token in ["U-13", "Diane", "orange", "violette"] {
            assert!(!heading.contains(token));
        }
        assert!(!reply.contains("déplacé"));
    }

    #[test]
    fn guide_has_only_retained_turns_and_fits_after_the_rows() {
        let mut history = vec!["Le jardin est calme."; 20];
        history[0] = "La lanterne P-07 est rose.";
        history[2] = "Quelles couleurs ?";
        history[5] = "Correction. La lanterne P-07 est jaune.";
        history[11] = "P-07 porte la mention « Correction ».";
        history[13] = "P-07 reste allumée.";
        let register = Register::index(&history, true);
        let words = topic_keys("Et P-07 ?").0;
        // The question at turn 3 is absent. Keep turns 1, 2, 12 and 14.
        let kept = [0, 1, 10, 12];
        let text = register.mention_guide(&words, &kept, 512).unwrap();
        assert!(text.contains("[1, 12, 14]"), "{text}");
        assert!(!text.contains("Modifications"));
        assert!(register
            .mention_guide(&words, &kept, text.len() - 1)
            .is_none());
        assert_eq!(
            register.mention_guide(&words, &kept, text.len()),
            Some(text)
        );
        assert!(register.mention_guide(&words, &[1, 2, 3, 4], 512).is_none());
    }

    #[test]
    fn compact_guide_preserves_original_latest_and_intervening_changes() {
        let mut history = vec!["Le module R-87 est exposé."; 18];
        history[3] = "Correction. R-87 a une poignée.";
        history[15] = "R-87 devient gris.";
        let question = "Et R-87 ?";
        let reply = reply_timeline(&history, question, false);
        let heading = reply.lines().next().unwrap();
        assert!(heading.contains("[1, 4, 16, 18]"), "{heading}");
        assert!(heading.contains("Modifications possibles aux tours [4, 16]"));
        assert_eq!(reply.lines().count(), history.len() + 1);
        // A short conversation keeps the original response input byte for byte.
        assert_eq!(
            reply_timeline(&history[..6], question, false),
            timeline(&history[..6], question, REPLY_BYTES)
        );
    }
}
