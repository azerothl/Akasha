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
            let identifier = group.literal() && word.chars().any(char::is_numeric);
            let name = group.literal() && word.chars().count() >= 3;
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
        let mut frontier = BTreeSet::new();
        for (Reverse((identifier, name, ..)), rows) in candidates {
            if rows.iter().all(|i| covered.contains(i)) {
                continue;
            }
            covered.extend(rows.iter().copied());
            if identifier || name {
                frontier.extend(rows.iter().copied());
            }
            direct.push(format!("{:?}", turns(&rows)));
            if direct.len() == 3 {
                break;
            }
        }
        if covered.is_empty() {
            return None;
        }

        // A literal in a directly cited row can refer to a definition
        // whose own source is elsewhere. Walk only from newly reached rows.
        // Retain the intermediate turn in both groups so the model can
        // check the join without assuming that two subjects are identical.
        // Compare whole posting lists before filtering by the window.
        // Different spellings with identical turn sets are one path.
        // Competing paths are evidence to retain, not a basis for a hint.
        let links: BTreeSet<_> = self
            .groups
            .iter()
            .filter(|(word, group)| !words.contains(*word) && group.sparse_reference(word))
            .map(|(_, group)| group.rows.as_slice())
            .collect();
        let mut paths = Vec::new();
        for _ in 0..2 {
            let mut candidates = links.iter().copied().filter(|rows| {
                rows.iter().any(|i| frontier.contains(i))
                    && rows.iter().any(|i| !covered.contains(i))
            });
            let Some(rows) = candidates.next() else {
                break;
            };
            if candidates.next().is_some()
                || rows.iter().any(|row| kept.binary_search(row).is_err())
            {
                break;
            }
            paths.push(format!("{:?}", turns(rows)));
            frontier = rows
                .iter()
                .copied()
                .filter(|i| !covered.contains(i))
                .collect();
            covered.extend(&frontier);
        }
        if covered.len() < 2 {
            return None;
        }
        let mut hint = format!(" Tours à recouper {}.", direct.join(", "));
        if !paths.is_empty() {
            hint.push_str(&format!(" Liens possibles {}.", paths.join(", ")));
        }
        let changes: Vec<_> = covered.iter().copied().filter(changed).collect();
        if !changes.is_empty() {
            hint.push_str(&format!(
                " Modifications possibles aux tours {:?}",
                turns(&changes)
            ));
            // Only show a source when there is a unique strongest candidate
            // in the original index. Filtering first could hide a tie.
            let revisions = self.revisions();
            let mut pairs = Vec::new();
            for group in revisions.chunk_by(|a, b| a.change == b.change).rev() {
                if let [edge] = group {
                    if covered.contains(&edge.source) && covered.contains(&edge.change) {
                        pairs.push(format!(
                            "{}→{}",
                            self.facts[edge.source].turn, self.facts[edge.change].turn
                        ));
                        if pairs.len() == 3 {
                            break;
                        }
                    }
                }
            }
            if !pairs.is_empty() {
                pairs.reverse();
                hint.push_str(&format!(" ({})", pairs.join(", ")));
            }
            hint.push_str(
                ". Vérifie la version de chaque fait pour la période visée, puis recalcule.",
            );
        }
        (hint.len() <= room).then_some(hint)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{reply_timeline, timeline, topic_keys, Register, REPLY_BYTES};

    #[test]
    fn traces_provenance_across_two_references_and_a_later_revision() {
        let mut history = vec!["Le courrier reste disponible."; 18];
        history[0] = "Orée dépend de K-51.";
        history[4] = "K-51 utilise M-42.";
        history[6] = "Hypothèse. M-42 dépendrait de G-93.";
        history[8] = "La fréquence de M-42 vaut 60 Hz.";
        history[10] = "La fréquence de M-43 vaut 75 Hz.";
        history[13] = "Je modifie la fréquence de M-42 à 55 Hz.";
        let q = "Et Orée ?";
        let reply = reply_timeline(&history, q, false);
        let header = reply.lines().next().unwrap();
        assert!(header.contains("[1, 5], [5, 9, 14]"), "{header}");
        assert!(header.contains("9→14"), "{header}");
        assert!(!header.contains("11→14"));
        assert!(!header.contains("M-42") && !header.contains("55"));
        assert!(!reply.contains("G-93"));
        assert!(reply
            .lines()
            .skip(1)
            .eq(timeline(&history, q, REPLY_BYTES).lines().skip(1)));
        assert!(reply.len() < REPLY_BYTES);
    }

    #[test]
    fn an_omitted_candidate_cannot_break_a_tie_between_two_sources() {
        let mut history = vec!["Le courrier reste disponible."; 14];
        history[0] = "K-51 est isolé.";
        history[2] = "M-42 est disponible.";
        history[7] = "Correction. M-42 rejoint K-51.";
        let register = Register::index(&history, true);
        assert_eq!(register.revisions().len(), 2);
        let words = topic_keys("Et K-51 ?").0;
        // The second antecedent was omitted for lack of space.
        let guide = register.mention_guide(&words, &[0, 1, 7, 8], 512).unwrap();
        assert!(guide.contains("Modifications possibles aux tours [8]"));
        assert!(!guide.contains('→') && !guide.contains('3'));
    }

    #[test]
    fn an_omitted_intermediate_turn_cannot_connect_two_distant_sources() {
        let mut history = vec!["Le courrier reste disponible."; 18];
        history[0] = "Orée dépend de K-51.";
        history[4] = "K-51 utilise M-42.";
        history[8] = "M-42 est orange.";
        history[13] = "Correction. M-42 est verte.";
        let register = Register::index(&history, true);
        let words = topic_keys("Et Orée ?").0;
        assert!(register
            .mention_guide(&words, &[0, 1, 8, 13], 512)
            .is_none());
    }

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

    #[test]
    fn a_missing_alternative_cannot_make_a_branch_unambiguous() {
        let mut history = vec!["Le courrier reste disponible."; 14];
        history[0] = "Ambre dépend de K-51 et de M-42.";
        history[1] = "Ambre est disponible.";
        history[4] = "K-51 est bleu.";
        history[7] = "Correction. M-42 est vert.";
        let register = Register::index(&history, true);
        let words = topic_keys("Et Ambre ?").0;
        for kept in [&[0, 1, 4, 7], &[0, 1, 2, 4], &[0, 1, 2, 7]] {
            let guide = register.mention_guide(&words, kept, 512).unwrap();
            assert_eq!(guide, " Tours à recouper [1, 2].");
        }
        let reply = reply_timeline(&history, "Et Ambre ?", false);
        assert!(reply.contains(history[4]) && reply.contains(history[7]));
    }

    #[test]
    fn two_labels_on_the_same_rows_still_form_one_complete_path() {
        let mut history = vec!["Le courrier reste disponible."; 14];
        history[0] = "Ambre dépend de K-51 et de M-42.";
        history[6] = "K-51 et M-42 sont verts.";
        let register = Register::index(&history, true);
        let words = topic_keys("Et Ambre ?").0;
        let guide = register.mention_guide(&words, &[0, 1, 2, 6], 512).unwrap();
        assert!(guide.contains("Liens possibles [1, 7]."), "{guide}");
    }
}
