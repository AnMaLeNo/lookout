//! L'API : un socket Unix, en lecture seule. Le droit d'y accéder est le droit sur le fichier.
//!
//!   GET /        le rapport, lu au moment de la demande
//!   GET /sante   « ok »

use crate::modele::Rapport;
use crate::observer;
use crate::reglages::Reglages;
use axum::{Json, Router, extract::State, routing::get};
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

/// Deux demandes rapprochées (deux onglets, un outil qui interroge en boucle) partagent la même lecture.
const FRAICHEUR: Duration = Duration::from_secs(2);

struct Appli {
    reglages: Reglages,
    dernier: Mutex<Option<(Instant, Arc<Rapport>)>>,
}

async fn rapport(State(appli): State<Arc<Appli>>) -> Json<Rapport> {
    // Le verrou est tenu pendant la lecture : une demande qui arrive entre-temps attend et reçoit le même rapport.
    let mut dernier = appli.dernier.lock().await;
    if let Some((quand, r)) = dernier.as_ref()
        && quand.elapsed() < FRAICHEUR
    {
        return Json(Rapport::clone(r));
    }
    let r = Arc::new(observer::observer(&appli.reglages).await);
    *dernier = Some((Instant::now(), r.clone()));
    Json(Rapport::clone(&r))
}

pub async fn servir(reglages: Reglages) -> Result<(), String> {
    let socket = reglages.socket.clone();
    if socket.exists() {
        // Un socket laissé par un lookout arrêté : s'il répond encore, on ne prend pas sa place.
        if tokio::net::UnixStream::connect(&socket).await.is_ok() {
            return Err(format!("{} : un lookout répond déjà sur ce socket", socket.display()));
        }
        std::fs::remove_file(&socket).map_err(|e| format!("{} : {e}", socket.display()))?;
    }
    let ecoute = tokio::net::UnixListener::bind(&socket).map_err(|e| format!("{} : {e}", socket.display()))?;
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o660)).map_err(|e| format!("{} : {e}", socket.display()))?;
    let appli = Arc::new(Appli { reglages, dernier: Mutex::new(None) });
    let routes = Router::new().route("/", get(rapport)).route("/sante", get(|| async { "ok\n" })).with_state(appli);
    eprintln!("lookout : à l'écoute sur {}", socket.display());
    let arret = async {
        let mut fin = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal");
        tokio::select! { _ = fin.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
    };
    let resultat = axum::serve(ecoute, routes).with_graceful_shutdown(arret).await.map_err(|e| e.to_string());
    let _ = std::fs::remove_file(&socket);
    resultat
}
