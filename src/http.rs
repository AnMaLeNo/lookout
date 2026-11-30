//! Un petit client HTTP/1.1, sur TCP (l'API locale de Traefik) ou sur un socket Unix (portier).

use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use std::path::Path;
use std::time::Duration;

pub struct Reponse {
    pub code: u16,
    pub corps: Vec<u8>,
}

pub enum Vers<'a> {
    Tcp(&'a str),
    Unix(&'a Path),
}

/// Une requête, sans suivre de redirection. `entetes` : des paires (nom, valeur).
pub async fn requete(vers: Vers<'_>, methode: &str, chemin: &str, entetes: &[(&str, String)], corps: Option<Vec<u8>>, delai: Duration) -> Result<Reponse, String> {
    let travail = async {
        let mut q = hyper::Request::builder().method(methode).uri(chemin).header("host", "localhost").header("connection", "close");
        for (nom, valeur) in entetes {
            q = q.header(*nom, valeur);
        }
        let q = q.body(Full::new(Bytes::from(corps.unwrap_or_default()))).map_err(|e| e.to_string())?;
        let reponse = match vers {
            Vers::Tcp(adresse) => {
                let flux = tokio::net::TcpStream::connect(adresse).await.map_err(|e| format!("{adresse} : {e}"))?;
                let (mut envoi, connexion) = hyper::client::conn::http1::handshake(TokioIo::new(flux)).await.map_err(|e| e.to_string())?;
                tokio::spawn(connexion);
                envoi.send_request(q).await.map_err(|e| e.to_string())?
            }
            Vers::Unix(chemin) => {
                let flux = tokio::net::UnixStream::connect(chemin).await.map_err(|e| format!("{} : {e}", chemin.display()))?;
                let (mut envoi, connexion) = hyper::client::conn::http1::handshake(TokioIo::new(flux)).await.map_err(|e| e.to_string())?;
                tokio::spawn(connexion);
                envoi.send_request(q).await.map_err(|e| e.to_string())?
            }
        };
        let code = reponse.status().as_u16();
        let corps = reponse.into_body().collect().await.map_err(|e| e.to_string())?.to_bytes().to_vec();
        Ok(Reponse { code, corps })
    };
    tokio::time::timeout(delai, travail).await.map_err(|_| format!("pas de réponse en {} s", delai.as_secs()))?
}

/// `http://127.0.0.1:8099` ou `http://127.0.0.1:8099/base` -> (`127.0.0.1:8099`, `/base`).
pub fn decouper(adresse: &str) -> Result<(String, String), String> {
    let reste = adresse.strip_prefix("http://").ok_or_else(|| format!("{adresse} : une adresse locale en http:// est attendue"))?;
    let (hote, base) = match reste.split_once('/') {
        Some((h, b)) => (h, format!("/{}", b.trim_end_matches('/'))),
        None => (reste, String::new()),
    };
    let hote = if hote.contains(':') { hote.to_string() } else { format!("{hote}:80") };
    Ok((hote, if base == "/" { String::new() } else { base }))
}

#[cfg(test)]
mod tests {
    use super::decouper;

    #[test]
    fn adresses() {
        assert_eq!(decouper("http://127.0.0.1:8099").unwrap(), ("127.0.0.1:8099".into(), "".into()));
        assert_eq!(decouper("http://127.0.0.1:8099/").unwrap(), ("127.0.0.1:8099".into(), "".into()));
        assert_eq!(decouper("http://traefik/x/").unwrap(), ("traefik:80".into(), "/x".into()));
        assert!(decouper("https://exemple.com").is_err());
    }
}
