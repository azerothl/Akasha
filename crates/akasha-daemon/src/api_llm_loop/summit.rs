//! Ground elevation and structure height use different reference levels.
//! Keep the calculation local to a single, explicitly labelled metric source.
use regex::Regex;
use std::sync::LazyLock;

#[derive(Debug, PartialEq)]
pub(super) struct Elevation {
    ground: f64,
    height: f64,
}

pub(super) fn requested(question: &str) -> bool {
    let q = question.to_lowercase();
    q.contains("altitude")
        && (q.contains("sommet") || q.contains("pointe"))
        && q.contains("antenne")
        && !q.contains("sans antenne")
        && !q.contains("hors antenne")
        && !q.contains("pieds")
        && !q.split(|c: char| !c.is_ascii_digit()).any(|s| s.len() == 4)
}

impl Elevation {
    pub(super) fn from_snapshot(result: &str) -> Option<Self> {
        static MEASURE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r"(?i)^(?<label>(?:hauteur|altitude) du sol(?:\s*\(au-dessus du niveau de la mer\)| au-dessus du niveau de la mer)|hauteur totale avec antennes?)(?:\s*\((?:mesure |en )?(?<year>\d{4})\))?\s*:\s*(?<value>-?\d{1,5}(?:[.,]\d{1,2})?)\s*(?:m|mètres?)\s*$"
        ).unwrap()
        });
        let mut lines = result.lines();
        if !lines.next()?.starts_with("[browser] Snapshot (") {
            return None;
        }
        let mut ground = None;
        let mut heights = Vec::new();
        for line in lines {
            let Some(m) = MEASURE.captures(line.trim()) else {
                continue;
            };
            let value = m["value"].replace(',', ".").parse::<f64>().ok()?;
            if m["label"].to_lowercase().contains("du sol") {
                if ground.replace(value).is_some_and(|prior| prior != value) {
                    return None;
                }
            } else {
                let year = m.name("year").map(|v| v.as_str());
                heights.push((year, value));
            }
        }
        let (latest, height) = *heights.iter().max_by_key(|(year, _)| year)?;
        if height <= 0.0
            || heights
                .iter()
                .any(|&(year, h)| (year.is_none() || year == latest) && h != height)
        {
            return None;
        }
        Some(Self {
            ground: ground?,
            height,
        })
    }

    pub(super) fn explanation(&self) -> String {
        let metres = |n: f64| format!("{n:.2}").replace('.', ",");
        format!("L’altitude estimée du sommet avec antenne est de **{} m au-dessus du niveau de la mer**. Ce résultat est calculé en additionnant l’altitude du sol ({} m) et la hauteur totale avec antenne ({} m).",
            metres(self.ground + self.height), metres(self.ground), metres(self.height))
    }

    pub(super) fn mentioned_in(&self, answer: &str) -> bool {
        answer
            .split(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.' | '-'))
            .filter_map(|s| {
                s.trim_matches([',', '.'])
                    .replace(',', ".")
                    .parse::<f64>()
                    .ok()
            })
            .any(|value| (value - (self.ground + self.height)).abs() < 0.005)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_total_plus_ground_excludes_floor_and_old_measurements() {
        let source = "[browser] Snapshot (500 bytes):\nHauteur du sol (au-dessus du niveau de la mer)\u{a0}: 17,50\u{a0}mètres\nHauteur du plancher au-dessus du niveau de la mer : 215,61 mètres\nHauteur totale avec antennes (mesure 2024) : 241 mètres\nHauteur totale avec antennes (mesure 2000) : 234 mètres";
        let e = Elevation::from_snapshot(source).unwrap();
        assert!(e.explanation().contains("258,50 m"));
        assert!(e.mentioned_in("Environ **258.5 m**"));
        assert!(!e.mentioned_in("241 m, plancher 215,61 m ou 1258,50 m"));
    }

    #[test]
    fn no_inference_from_ambiguous_units_or_incomplete_sources() {
        let page =
            "[browser] Snapshot (100 bytes):\nAltitude du sol au-dessus du niveau de la mer : 10 m";
        for other in ["", "Hauteur totale avec antenne : 15 pieds", "Hauteur totale sans antenne : 100 m",
            "Hauteur totale avec antenne : 10 m\nHauteur totale avec antenne : 20 m",
            "Hauteur du sol (au-dessus du niveau de la mer) : 0 m\nHauteur totale avec antenne : 42 m"] {
            assert!(Elevation::from_snapshot(&format!("{page}\n{other}")).is_none());
        }
    }

    #[test]
    fn only_current_summit_requests() {
        assert!(requested(
            "Quelle altitude au sommet de la tour avec antenne ?"
        ));
        assert!(!requested("Altitude du dernier étage avec antenne ?"));
        assert!(!requested("Altitude du sommet sans antenne ?"));
        assert!(!requested("Altitude du sommet avec antenne en 1991 ?"));
    }
}
