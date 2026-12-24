//! Last pass over structured French reports. Leave citation destinations,
//! inline code and quoted source text untouched.
fn prose(text: &str) -> String {
    let mut out = String::new();
    for token in text.split_inclusive(char::is_whitespace) {
        let word = token.trim_end();
        out.push_str(match word {
            "concourance" => "concurrence",
            "committées" => "validées",
            "committée" => "validée",
            "committés" => "validés",
            "committé" => "validé",
            "workflow" => "processus",
            "workflows" => "processus",
            "installers" => "programmes d’installation",
            "wakeups" => "déclenchements",
            "concerni." => "concerné.",
            "concerni," => "concerné,",
            _ => word,
        });
        out.push_str(&token[word.len()..]);
    }
    out
}

pub(super) fn polish(md: &str) -> String {
    let Some((body, end)) = md.split_once("\n\n## Conclusion\n\n") else {
        return md.to_owned();
    };
    let mut seen = std::collections::HashSet::new();
    let mut conclusions = Vec::new();
    for paragraph in end.split("\n\n") {
        if !seen.insert(paragraph.trim()) {
            continue;
        }
        let mut replacement = None;
        if let Some((before, _)) = body.split_once(&format!("\n\n{paragraph}\n\n")) {
            // A reviewer can return an earlier paragraph verbatim. Refer to
            // the actual case and section instead of publishing it twice.
            if let Some((_, section)) = before.rsplit_once("\n## ") {
                let label = section.lines().next().unwrap_or_default();
                if let Some((number, title)) = label.split_once(". ") {
                    if let Some(name) = section
                        .rsplit("\n\n")
                        .find_map(|s| s.strip_prefix("**")?.strip_suffix("**"))
                    {
                        replacement=Some(format!("Pour évaluer **{name}**, commencez par le cas présenté dans la partie {number} (« {title} »). Vérifiez sur vos propres exemples combien d’interventions restent nécessaires pour obtenir le résultat attendu."));
                    }
                }
            }
        }
        conclusions.push(replacement.unwrap_or_else(|| paragraph.to_owned()));
    }
    let report = format!("{body}\n\n## Conclusion\n\n{}", conclusions.join("\n\n"));
    report
        .lines()
        .map(|line| {
            if line.starts_with('>') || line.contains('`') {
                return line.to_owned();
            }
            let (text, links) = line.split_at(line.find(" [S").unwrap_or(line.len()));
            if text.contains("://") {
                return line.to_owned();
            }
            prose(text) + links
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_links_and_avoids_repeating_a_comparison_case() {
        let p = "Test de concourance [S1](<https://ex.org/concourance>)";
        let md=format!("## Introduction\n\n## 1. Utilisation\n\n**A**\n\n{p}\n\n**B**\n\nExemple.\n\n## Conclusion\n\n{p}\n\nAutre.");
        let clean = polish(&md);
        assert!(clean.contains("Test de concurrence [S1](<https://ex.org/concourance>)"));
        assert_eq!(clean.matches("[S1]").count(), 1);
        assert!(clean.contains("évaluer **A**") && clean.ends_with("Autre."));
    }
}
