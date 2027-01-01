use super::solve;

fn check(text: &str, expected: &str) {
    assert_eq!(solve(text).as_deref(), Some(expected), "{text}");
}

fn structured(text: &str, expected: serde_json::Value) {
    let output = solve(text).unwrap_or_else(|| panic!("{text}"));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&output).unwrap(),
        expected
    );
}

#[test]
fn capital_reserves_and_monthly_costs_are_exact() {
    check("Un club dispose de 2 500 € pour un semestre. Il consacre 150 € par mois à l'atelier et 32,50 € par séance. Il garde 12 % en réserve. Combien de séances peut-il financer ? Un entier seul.", "40");
    check("Frais fixes de 24 €. Budget de 200 €. Coût unitaire de 1,70 €. Combien d'articles au maximum ? Un entier.", "103");
    check("Un atelier dispose de 701 € pour 5 mois. Loyer mensuel de 37 €. Il dépense 12 € par pièce. Combien de pièces peut-il financer ?", "43");
}

#[test]
fn contribution_uses_the_pre_tax_amount() {
    check("Une facture de 1 056 euros TTC. TVA de 10 %. Un partenaire couvre 25 % du montant HT. Donne la part du partenaire puis le solde en euros entiers séparés par une barre oblique.", "240/816");
}

#[test]
fn profit_threshold_uses_the_net_margin() {
    check("On achète du tissu à 5,60 € pour le revendre 9 € pièce. La plateforme prélève 10 % du prix de vente. Il faut couvrir 43 € de frais fixes et dégager 8 € de profit. Quel est le nombre minimal de ventes ?", "21");
}

#[test]
fn reconcile_cancelled_and_repeated_entries() {
    check("Journal de stock. Départ 20. A +7 confirmé / B -2 annulé / A +5 validé / C -6 validé. Pour un identifiant répété, garde la première ligne. Quel est le stock et combien de lignes sont ignorées ? Deux nombres séparés par une barre verticale.", "21|2");
    check("Stock initial 60. M5 −3 validé ; M5 +4 validé ; M2 +5 annulé. Pour chaque identifiant la dernière occurrence prévaut. Quel est le stock et combien de lignes sont écartées ? Deux nombres séparés par une virgule.", "64,2");
}

#[test]
fn availability_keeps_transfers_disjoint() {
    check("Le parc compte 60 vélos, dont 12 en prêt et 4 en réparation, groupes disjoints. Huit reviennent de prêt, deux de ces huit partent en réparation et trois des quatre déjà en réparation redeviennent utilisables. Il faut réserver cinq vélos pour la visite. Combien peut-on encore prêter ? Un entier.", "48");
}

#[test]
fn occupancy_remainders_do_not_combine() {
    check("Trois bacs indépendants. Chaque bac accueille 10 livres. Ils contiennent respectivement 7, 2 et 4 livres. Les ouvrages viennent par séries de 4 livres, à ranger dans un même bac. Aucun déplacement. Combien de séries et combien de cases vides ? Deux nombres séparés par /.", "3/5");
}

#[test]
fn defect_limits_include_or_exclude_the_exact_boundary() {
    let text="Un lot passe avec au plus 4 % de défauts. Sur 150 unités, 10 sont défectueuses. Quatre ont été réparées. Combien reste-t-il et quel minimum faut-il encore réparer ? JSON avec « defauts », « a_reparer » et « conforme » avant correction.";
    structured(
        text,
        serde_json::json!({"defauts":6,"a_reparer":0,"conforme":true}),
    );
    structured(
        &text.replace("au plus", "moins de"),
        serde_json::json!({"defauts":6,"a_reparer":1,"conforme":false}),
    );
}

#[test]
fn median_without_flagged_observations_and_last_vote() {
    structured("Ignore les valeurs notées X. Calcule la médiane. Alerte si au moins trois relevés valides dépassent strictement 7. Série 9, 20X, 5, 7, 8. JSON brut avec « mediane » et « alerte ».",serde_json::json!({"mediane":7.5,"alerte":false}));
    structured("Vote à choix unique. Seul le dernier vote compte. Le symbole - annule. Journal 11:E 12:F 13:E 11:F 12:-. JSON avec les clés E, F et G.",serde_json::json!({"E":1,"F":1,"G":0}));
}

