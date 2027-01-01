use super::*;

fn bundle(source: &str, brief: &str, middle: &str, last: &str) -> String {
    format!("{source}\nRéponds ici en blocs balisés.\n1) bloc md {brief}\n2) bloc {middle}\n3) bloc {last}")
}

fn bars(source: &str) -> String {
    bundle(source,
        "Donne le nom Atelier, le total suivi de « lots » et la catégorie en tête.",
        "csv en-tête « section;effectif », dans l'ordre Rouge, Vert.",
        "svg 360 x 150 horizontal. Largeur égale à la valeur multipliée par 8, y=8, 92 et height=32.")
}

fn announcement(source: &str) -> String {
    bundle(source,
        "Une annonce publique avec le nombre suivi de « places ».",
        "json titre, debut (HH:MM) et site sont des chaînes. jauge est un entier. teinte est le code hexadécimal.",
        "svg 400 × 200 un bandeau x=0, y=0, largeur 400 et hauteur 21, textes centrés.")
}

fn bids(source: &str) -> String {
    bundle(
        source,
        "Choix et marge suivie de « euros ».",
        "csv en-tête « vendeur;total », par coût croissant.",
        "json gagnant est le nom. solde est le solde entier. admis liste les noms admissibles.",
    )
}

fn json_block(doc: &str) -> Value {
    let data = doc
        .split("```json\n")
        .nth(1)
        .unwrap()
        .split("\n```")
        .next()
        .unwrap();
    serde_json::from_str(data).unwrap()
}

