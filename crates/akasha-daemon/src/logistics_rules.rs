//! Deterministic business rules for the local logistics closure workflow.
use std::collections::BTreeMap;

use anyhow::{ensure, Context, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Priority {
    Urgent,
    Standard,
}

#[derive(Deserialize)]
struct Order {
    #[serde(rename = "ref")]
    reference: String,
    commande: u64,
    prix_unitaire_eur: u64,
    priorite: Priority,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ReceiptStatus {
    Valide,
    Conteste,
}

#[derive(Deserialize)]
struct Receipt {
    #[serde(rename = "ref")]
    reference: String,
    quantite: u64,
    statut: ReceiptStatus,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum WaiverStatus {
    Autorisee,
    Refusee,
}

#[derive(Deserialize)]
struct Waiver {
    #[serde(rename = "ref")]
    reference: String,
    statut: WaiverStatus,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct LedgerLine {
    #[serde(rename = "ref")]
    reference: String,
    commande: u64,
    recu: u64,
    manque: u64,
    manque_eur: u64,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Ledger {
    lignes: Vec<LedgerLine>,
}

#[derive(Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Actions {
    derogations: Vec<String>,
    relances_urgentes: Vec<String>,
    relances_standard: Vec<String>,
}

#[derive(Serialize)]
struct Summary {
    nombre_commandes: usize,
    nombre_ecarts: usize,
    manque_unites: u64,
    manque_eur: u64,
    nombre_derogations: usize,
    nombre_relances_urgentes: usize,
}

pub(crate) struct Inputs {
    orders: BTreeMap<String, Order>,
    receipts: BTreeMap<String, u64>,
    waivers: BTreeMap<String, WaiverStatus>,
}

impl Inputs {
    pub(crate) fn parse(orders: &[String], receipts: &[String], waivers: &str) -> Result<Self> {
        let mut order_index = BTreeMap::new();
        for (index, csv) in orders.iter().enumerate() {
            let label = format!("commandes CSV {}", index + 1);
            for order in rows::<Order>(
                csv,
                &["ref", "commande", "prix_unitaire_eur", "priorite"],
                &label,
            )? {
                let key = order.reference.clone();
                ensure!(!key.is_empty(), "{label} : référence vide");
                ensure!(
                    order_index.insert(key.clone(), order).is_none(),
                    "{label} : commande dupliquée pour {key}"
                );
            }
        }
        ensure!(!order_index.is_empty(), "Aucune commande à rapprocher");

        let mut receipt_index = BTreeMap::new();
        for (index, csv) in receipts.iter().enumerate() {
            let label = format!("réceptions CSV {}", index + 1);
            for receipt in rows::<Receipt>(csv, &["ref", "quantite", "statut"], &label)? {
                let order = order_index.get(&receipt.reference).with_context(|| {
                    format!("{label} : commande inconnue {}", receipt.reference)
                })?;
                if receipt.statut == ReceiptStatus::Conteste {
                    continue;
                }
                let total = receipt_index
                    .entry(receipt.reference.clone())
                    .or_insert(0_u64);
                *total = total.checked_add(receipt.quantite).with_context(|| {
                    format!("{label} : cumul trop élevé pour {}", receipt.reference)
                })?;
                ensure!(
                    *total <= order.commande,
                    "{label} : quantité reçue supérieure à la commande {}",
                    receipt.reference
                );
            }
        }

        let mut waiver_index = BTreeMap::new();
        for waiver in rows::<Waiver>(waivers, &["ref", "statut"], "dérogations CSV")? {
            let key = waiver.reference;
            ensure!(
                order_index.contains_key(&key),
                "Dérogation pour une commande inconnue {key}"
            );
            ensure!(
                waiver_index.insert(key.clone(), waiver.statut).is_none(),
                "Dérogation dupliquée pour {key}"
            );
        }
        Ok(Self {
            orders: order_index,
            receipts: receipt_index,
            waivers: waiver_index,
        })
    }

    pub(crate) fn produce(&self, stage: usize, prior: &[Value]) -> Result<Value> {
        match (stage, prior) {
            (0, []) => Ok(serde_json::to_value(self.ledger()?)?),
            (1, [ledger]) => Ok(serde_json::to_value(
                self.actions(&self.checked_ledger(ledger)?),
            )?),
            (2, [ledger, actions]) => {
                let ledger = self.checked_ledger(ledger)?;
                let actions = self.checked_actions(actions, &ledger)?;
                Ok(serde_json::to_value(summarize(&ledger, &actions)?)?)
            }
            _ => anyhow::bail!("Étape logistique {stage} ou antécédents invalides"),
        }
    }

    pub(crate) fn validate(&self, stage: usize, candidate: &Value, prior: &[Value]) -> Result<()> {
        let expected = self.produce(stage, prior)?;
        ensure!(
            candidate == &expected,
            "Étape logistique {stage} : contenu incompatible avec les données et le contrat JSON"
        );
        Ok(())
    }

    fn ledger(&self) -> Result<Ledger> {
        let lignes = self
            .orders
            .iter()
            .map(|(reference, order)| {
                let recu = self.receipts.get(reference).copied().unwrap_or_default();
                let manque = order.commande.checked_sub(recu).with_context(|| {
                    format!("Quantité reçue supérieure à la commande {reference}")
                })?;
                let manque_eur = manque
                    .checked_mul(order.prix_unitaire_eur)
                    .with_context(|| format!("Montant de manque trop élevé pour {reference}"))?;
                Ok(LedgerLine {
                    reference: reference.clone(),
                    commande: order.commande,
                    recu,
                    manque,
                    manque_eur,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Ledger { lignes })
    }

    fn checked_ledger(&self, candidate: &Value) -> Result<Ledger> {
        let ledger: Ledger =
            serde_json::from_value(candidate.clone()).context("Rapprochement JSON invalide")?;
        ensure!(
            ledger == self.ledger()?,
            "Le rapprochement doit correspondre aux commandes et aux réceptions validées"
        );
        Ok(ledger)
    }

    fn actions(&self, ledger: &Ledger) -> Actions {
        let mut actions = Actions::default();
        for line in ledger.lignes.iter().filter(|line| line.manque > 0) {
            let reference = &line.reference;
            let category = if self.waivers.get(reference) == Some(&WaiverStatus::Autorisee) {
                &mut actions.derogations
            } else if self.orders[reference].priorite == Priority::Urgent {
                &mut actions.relances_urgentes
            } else {
                &mut actions.relances_standard
            };
            category.push(reference.clone());
        }
        actions
    }

    fn checked_actions(&self, candidate: &Value, ledger: &Ledger) -> Result<Actions> {
        let actions: Actions = serde_json::from_value(candidate.clone())
            .context("Classification des actions JSON invalide")?;
        ensure!(
            actions == self.actions(ledger),
            "La classification doit correspondre aux dérogations et priorités de chaque écart"
        );
        Ok(actions)
    }
}

fn rows<T: DeserializeOwned>(body: &str, headers: &[&str], label: &str) -> Result<Vec<T>> {
    let mut reader = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .from_reader(body.as_bytes());
    let actual = reader
        .headers()
        .with_context(|| format!("{label} : en-tête CSV"))?;
    ensure!(
        actual.len() == headers.len()
            && headers
                .iter()
                .all(|header| actual.iter().any(|field| field == *header)),
        "{label} : colonnes attendues {}",
        headers.join(", ")
    );
    reader
        .deserialize()
        .map(|record| record.with_context(|| format!("{label} : ligne CSV invalide")))
        .collect()
}

fn summarize(ledger: &Ledger, actions: &Actions) -> Result<Summary> {
    let mut manque_unites = 0_u64;
    let mut manque_eur = 0_u64;
    for row in &ledger.lignes {
        manque_unites = manque_unites
            .checked_add(row.manque)
            .context("Total d’unités trop élevé")?;
        manque_eur = manque_eur
            .checked_add(row.manque_eur)
            .context("Total en euros trop élevé")?;
    }
    Ok(Summary {
        nombre_commandes: ledger.lignes.len(),
        nombre_ecarts: ledger.lignes.iter().filter(|row| row.manque > 0).count(),
        manque_unites,
        manque_eur,
        nombre_derogations: actions.derogations.len(),
        nombre_relances_urgentes: actions.relances_urgentes.len(),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ORDERS: &str = "ref,commande,prix_unitaire_eur,priorite\nB,4,50,urgent\nA,5,12,urgent\n";
    const RECEIPTS: &str = "ref,quantite,statut\nA,2,valide\nA,1,valide\nA,99,conteste\n";
    const WAIVERS: &str = "ref,statut\nA,autorisee\nB,refusee\n";

    fn inputs() -> Inputs {
        Inputs::parse(&[ORDERS.into()], &[RECEIPTS.into()], WAIVERS).unwrap()
    }

    #[test]
    fn totals_and_classification_follow_validated_csv_data() {
        let inputs = inputs();
        let ledger = inputs.produce(0, &[]).unwrap();
        assert_eq!(
            ledger,
            json!({"lignes":[
                {"ref":"A","commande":5,"recu":3,"manque":2,"manque_eur":24},
                {"ref":"B","commande":4,"recu":0,"manque":4,"manque_eur":200}
            ]})
        );
        let actions = inputs.produce(1, std::slice::from_ref(&ledger)).unwrap();
        assert_eq!(
            actions,
            json!({"derogations":["A"],"relances_urgentes":["B"],"relances_standard":[]})
        );
        assert_eq!(
            inputs.produce(2, &[ledger, actions]).unwrap(),
            json!({"nombre_commandes":2,"nombre_ecarts":2,"manque_unites":6,"manque_eur":224,
                   "nombre_derogations":1,"nombre_relances_urgentes":1})
        );
    }

    #[test]
    fn corrupt_intermediate_results_block_dependent_stages() {
        let inputs = inputs();
        let ledger = inputs.produce(0, &[]).unwrap();
        let mut corrupt = ledger.clone();
        corrupt["lignes"][0]["recu"] = json!(4);
        assert!(inputs.validate(0, &corrupt, &[]).is_err());
        assert!(inputs.produce(1, &[corrupt]).is_err());

        let mut actions = inputs.produce(1, std::slice::from_ref(&ledger)).unwrap();
        actions["relances_urgentes"] = json!(["A", "B"]);
        assert!(inputs
            .validate(1, &actions, std::slice::from_ref(&ledger))
            .is_err());
        assert!(inputs.produce(2, &[ledger, actions]).is_err());
    }

    #[test]
    fn unsafe_or_malformed_source_rows_are_rejected() {
        assert!(Inputs::parse(&[ORDERS.into(), ORDERS.into()], &[], WAIVERS).is_err());
        assert!(Inputs::parse(
            &[ORDERS.into()],
            &["ref,quantite,statut\nA,6,valide\n".into()],
            WAIVERS,
        )
        .is_err());
        assert!(Inputs::parse(
            &["ref,commande,prix_unitaire_eur,priorite\nA,5,-12,urgent\n".into()],
            &[],
            "ref,statut\n",
        )
        .is_err());
    }
}