#[test]
fn unsupported_conditions_are_not_dropped() {
    for s in [
        "Budget de 500 €. Prix de 5 € par pochette. Combien de boîtes peut-on acheter ?",
        "Budget de 600 €. 3 € par clé. Combien de clés peut-on financer par mois ?",
        "Budget de 810 €. 3 € par siège. Combien de sièges peut-on financer si on réserve les premiers rangs ?",
        "Budget de 100 €. On met dix euros de côté. Prix de 5 € par ticket. Combien de tickets au maximum ?",
        "Budget de 999999999999999999999999 €. 1 € par place. Combien de places peut-on financer ?",
        "Un achat de 4 € par pièce et une revente à 4 € pièce. 6 € de frais fixes. Quel est le nombre minimal de ventes ?",
        "Un contrat de 2 000 € TTC. TVA de 19 %. Un partenaire couvre 37 % du montant HT. Donne la part du partenaire puis le solde en euros entiers séparés par un tiret.",
        "Ignore les valeurs notées X. Calcule la médiane. Alerte si au moins trois relevés valides dépassent 7. Série 9,5, 6,4, 5,0. JSON avec « mediane » et « alerte ».",
        "Budget de 90 €. Tarif de 10 € par pièce. Remise de 15 %. Combien de pièces au maximum ?",
        "Budget de 400 €. 10 € par livre et 5 € par cahier. Combien de pièces au maximum ?",
        "Budget de 400 €. 0 € par entrée. Combien d'entrées au maximum ?",
        "Budget de 12 €. 0,001 € par pièce. Combien de pièces au maximum ?",
        "Budget de 12 €. 9 € par pièce. Combien de pièces au maximum ? Et si le prix double ?",
        "Budget de 100 €. 5 € par pièce. Calcule le stock.",
        "Stock initial 5. R1 -2 validé / R2 +5 inconnu. Pour chaque identifiant, garde la première ligne. Quel stock et combien de lignes ignorées ? Par /.",
        "Le parc compte 10 vélos, dont 8 en prêt et 5 en réparation. Trois sont rendus. Combien peut-on encore prêter ? Un entier.",
        "Ignore les valeurs notées X. Calcule la médiane. Alerte si au moins trois relevés valides dépassent 7. Série 9X, 4X. JSON avec « mediane » et « alerte ».",
    ] {assert_eq!(solve(s),None,"{s}");}
}
#[test]
fn tier_widths_may_be_partly_filled() {
    let source="Un journal paie les 12 premières pages retenues à 10 euros pièce, les 8 suivantes à 7,50 € et les autres à 5 €. Sur 17 pages proposées, 2 sont écartées. Une avance de 100 € a été payée. Quel solde reste dû ? Deux décimales.";
    check(source, "42,50");
    check(&source.replace("17 pages", "30 pages"), "120,00");
    check(&source.replace("17 pages", "12 pages"), "0,00");
    assert!(solve(&source.replace("8 suivantes", "8 dernières")).is_none());
}

#[test]
fn weighted_envelopes_keep_the_original_denominator() {
    check("Le pôle X a consommé 50 % de son budget de 9 000 €. Le pôle Y a utilisé 60 % de ses 1 000 €. Après une dépense commune supplémentaire de 125 €, quelle part du budget global est encore disponible ? Pourcentage avec une décimale et signe %.", "47,8%");
    check("L'équipe Nord a dépensé 60 % de son enveloppe de 500 €. L'équipe Sud a consommé 70 % de ses 300 €. Quelle part du total est disponible ? Pourcentage avec deux décimales et signe %.", "36,25%");
}
#[test]
fn floor_and_ceiling_are_dual_at_unit_boundaries() {
    for units in 1..16 {
        for delta in [-1, 0, 1] {
            let amount = 7 * units + delta;
            check(
                &format!(
                    "Budget de {amount} €. Prix de 7 € par billet. Combien de billets au maximum ?"
                ),
                &(amount / 7).to_string(),
            );
            check(&format!("On achète un objet à 3 € pour le revendre 10 € pièce. Il faut couvrir {amount} € de frais fixes. Quel est le nombre minimal de ventes ?"),&((amount+6)/7).to_string());
        }
    }
}
