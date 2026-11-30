//! portier, s'il est installé : pour chaque nom d'hôte, ce qu'il en dit. lookout ne fait que lui poser la
//! question, par son API locale (un socket Unix) ; les ordres ne passent pas par ici.

use crate::http::{self, Vers};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

/// Ce que portier dit d'un nom d'hôte (`POST /lire`, voir le README de portier, « L'API locale »).
#[derive(Deserialize, Clone, Debug, Default)]
pub struct Hote {
    pub hote: String,
    /// portier a déjà vu passer une requête pour ce nom.
    pub connue: bool,
    /// La valeur effective, y compris pour un nom jamais vu.
    pub protegee: bool,
    /// C'est le portail de portier lui-même.
    #[serde(default)]
    pub portail: bool,
    /// Les comptes qui ont accès.
    #[serde(default)]
    pub membres: Vec<serde_json::Value>,
    /// Les liens d'invitation qui n'ont pas encore servi.
    #[serde(default)]
    pub invitations: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct Reponse {
    apps: Vec<Hote>,
}

pub async fn lire(socket: &Path, hotes: &[String]) -> Result<HashMap<String, Hote>, String> {
    if hotes.is_empty() {
        return Ok(HashMap::new());
    }
    let corps = serde_json::to_vec(&serde_json::json!({ "hotes": hotes })).unwrap();
    let entetes = [("content-type", "application/json".to_string())];
    let q = http::requete(Vers::Unix(socket), "POST", "/lire", &entetes, Some(corps), Duration::from_secs(3)).await.map_err(|e| format!("portier : {e}"))?;
    if q.code != 200 {
        return Err(format!("portier : /lire répond {}", q.code));
    }
    let r = serde_json::from_slice::<Reponse>(&q.corps).map_err(|e| format!("portier : réponse inattendue : {e}"))?;
    Ok(r.apps.into_iter().map(|a| (a.hote.clone(), a)).collect())
}