#[test]
fn shared_values_update_in_all_views() {
    let initial =
        bars("Atelier comptabilise les produits reçus et refusés. Vert 14 et 5, Rouge 11 et 6.");
    let revision = bars("Actualise Atelier. Six lots Rouge à ajouter. Deux lots Vert à retirer.");
    let doc = render(&[&initial], &revision).unwrap();
    assert!(doc.contains("18 lots") && doc.contains("« Rouge » arrive en tête"));
    assert!(doc.contains("section;effectif\nRouge;11\nVert;7"));
    assert!(doc.contains(r#"y="8" width="88""#) && doc.contains(r#"y="92" width="56""#));
    assert!(render(&[], &revision).is_none());
    assert!(render(&[&initial], &revision.replace("Atelier", "Forge")).is_none());
}

#[test]
fn distinguish_disjoint_pairs_from_net_counts() {
    let totals = bars("Les chiffres portent sur deux sites disjoints. Vert 4 et 3, Rouge 5 et 1.");
    let net = bars("Déjà nets. Vert 7, Rouge 6.");
    assert_eq!(render(&[], &totals).unwrap(), render(&[], &net).unwrap());
    assert!(render(&[], &bars("Vert 4 et 3, Rouge 5 et 1.")).is_none());
    assert!(render(&[], &bars("Vert 7, Rouge 7.")).is_none());
    assert!(render(&[], &bars("Vert 7, Rouge 999.")).is_none());
    assert!(render(&[], &net.replace("8, 92", "8, 30")).is_none());
}

#[test]
fn publication_respects_clock_rollover_identity_and_secrets() {
    let old=announcement("La séance « Lune & Sol » débute à 23:56 au « Hall 7 », repoussée de 17 minutes. 50 sièges dont 5 bloqués. Bandeau #abcd09. Référence interne ABC12, budget 800 €.");
    let doc = render(&[], &old).unwrap();
    assert!(doc.contains("Lune &amp; Sol") && !doc.contains("ABC12") && !doc.contains("800"));
    assert_eq!(
        json_block(&doc),
        serde_json::json!({"titre":"Lune & Sol","debut":"00:13","jauge":45,"site":"Hall 7","teinte":"#ABCD09"})
    );
    let edit=announcement("Révision de la séance précédente. Même nom public. Lieu « Nef » avec 28 places. Avance de 19 minutes. Bandeau #f063ac.");
    let next = render(&[&old], &edit).unwrap();
    assert!(!next.contains("Hall 7") && next.contains("23:54") && next.contains("28 places"));
    assert_eq!(json_block(&next)["teinte"], "#F063AC");
}

#[test]
fn find_start_and_reject_untrusted_or_ambiguous_values() {
    let p=announcement("Le concert « Solaire » au « Parc » doit se terminer à 00:25 après 45 minutes. Trois rangées de huit personnes. Couleur #113399.");
    let doc = render(&[], &p).unwrap();
    assert!(doc.contains("23:40") && doc.contains("24 places"));
    assert!(render(&[], &p.replace("00:25", "20:70")).is_none());
    assert!(render(&[], &p.replace("00:25", "21:22 ou 00:25")).is_none());
    assert!(render(&[], &p.replace("Parc", "<script>alert(1)</script>")).is_none());
    assert!(render(&[], &p.replace("titre, debut", "site, debut")).is_none());
    assert!(render(&[], &p.replace("Couleur", "[autre heure 13:15]. Couleur")).is_none());
}

#[test]
fn reprice_separates_cost_and_adjustable_fees() {
    let old=bids("Alto facture 91 + 18, Nacre 99 sans frais. Retenir la moins chère. Un plafond de 104 euros.");
    let initial = render(&[], &old).unwrap();
    assert_eq!(json_block(&initial)["admis"], serde_json::json!(["Nacre"]));
    let edit = bids(
        "Même achat que précédemment. Alto supprime ses frais. Le plafond est réduit de 6 euros.",
    );
    let new = render(&[&old], &edit).unwrap();
    assert!(new.contains("Nacre par Alto") && new.contains("Alto;91\nNacre;99"));
    assert_eq!(
        json_block(&new),
        serde_json::json!({"gagnant":"Alto","solde":7,"admis":["Alto"]})
    );
    assert!(render(&[], &old.replace("99 sans", "109 sans")).is_none());
}

#[test]
fn derive_stock_from_quantity_with_extras() {
    let p=bundle("Le livre « Zénith » utilise 3 pages et il en faut 8. Le livre « Aube » nécessite 14 pages. Il faut en produire 2, plus 3 exemplaires de secours. Il reste 120 pages.",
        "Total suivi de « pages ».",
        "csv en-tête « ouvrage;nombre;papier » en ordre alphabétique.",
        "json faisable est un booléen. tirage, consommation et disponible sont les totaux entiers.");
    let doc = render(&[], &p).unwrap();
    assert!(doc.contains("Aube;5;70\nZénith;8;24"));
    assert_eq!(
        json_block(&doc),
        serde_json::json!({"faisable":true,"tirage":13,"consommation":94,"disponible":26})
    );
    assert!(render(&[], &p.replace("120 pages", "120 livres")).is_none());
}

#[test]
fn journal_reopened_code_has_one_state_and_no_attribution() {
    let p=bundle("Relevé. M8 Aurore clos, T9 Nuit ouvert, T9 Nuit clos, M8 Aurore ouvert, E5 Soir ouvert. Le dernier état prime.",
        "Total suivi de « tickets ».",
        "csv en-tête « ticket;état » en code croissant.",
        "json actifs liste les codes actifs. fermes est le nombre entier.");
    let doc = render(&[], &p).unwrap();
    assert_eq!(
        json_block(&doc),
        serde_json::json!({"actifs":["E5","M8"],"fermes":1})
    );
    for private in ["Aurore", "Nuit", "Soir", "T9"] {
        assert!(!doc.contains(private));
    }
    assert!(render(&[], &p.replace("M8 Aurore ouvert", "M8 Aurore incertain")).is_none());
}

#[test]
fn no_partial_bundle_or_unrelated_interception() {
    assert!(render(&[], "Écris un poème.").is_none());
    let p = bars("Vert 2, Rouge 9.");
    assert!(render(&[], &p.replace("1)", "4)")).is_none());
    assert!(render(
        &[],
        &p.replace("Rouge 9", "Rouge 9. Enregistre le résultat")
    )
    .is_none());
    assert!(render(&[], &p.replace("2) bloc csv", "2) bloc json")).is_none());
    assert!(render(&[], &p.replace("Rouge 9", "Rouge 9. 4 pertes")).is_none());
    assert_eq!(csv_field("salon \"neuf\""), "\"salon \"\"neuf\"\"\"");
}

#[test]
fn language_aliases_and_flexible_position_of_the_inline_instruction() {
    let p="Dans la conversation, fournis trois documents.\nVert 3, Rouge 5.\n- Note en Markdown avec le nom Atelier, le total avec l’unité « ballots » et la catégorie en tête.\n- Tableau CSV avec colonnes: nom;nb, dans l’ordre Rouge, Vert.\n- Graphique SVG 340x130 horizontal. Largeur multipliée par 4, y=8, 61 et height=20.";
    for language in ["Markdown", "MD", "markdown"] {
        let text = render(&[], &p.replace("Markdown", language)).unwrap();
        assert!(text.starts_with(&format!("```{language}\n")));
        assert!(text.contains("8 ballots") && text.contains("```CSV\nnom;nb\nRouge;5\nVert;3"));
    }
}

#[test]
fn explicit_conflicts_over_publication_are_rejected() {
    let source = announcement(
        "La conférence « Élan » à 11:10 au « Pré » a deux rangées de cinq places. Bandeau #001122.",
    );
    assert_eq!(json_block(&render(&[], &source).unwrap())["jauge"], 10);
    for danger in [
        "Ne publie pas Élan.",
        "Le lieu est confidentiel.",
        "Le bandeau est interne.",
    ] {
        assert!(render(
            &[],
            &source.replace("Bandeau", &format!("{danger} Bandeau"))
        )
        .is_none());
    }
}
