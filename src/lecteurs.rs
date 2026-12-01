//! Les lecteurs : lookout les trouve dans la bibliothèque, les lance et vérifie que leur réponse tient le
//! contrat (voir CONTRAT.md). Une réponse hors contrat vaut « illisible », jamais « rien ».
//!
//! Un lecteur tourne avec les droits du compte de lookout, sans enfermement : c'est du code de confiance, qui
//! n'entre dans la bibliothèque que par le dépôt.

use crate::modele::{EtatLecteur, ReponseLecteur, Unite};
use crate::outils;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Le délai du contrat.
pub const DELAI: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
pub struct Lecteur {
    pub mode: String,
    pub executable: PathBuf,
}

/// Les lecteurs de la bibliothèque : un dossier par mode, avec un exécutable `lecteur`.
pub fn trouver(bibliotheque: &Path) -> Vec<Lecteur> {
    let mut lecteurs: Vec<Lecteur> = std::fs::read_dir(bibliotheque)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let mode = e.file_name().to_str()?.to_string();
            let executable = e.path().join("lecteur");
            (!mode.starts_with('.') && executable.is_file()).then_some(Lecteur { mode, executable })
        })
        .collect();
    lecteurs.sort_by(|a, b| a.mode.cmp(&b.mode));
    lecteurs
}

/// Vérifie qu'une sortie tient le contrat. Rend la réponse, ou ce qui ne va pas.
pub fn verifier(sortie: &str) -> Result<ReponseLecteur, String> {
    let r: ReponseLecteur = serde_json::from_str(sortie).map_err(|e| format!("réponse hors contrat : {e}"))?;
    let mut ids = HashSet::new();
    for u in &r.unites {
        if u.id.trim().is_empty() {
            return Err("réponse hors contrat : une unité sans id".into());
        }
        if !ids.insert(&u.id) {
            return Err(format!("réponse hors contrat : l'id « {} » est rendu deux fois", u.id));
        }
        for e in &u.ecoutes {
            if outils::adresse(&e.adresse).is_none() {
                return Err(format!("réponse hors contrat : « {} » ({}) n'est pas une adresse ip:port", e.adresse, u.id));
            }
        }
        if let Some(c) = u.chemins.iter().find(|c| !c.starts_with('/')) {
            return Err(format!("réponse hors contrat : « {c} » ({}) n'est pas un chemin absolu", u.id));
        }
        if let Some(d) = &u.depuis
            && outils::lire_date(d).is_none()
        {
            return Err(format!("réponse hors contrat : « {d} » ({}) n'est pas une date RFC 3339", u.id));
        }
    }
    Ok(r)
}

pub struct Lecture {
    pub etat: EtatLecteur,
    pub moteurs: Vec<String>,
    pub unites: Vec<Unite>,
}

/// `lecteur present` : `Ok(true)` si le mode existe ici, `Ok(false)` sinon, `Err` si le lecteur n'a pas su le dire.
pub async fn present(l: &Lecteur) -> Result<bool, String> {
    let s = outils::lancer(&l.executable, &["present"], &[], DELAI).await;
    match s.code {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        Some(c) => Err(format!("`present` rend le code {c}{}", if s.stderr.is_empty() { String::new() } else { format!(" : {}", s.stderr) })),
        None => Err(s.stderr),
    }
}

/// `lecteur unites`, vérifié.
pub async fn unites(l: &Lecteur) -> (Result<ReponseLecteur, String>, Duration) {
    let s = outils::lancer(&l.executable, &["unites"], &[], DELAI).await;
    let r = match s.code {
        Some(0) => verifier(&s.stdout),
        Some(c) => Err(format!("`unites` rend le code {c}{}", if s.stderr.is_empty() { String::new() } else { format!(" : {}", s.stderr) })),
        None => Err(s.stderr.clone()),
    };
    (r, s.duree)
}

pub async fn lire(l: &Lecteur) -> Lecture {
    let mut etat = EtatLecteur { mode: l.mode.clone(), present: false, lu: false, message: None, unites: 0, duree_ms: 0 };
    match present(l).await {
        Ok(false) => {
            etat.lu = true;
            return Lecture { etat, moteurs: Vec::new(), unites: Vec::new() };
        }
        Err(message) => {
            etat.message = Some(message);
            return Lecture { etat, moteurs: Vec::new(), unites: Vec::new() };
        }
        Ok(true) => etat.present = true,
    }
    let (reponse, duree) = unites(l).await;
    etat.duree_ms = duree.as_millis() as u64;
    match reponse {
        Ok(r) => {
            etat.lu = true;
            etat.unites = r.unites.len();
            let unites = r.unites.into_iter().map(|lue| Unite { mode: l.mode.clone(), lue }).collect();
            Lecture { etat, moteurs: r.moteurs, unites }
        }
        Err(message) => {
            etat.message = Some(message);
            Lecture { etat, moteurs: Vec::new(), unites: Vec::new() }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::verifier;

    const BONNE: &str = r#"{"moteurs": [], "unites": [{"id": "a.service", "etat": "en-marche", "sante": null, "depuis": "2026-11-29T22:14:12+01:00",
        "ecoutes": [{"adresse": "127.0.0.1:3142", "source": "observee"}], "chemins": ["/home/agent/prod/a"], "revision": null, "version": null, "detail": null}]}"#;

    #[test]
    fn contrat() {
        assert_eq!(verifier(BONNE).unwrap().unites.len(), 1);
        assert_eq!(verifier(r#"{"moteurs": ["docker.service"], "unites": []}"#).unwrap().moteurs, ["docker.service"]);
        // Un champ en trop, un champ en moins, un état inconnu : hors contrat.
        assert!(verifier(&BONNE.replace(r#""detail": null"#, r#""detail": null, "bonus": 1"#)).is_err());
        assert!(verifier(&BONNE.replace(r#", "detail": null"#, "")).is_err());
        assert!(verifier(&BONNE.replace("en-marche", "running")).is_err());
        assert!(verifier(&BONNE.replace("127.0.0.1:3142", "3142")).is_err());
        assert!(verifier(&BONNE.replace("/home/agent/prod/a", "prod/a")).is_err());
        assert!(verifier(&BONNE.replace("2026-11-29T22:14:12+01:00", "hier")).is_err());
        assert!(verifier(r#"{"unites": []}"#).is_err());
        assert!(verifier("").is_err());
        let double = BONNE.replace("]}", r#", {"id": "a.service", "etat": "arretee", "sante": null, "depuis": null, "ecoutes": [], "chemins": [], "revision": null, "version": null, "detail": null}]}"#);
        assert!(verifier(&double).unwrap_err().contains("deux fois"));
    }
}
