//! portier, s'il est installé : pour chaque nom d'hôte, ce qu'il en dit. lookout ne fait que lui poser la
//! question, par son API locale (un socket Unix) ; les ordres ne passent pas par ici.

use crate::http::{self, Vers};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

#[derive(Deserialize, Clone, Debug, Default)]
pub struct Hote {
    /// portier a déjà vu passer une requête pour ce nom.
    pub connue: bool,
    /// La valeur effective, y compris pour un nom jamais vu.
    pub protegee: bool,
    /// C'est le portail de portier lui-même.
    #[serde(default)]
    pub portail: bool,
    #[serde(default)]
    pub invites: Vec<serde_json::Value>,
    #[serde(default)]
    pub invitations: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct Reponse {
    hotes: HashMap<String, Hote>,
}

pub async fn lire(socket: &Path, hotes: &[String]) -> Result<HashMap<String, Hote>, String> {
    if hotes.is_empty() {
        return Ok(HashMap::new());
    }
    let corps = serde_json::to_vec(&serde_json::json!({ "hotes": hotes })).unwrap();
    let entetes = [("content-type", "application/json".to_string())];
    let q = http::requete(Vers::Unix(socket), "POST", "/hotes", &entetes, Some(corps), Duration::from_secs(3)).await.map_err(|e| format!("portier : {e}"))?;
    if q.code != 200 {
        return Err(format!("portier : /hotes répond {}", q.code));
    }
    Ok(serde_json::from_slice::<Reponse>(&q.corps).map_err(|e| format!("portier : réponse inattendue : {e}"))?.hotes)
}
