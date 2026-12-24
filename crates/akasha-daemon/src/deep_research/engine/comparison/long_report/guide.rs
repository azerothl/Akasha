//! Editorial aids describe a proposed exercise, never measured results.
//! References to sections are resolved locally, without model-written URLs.
use super::*;

#[derive(Deserialize)]
struct Exercise {
    situation: String,
    #[serde(default)]
    etapes: Vec<String>,
    #[serde(default)]
    controles: Vec<Check>,
    #[serde(default)]
    arbitrage: String,
}

#[derive(Deserialize)]
struct Check {
    partie: usize,
    action: String,
    verification: String,
}

fn safe(text: &str, max: usize) -> bool {
    plain(text)
        && !needs_revision(text)
        && text.chars().count() <= max
        && !text.contains(['*', '`', '→', '#'])
}

fn safe_action(text: &str) -> bool {
    let lower = text.to_lowercase().replace('’', "'");
    ![
        "supprim",
        "effac",
        "écras",
        "déplac",
        "désinstall",
        "réinitialis",
        "formater",
        "détrui",
        "remplacer le fichier",
        "en production",
        "en cours d'exécution",
        "pendant l'exécution",
    ]
    .iter()
    .any(|v| lower.contains(v))
}

fn format_exercise(e: Exercise, sections: &[(String, String)]) -> Option<String> {
    if !safe(&e.situation, 650) || !safe_action(&e.situation) {
        return None;
    }
    let mut body = if e.situation.split_whitespace().count() <= 45 && !e.situation.contains(" qui ")
    {
        e.situation
    } else {
        "Pour cet essai, utilisez des données fictives. Notez le résultat obtenu à chaque étape et les corrections nécessaires.".to_owned()
    };
    let diagram =
        (3..=5).contains(&e.etapes.len()) && e.etapes.iter().all(|s| safe(s, 65) && safe_action(s));
    if diagram {
        body.push_str(&format!(
            "\n\n> **Parcours proposé** → {}",
            e.etapes.join(" → ")
        ));
    }
    let mut seen = std::collections::HashSet::new();
    let mut rows = Vec::new();
    for row in e.controles.into_iter().take(6) {
        if row.verification.contains("tant que ")
            && !sections.iter().any(|(_, body)| body.contains("tant que "))
        {
            continue;
        }
        if row.partie == 0
            || row.partie > sections.len()
            || !safe(&row.action, 180)
            || !safe_action(&row.action)
            || !safe_action(&row.verification)
            || !safe(&row.verification, 250)
            || !seen.insert(row.action.to_lowercase())
        {
            continue;
        }
        rows.push(format!(
            "| {} | {} | § {} |",
            row.action, row.verification, row.partie
        ));
    }
    if rows.len() >= 2 {
        body.push_str(
            "\n\n| Action à essayer | Point à vérifier | Partie |\n| --- | --- | --- |\n",
        );
        body.push_str(&rows.join("\n"));
    } else if !diagram {
        return None;
    }
    if safe(&e.arbitrage, 420) && e.arbitrage.ends_with('?') {
        body.push_str(&format!("\n\n{}", e.arbitrage));
    }
    Some(body)
}

pub(super) async fn finish(
    ctx: &ResearchContext,
    topic: &str,
    intro: &str,
    mut sections: Vec<(String, String)>,
    end: &str,
    limit: Option<usize>,
) -> Option<String> {
    let base = assemble(intro, &sections, end, limit)?;
    if limit.is_some_and(|n| word_count(&base) + 100 > n) {
        return Some(base);
    }
    let material = sections
        .iter()
        .enumerate()
        .map(|(i, (title, body))| {
            let text = body
                .split_whitespace()
                .filter(|w| !w.contains("://"))
                .collect::<Vec<_>>()
                .join(" ");
            json!({"partie":i+1,"titre":title,"texte":text})
        })
        .collect::<Vec<_>>();
    let question = topic
        .split_whitespace()
        .filter(|w| !w.contains("://"))
        .collect::<Vec<_>>()
        .join(" ");
    let prompt = format!(
        r#"Demande : {question}
Parties du rapport : {}
Décide si un exercice pratique aiderait le lecteur à appliquer ces constats. Si le sujet est purement descriptif, historique ou ne s'y prête pas, réponds {{}}. Sinon, propose une mise en situation fictive précise, sans inventer de résultat ou de capacité. Pour une comparaison, propose un essai à réaliser à l'identique sur les deux solutions. Pour un guide, fais tester le point le plus difficile. Présente trois à cinq contrôles distincts et observables, en indiquant le numéro exact de la partie concernée. Les actions commencent par un infinitif et les vérifications sont des questions. Termine par une question qui aide à interpréter les résultats. Aucune recommandation commerciale. Pour la situation, une seule phrase décrivant un exemple fictif en 30 mots maximum, sans aucun nom de produit. Pour un parcours utilisateur, un cycle, un mécanisme ou une procédure, représente la séquence par trois à cinq étapes ordonnées de quatre mots maximum. Pour une simple liste de critères indépendants laisse etapes vide. Utilise uniquement des données fictives dans une copie de test. Aucune commande, déplacement de fichier, suppression, modification en production ou transmission de données. Préfère des observations en lecture seule. Pas de jargon, de Markdown, de titre, de promesse ou d'affirmation sur les produits. Rédige en français. Format JSON :
{{"situation":"Imaginez ...","etapes":["..."],"controles":[{{"partie":1,"action":"...","verification":"... ?"}}],"arbitrage":"..."}}"#,
        json!(material)
    );
    let exercise = ask(ctx, prompt)
        .await
        .and_then(|s| serde_json::from_str::<Exercise>(&s).ok())
        .and_then(|e| format_exercise(e, &sections));
    if let Some(body) = exercise {
        sections.push(("Mise en pratique".into(), body));
        if let Some(md) = assemble(intro, &sections, end, limit) {
            return Some(md);
        }
    }
    Some(base)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exercise_filters_broken_references_and_keeps_order() {
        let sections = vec![("A".into(), "B".into()), ("C".into(), "D".into())];
        let example = Exercise {
            situation: "Imaginez une réunion.".into(),
            etapes: vec!["Lire".into(), "Comparer".into(), "Vérifier".into()],
            controles: [1, 2, 9]
                .map(|n| Check {
                    partie: n,
                    action: format!("Action {n}"),
                    verification: "Quel résultat ?".into(),
                })
                .into(),
            arbitrage: String::new(),
        };
        let md = format_exercise(example, &sections).unwrap();
        assert!(
            md.contains("Lire → Comparer → Vérifier")
                && md.contains("| § 2 |")
                && !md.contains("Action 9")
        );
        assert!(!safe("[lien](https://example.org)", 50));
        assert!(!safe("texte | colonne", 50));
        assert!(!safe_action("Déplacer une base pendant son utilisation"));
    }
}
