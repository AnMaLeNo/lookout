//! Les clones git trouvés sous le dossier d'une app, ou à défaut le dépôt qui contient ce dossier. lookout ne fait jamais de `fetch` : le retard est celui
//! du dernier fetch, donné avec sa date.

use crate::modele::Clone;
use crate::outils;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Ce qu'on ne fouille pas : des dépendances, des produits de compilation, des données.
const IGNORES: [&str; 5] = ["node_modules", "target", "data", ".git", "dist"];
const PROFONDEUR: usize = 3;
const MAXIMUM: usize = 20;

/// Les dépôts sous un dossier, lui compris, sans descendre dans un dépôt trouvé.
pub fn trouver(dossier: &Path) -> Vec<PathBuf> {
    fn fouiller(d: &Path, profondeur: usize, trouves: &mut Vec<PathBuf>) {
        if trouves.len() >= MAXIMUM {
            return;
        }
        if d.join(".git").exists() {
            trouves.push(d.to_path_buf());
            return;
        }
        if profondeur == 0 {
            return;
        }
        let mut enfants: Vec<PathBuf> = std::fs::read_dir(d)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .filter(|e| e.file_name().to_str().map(|n| !n.starts_with('.') && !IGNORES.contains(&n)).unwrap_or(false))
            .map(|e| e.path())
            .collect();
        enfants.sort();
        for e in enfants {
            fouiller(&e, profondeur - 1, trouves);
        }
    }
    let mut trouves = Vec::new();
    fouiller(dossier, PROFONDEUR, &mut trouves);
    // Aucun dépôt dessous : le dossier fait peut-être partie d'un dépôt plus grand (un sous-module, un dossier
    // d'un outil). On rend alors le dépôt qui le contient.
    if trouves.is_empty()
        && let Some(contenant) = dossier.ancestors().skip(1).find(|a| a.join(".git").exists())
    {
        trouves.push(contenant.to_path_buf());
    }
    trouves
}

fn date_du_fichier(f: &Path) -> Option<String> {
    std::fs::metadata(f).and_then(|m| m.modified()).ok().map(outils::date_de)
}

pub async fn lire(dossier: &Path) -> Option<Clone> {
    let d = dossier.to_str()?;
    let git = |arguments: Vec<&'static str>| {
        let mut tout = vec!["-C", d];
        tout.extend(arguments);
        async move {
            let s = outils::lancer(Path::new("git"), &tout, &[], Duration::from_secs(5)).await;
            s.ok().then(|| s.stdout.trim().to_string())
        }
    };
    let (commit, date, branche, retard, statut, depot) = tokio::join!(
        git(vec!["rev-parse", "--short", "HEAD"]),
        git(vec!["log", "-1", "--format=%cI"]),
        git(vec!["rev-parse", "--abbrev-ref", "HEAD"]),
        git(vec!["rev-list", "--count", "HEAD..@{upstream}"]),
        git(vec!["status", "--porcelain", "--untracked-files=no"]),
        git(vec!["rev-parse", "--absolute-git-dir"]),
    );
    let depot = depot.map(PathBuf::from);
    Some(Clone {
        dossier: d.to_string(),
        commit: commit.filter(|c| !c.is_empty())?,
        date: date.filter(|x| !x.is_empty()),
        branche: branche.filter(|b| !b.is_empty() && b != "HEAD"),
        retard: retard.and_then(|r| r.parse().ok()),
        fetch: depot.as_ref().and_then(|g| date_du_fichier(&g.join("FETCH_HEAD"))),
        change_le: depot.as_ref().and_then(|g| date_du_fichier(&g.join("logs/HEAD"))),
        modifications: statut.map(|s| s.lines().filter(|l| !l.trim().is_empty()).count() as u32),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trouve_les_depots() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path();
        for d in ["app/repo/.git", "app/repo/sous/.git", "app/previews/pr-4/.git", "app/node_modules/x/.git", "app/data/y/.git", "app/a/b/c/d/.git"] {
            std::fs::create_dir_all(p.join(d)).unwrap();
        }
        let trouves: Vec<String> = trouver(&p.join("app")).iter().map(|x| x.strip_prefix(p).unwrap().display().to_string()).collect();
        assert_eq!(trouves, ["app/previews/pr-4", "app/repo"]);
        // Un dossier sans dépôt dessous, dans un dépôt plus grand : c'est ce dépôt-là qu'on rend.
        std::fs::create_dir_all(p.join("outil/.git")).unwrap();
        std::fs::create_dir_all(p.join("outil/stack/traefik")).unwrap();
        assert_eq!(trouver(&p.join("outil/stack/traefik")), [p.join("outil")]);
        // Le dossier de l'app est lui-même un dépôt : on s'arrête là.
        std::fs::create_dir_all(p.join("site/.git")).unwrap();
        assert_eq!(trouver(&p.join("site")), [p.join("site")]);
    }
}
