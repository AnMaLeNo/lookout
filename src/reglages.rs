//! Ce qui est réglé une fois par machine, et jamais par app.

use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Reglages {
    /// Le nom de la machine, tel qu'il s'affiche.
    pub machine: String,
    /// Les racines de production : tout ce qui est en production a son code sous l'une d'elles.
    pub racines: Vec<PathBuf>,
    /// Le socket Unix où lookout répond.
    pub socket: PathBuf,
    /// La bibliothèque des lecteurs. Par défaut : le dossier `lecteurs/` du dépôt d'où vient le binaire.
    pub lecteurs: Option<PathBuf>,
    /// `exige` (défaut) : un lecteur ne tourne que si le système de fichiers peut lui être fermé en écriture.
    /// `sans` : les lecteurs tournent sans bac à sable (à n'écrire qu'en connaissance de cause).
    #[serde(default = "exige")]
    pub bac_a_sable: String,
    /// Les groupes de processus du système, à ne pas prendre pour des apps (`ssh.socket`, `tailscaled.service`…).
    #[serde(default)]
    pub systeme: Vec<String>,
    pub traefik: Option<Traefik>,
    /// Ce que veut dire chaque point d'entrée de Traefik sur cette machine (`tailnet`, `public`…).
    #[serde(default)]
    pub points_entree: BTreeMap<String, String>,
    pub portier: Option<Portier>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Traefik {
    /// L'écoute locale de l'API de Traefik, par exemple `http://127.0.0.1:8099`.
    pub api: String,
    /// Un fichier `compte:mot de passe`, si l'écoute en demande un.
    pub mot_de_passe: Option<PathBuf>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Portier {
    /// Le socket Unix de l'API locale de portier.
    pub socket: PathBuf,
    /// Le motif du middleware portier chez Traefik.
    #[serde(default = "middleware_portier")]
    pub middleware: String,
}

fn exige() -> String {
    "exige".into()
}

fn middleware_portier() -> String {
    "portier@*".into()
}

impl Reglages {
    pub fn lire(fichier: &Path) -> Result<Reglages, String> {
        let texte = std::fs::read_to_string(fichier).map_err(|e| format!("{} : {e}", fichier.display()))?;
        let r: Reglages = toml::from_str(&texte).map_err(|e| format!("{} : {e}", fichier.display()))?;
        if !["exige", "sans"].contains(&r.bac_a_sable.as_str()) {
            return Err(format!("{} : bac_a_sable vaut « exige » ou « sans »", fichier.display()));
        }
        if let Some(mauvaise) = r.racines.iter().find(|p| !p.is_absolute()) {
            return Err(format!("{} : la racine {} doit être un chemin absolu", fichier.display(), mauvaise.display()));
        }
        Ok(r)
    }

    /// Où chercher les réglages : `LOOKOUT_REGLAGES`, puis `~/.config/lookout/lookout.toml`, puis `/etc/lookout/lookout.toml`.
    pub fn trouver() -> Result<PathBuf, String> {
        if let Some(f) = std::env::var_os("LOOKOUT_REGLAGES") {
            return Ok(PathBuf::from(f));
        }
        let mut candidats = Vec::new();
        if let Some(h) = std::env::var_os("HOME") {
            candidats.push(PathBuf::from(h).join(".config/lookout/lookout.toml"));
        }
        candidats.push(PathBuf::from("/etc/lookout/lookout.toml"));
        candidats.iter().find(|p| p.is_file()).cloned().ok_or_else(|| {
            format!("aucun réglage trouvé ({}) ; voir README, « Régler une machine »", candidats.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", "))
        })
    }

    /// La bibliothèque des lecteurs.
    pub fn dossier_lecteurs(&self) -> PathBuf {
        if let Some(d) = &self.lecteurs {
            return d.clone();
        }
        // repo/target/release/lookout -> repo/lecteurs
        if let Ok(exe) = std::env::current_exe().and_then(|e| e.canonicalize()) {
            for ancetre in exe.ancestors().skip(1).take(4) {
                let d = ancetre.join("lecteurs");
                if d.is_dir() {
                    return d;
                }
            }
        }
        PathBuf::from("/usr/share/lookout/lecteurs")
    }
}

/// Un motif où `*` vaut n'importe quelle suite de caractères.
pub fn motif(motif: &str, texte: &str) -> bool {
    let morceaux: Vec<&str> = motif.split('*').collect();
    if morceaux.len() == 1 {
        return motif == texte;
    }
    let mut reste = texte;
    for (i, m) in morceaux.iter().enumerate() {
        if i == 0 {
            let Some(r) = reste.strip_prefix(m) else { return false };
            reste = r;
        } else if i == morceaux.len() - 1 {
            return reste.ends_with(m);
        } else {
            let Some(p) = reste.find(m) else { return false };
            reste = &reste[p + m.len()..];
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::motif;

    #[test]
    fn motifs() {
        assert!(motif("ssh.socket", "ssh.socket"));
        assert!(!motif("ssh.socket", "ssh.service"));
        assert!(motif("docker-*.scope", "docker-0a1b2c.scope"));
        assert!(!motif("docker-*.scope", "docker.service"));
        assert!(motif("portier@*", "portier@file"));
        assert!(motif("*Sunshine*", "app-dev.lizardbyte.app.Sunshine.service"));
        assert!(motif("*", ""));
        assert!(!motif("a*b*c", "ac"));
        assert!(motif("a*b*c", "a-b-c"));
    }
}
