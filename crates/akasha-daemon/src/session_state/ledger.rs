//! Small, replayable ledgers for explicitly structured French requests.
//! No assistant output, quoted instructions or durable per-user storage.
use regex::Regex;
use std::sync::OnceLock;

// Keep compilation behind OnceLock, including for patterns used in replay loops.
fn compile(pattern: &'static str) -> Regex {
    Regex::new(pattern).expect("constant ledger pattern")
}

macro_rules! rx {
    ($re:literal) => {{
        static RE: OnceLock<Regex> = OnceLock::new();
        RE.get_or_init(|| compile($re))
    }};
}
#[path = "ledger/measurements.rs"]
mod measurements;
#[path = "ledger/rental.rs"]
mod rental;
#[path = "ledger/series.rs"]
mod series;

fn amount(s: &str) -> Option<i32> {
    "zéro un deux trois quatre cinq six sept huit neuf dix onze douze treize quatorze quinze seize"
        .split_whitespace()
        .position(|v| v == s)
        .map(|v| v as i32)
        .or_else(|| s.parse::<i32>().ok().filter(|n| (0..=99999).contains(n)))
}
fn clock(s: &str) -> Option<i32> {
    let (a, b) = s.split_once(':')?;
    let b = amount(b)?;
    (b < 60).then_some(amount(a)? * 60 + b)
}
fn display(t: i32) -> String {
    format!("{:02}:{:02}", t / 60, t % 60)
}
fn any(s: &str, words: &[&str]) -> bool {
    words.iter().any(|w| s.contains(w))
}
fn exploratory(s: &str) -> bool {
    any(
        s,
        &[
            "simulation",
            "sans la retenir",
            "sans le retenir",
            "essai théorique",
            "imagine que",
            "n'est pas adopt",
            "n'est pas reten",
            "hypothèse",
            "si on gardait",
            "ne modifie aucune",
            "sans engagement",
            "si jamais",
            "à titre d'essai",
            "projet non validé",
            "proposition rejetée",
            "sans effet sur",
            "ébauche rejetée",
            "sans approbation",
        ],
    )
}
fn clean(s: &str) -> String {
    rx!(r#"«[^»]*»|"[^"]*"|“[^”]*”|(?s:\x60\x60\x60.*?\x60\x60\x60)"#)
        .replace_all(s, " ")
        .replace('’', "'")
}
pub(crate) fn resolve(history: &[&str], request: &str) -> Option<String> {
    if history.len() > 128
        || request.len() > 4096
        || history.iter().map(|s| s.len()).sum::<usize>() > 100_000
    {
        return None;
    }
    let request = clean(request);
    let q = request.to_lowercase();
    if any(
        &q,
        &[
            "explique",
            "justifie",
            "détaille",
            "markdown",
            "en anglais",
            "raisonnement",
            "tradu",
            "json",
            "rédige",
            "tableau",
            "pourquoi",
            "en toutes lettres",
            "au format xml",
            "en csv",
            "en yaml",
            "ordre inverse",
            "ordre décroissant",
        ],
    ) {
        return None;
    }
    if let Some(value) = rental::answer(history, &q) {
        return Some(value);
    }
    let tracks = any(
        &q,
        &[
            "montage",
            "monte ",
            "épisode",
            "piste",
            "morceau",
            "générique",
            "habill",
            "crédit",
            "version",
            "plafond",
            "durée",
            "sonore",
            "signature",
            "cote",
            "diffusion",
            "parution",
            "calendrier",
            "voix",
            "codec",
            "conservation",
        ],
    );
    let samples = any(
        &q,
        &[
            "relevé",
            "flacon",
            "poste",
            "sonde",
            "capteur",
            "prélèvement",
            "échantillon",
        ],
    );
    if !tracks && !samples {
        return None;
    }
    let mut turns: Vec<_> = history
        .iter()
        .map(|t| clean(t))
        .filter(|t| !exploratory(&t.to_lowercase()))
        .collect();
    turns.push(request);
    if samples {
        if let Some(result) = measurements::answer(&turns, &q) {
            return Some(result);
        }
    }
    tracks.then(|| series::answer(&turns, &q))?
}

#[cfg(test)]
mod replay_tests {
    use super::*;
    #[test]
    fn coverage_of_long_history_and_timed_projections() {
        let mut h=vec![
          "Les quatre morceaux se nomment Sauge, Pollen, Acacia et Aster. La copie de conservation sera un AIFF stéréo à 44 kHz, la copie d'écoute un OGG mono.",
          "Sauge dure 04:10, Pollen 02:50, Acacia 04:45 et Aster 03:20.",
          "À chacun, on ajoute 4 secondes de générique et 3 secondes de crédits.",
          "Un morceau tous les trois jours, le plus court le 7 mars, le plus long le 16 mars.",
          "Les morceaux sont en V7. Chaque changement donne une autre version.",
          "Aster remplace une lecture de 10 secondes par une autre de 13 secondes.",
        ];
        h.extend(["Simulation. Sauge retire 3 secondes."; 50]);
        assert_eq!(resolve(&h,"Par ordre de parution, écris le titre, la version et la durée habillée en secondes avec des barres obliques, puis le total. Sépare les morceaux par |.").as_deref(),Some("Pollen/V7/177|Aster/V8/210|Sauge/V7/257|Acacia/V7/292|936"));
        assert_eq!(resolve(&h,"Copie d'écoute de la collection. Elle sera en OPUS mono. Donne le format de conservation, la fréquence en kHz et le codec d'écoute. Sépare par /.").as_deref(),Some("AIFF/44/OPUS"));
        assert_eq!(
            resolve(&h, "Explique la durée cumulée de ces morceaux en MM:SS."),
            None
        );
    }
    #[test]
    fn movements_and_corrections() {
        let h=[
           "Le poste Plaine est confié à Lucas avec la sonde 88 et le poste Plateau à Célia avec la sonde 37. Un relevé toutes les 20 minutes de 10:00 à 11:00, bornes incluses.",
           "Les postes Plaine et Plateau échangent leurs sondes.",
           "Le poste Plateau effectue deux relevés supplémentaires.",
           "Le poste Plaine collecte chaque prélèvement dans un flacon de 105 mL.",
           "À Plateau, chaque prélèvement est de 95 mL.",
           "À Plateau, le premier flacon est inutilisable.",
        ];
        assert_eq!(resolve(&h,"Pour Plaine, Plateau dans cet ordre. Pour chaque poste, écris son nom, son numéro de sonde, son prénom, le nombre de flacons valides et le volume cumulé en mL. Sépare les champs par / et les postes par une barre verticale.").as_deref(),Some("Plaine/37/Lucas/4/420|Plateau/88/Célia/5/475"));
        assert_eq!(
            resolve(&h, "Combien de flacons valides au total ? Un entier.").as_deref(),
            Some("9")
        );
    }
}
