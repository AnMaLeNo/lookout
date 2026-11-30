//! Les ports TCP en écoute sur la machine, et le groupe de processus qui tient chacun (`ss -ltn --cgroup`,
//! lisible sans privilège).

use crate::outils;
use std::path::Path;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ecoute {
    pub ip: String,
    pub port: u16,
    /// Le chemin du groupe de processus (`/system.slice/traefik.service`).
    pub groupe: Option<String>,
}

impl Ecoute {
    pub fn adresse(&self) -> String {
        if self.ip.contains(':') { format!("[{}]:{}", self.ip, self.port) } else { format!("{}:{}", self.ip, self.port) }
    }

    /// Le dernier élément du groupe : le nom de l'unité (`traefik.service`, `docker-<id>.scope`).
    pub fn feuille(&self) -> Option<&str> {
        self.groupe.as_deref().and_then(|g| g.rsplit('/').next()).filter(|f| !f.is_empty())
    }
}

pub fn analyser(sortie: &str) -> Vec<Ecoute> {
    let mut ecoutes = Vec::new();
    for ligne in sortie.lines() {
        let champs: Vec<&str> = ligne.split_whitespace().collect();
        // État, files d'attente (2), adresse locale, adresse distante, puis des attributs.
        let Some((ip, port)) = champs.get(3).and_then(|a| outils::adresse(a)) else { continue };
        let groupe = champs.iter().find_map(|c| c.strip_prefix("cgroup:")).filter(|g| !g.is_empty() && *g != "unreachable").map(str::to_string);
        let e = Ecoute { ip, port, groupe };
        if !ecoutes.contains(&e) {
            ecoutes.push(e);
        }
    }
    ecoutes
}

pub async fn lire(bac: &str) -> Result<Vec<Ecoute>, String> {
    let s = outils::lancer(bac, Path::new("ss"), &["-ltnH", "--cgroup"], &[], Duration::from_secs(5)).await;
    if !s.ok() {
        return Err(format!("ss : {}", if s.stderr.is_empty() { "échec".to_string() } else { s.stderr }));
    }
    Ok(analyser(&s.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lit_ss() {
        let sortie = "\
LISTEN 0      4096           127.0.0.1:3142       0.0.0.0:*    cgroup:/user.slice/user-1000.slice/user@1000.service/app.slice/offer42.service
LISTEN 0      4096        100.70.22.49:443        0.0.0.0:*    cgroup:/system.slice/traefik.service
LISTEN 0      4096             0.0.0.0:22         0.0.0.0:*    cgroup:/system.slice/ssh.socket
LISTEN 0      4096                [::]:22            [::]:*    cgroup:/system.slice/ssh.socket
LISTEN 0      4096   100.70.22.49%tailscale0:40333 0.0.0.0:*
";
        let e = analyser(sortie);
        assert_eq!(e.len(), 5);
        assert_eq!(e[0].adresse(), "127.0.0.1:3142");
        assert_eq!(e[0].feuille(), Some("offer42.service"));
        assert_eq!(e[2].feuille(), Some("ssh.socket"));
        assert_eq!(e[3].adresse(), "[::]:22");
        assert_eq!(e[4].ip, "100.70.22.49");
        assert_eq!(e[4].groupe, None);
    }
}
