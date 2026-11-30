//! Lancer une commande dans le bac à sable, avec un délai ; les adresses `ip:port` ; les dates.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;

pub struct Sortie {
    /// `None` : le délai est passé, ou la commande n'a pas pu être lancée.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub duree: Duration,
}

impl Sortie {
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }
}

/// Ce qu'une commande peut écrire sur sa sortie avant d'être coupée.
const TAILLE_MAX: u64 = 8 * 1024 * 1024;

/// Lance une commande dans le bac à sable. `bac` vaut `exige` ou `sans` (réglage de la machine).
pub async fn lancer(bac: &str, commande: &Path, arguments: &[&str], env: &[(&str, &str)], delai: Duration) -> Sortie {
    let debut = std::time::Instant::now();
    let echec = |message: String| Sortie { code: None, stdout: String::new(), stderr: message, duree: debut.elapsed() };
    let temporaire = match tempfile::Builder::new().prefix("lookout-").tempdir() {
        Ok(t) => t,
        Err(e) => return echec(format!("dossier temporaire : {e}")),
    };
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => return echec(format!("lookout introuvable : {e}")),
    };
    let mut c = tokio::process::Command::new(exe);
    c.arg("bac").arg(temporaire.path()).arg("--").arg(commande).args(arguments);
    c.env("LOOKOUT_BAC", bac).env("TMPDIR", temporaire.path()).env("LC_ALL", "C").env("GIT_OPTIONAL_LOCKS", "0");
    for (nom, valeur) in env {
        c.env(nom, valeur);
    }
    // Un groupe de processus à elle : passé le délai, on arrête la commande et tout ce qu'elle a lancé.
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).process_group(0);
    let mut enfant = match c.spawn() {
        Ok(e) => e,
        Err(e) => return echec(format!("{} : {e}", commande.display())),
    };
    let groupe = enfant.id().map(|p| p as i32);
    let (mut so, mut se) = (enfant.stdout.take().unwrap(), enfant.stderr.take().unwrap());
    let lecture = async {
        let (mut a, mut b) = (Vec::new(), Vec::new());
        let (mut sortie, mut erreurs) = ((&mut so).take(TAILLE_MAX), (&mut se).take(64 * 1024));
        let _ = tokio::join!(sortie.read_to_end(&mut a), erreurs.read_to_end(&mut b));
        let etat = enfant.wait().await;
        (etat, a, b)
    };
    match tokio::time::timeout(delai, lecture).await {
        Ok((etat, a, b)) => Sortie {
            code: etat.ok().and_then(|e| e.code()),
            stdout: String::from_utf8_lossy(&a).into_owned(),
            stderr: String::from_utf8_lossy(&b).trim().to_string(),
            duree: debut.elapsed(),
        },
        Err(_) => {
            if let Some(g) = groupe.filter(|g| *g > 1) {
                // SAFETY: kill avec un identifiant de groupe négatif n'atteint que le groupe créé pour cette commande.
                unsafe { libc::kill(-g, libc::SIGKILL) };
            }
            echec(format!("pas de réponse en {} s", delai.as_secs()))
        }
    }
}

// --- Adresses ----------------------------------------------------------------------------------

/// `127.0.0.1:3142`, `[::1]:631`, `*:80`, `100.70.22.49%tailscale0:443` -> (ip sans crochets ni interface, port).
pub fn adresse(texte: &str) -> Option<(String, u16)> {
    let (hote, port) = texte.rsplit_once(':')?;
    let port: u16 = port.parse().ok()?;
    let hote = hote.split('%').next().unwrap_or(hote);
    let hote = hote.trim_start_matches('[').trim_end_matches(']');
    let hote = hote.split('%').next().unwrap_or(hote);
    if hote.is_empty() {
        return None;
    }
    Some((hote.to_string(), port))
}

pub fn joker(ip: &str) -> bool {
    matches!(ip, "*" | "0.0.0.0" | "::")
}

pub fn boucle_locale(ip: &str) -> bool {
    ip.starts_with("127.") || ip == "::1" || ip == "localhost"
}

/// Une écoute répond-elle pour cette cible ? Même port, et même adresse ou écoute sur toutes les adresses.
pub fn repond_pour(ecoute: &str, cible: &str) -> bool {
    match (adresse(ecoute), adresse(cible)) {
        (Some((ip_e, port_e)), Some((ip_c, port_c))) => port_e == port_c && (ip_e == ip_c || joker(&ip_e) || (ip_c == "localhost" && boucle_locale(&ip_e))),
        _ => false,
    }
}

// --- Dates -------------------------------------------------------------------------------------

pub fn maintenant() -> String {
    chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

pub fn date_de(instant: std::time::SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(instant).to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

pub fn lire_date(texte: &str) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    chrono::DateTime::parse_from_rfc3339(texte).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adresses() {
        assert_eq!(adresse("127.0.0.1:3142"), Some(("127.0.0.1".into(), 3142)));
        assert_eq!(adresse("[::1]:631"), Some(("::1".into(), 631)));
        assert_eq!(adresse("[::]:22"), Some(("::".into(), 22)));
        assert_eq!(adresse("*:80"), Some(("*".into(), 80)));
        assert_eq!(adresse("100.70.22.49%tailscale0:40333"), Some(("100.70.22.49".into(), 40333)));
        assert_eq!(adresse("[fd7a:115c::1632]%tailscale0:36027"), Some(("fd7a:115c::1632".into(), 36027)));
        assert_eq!(adresse("rien"), None);
        assert_eq!(adresse(":80"), None);
    }

    #[test]
    fn qui_repond() {
        assert!(repond_pour("127.0.0.1:3142", "127.0.0.1:3142"));
        assert!(repond_pour("0.0.0.0:8080", "172.18.0.7:8080"));
        assert!(repond_pour("*:8080", "127.0.0.1:8080"));
        assert!(!repond_pour("127.0.0.1:3142", "127.0.0.1:3143"));
        assert!(!repond_pour("127.0.0.1:3142", "100.70.22.49:3142"));
        assert!(repond_pour("127.0.0.1:3142", "localhost:3142"));
    }
}
