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

/// Combien d'entrées du journal de HEAD on remonte pour dater le dernier changement d'un dossier.
const JOURNAL: usize = 15;

async fn git(depot: &str, arguments: &[&str]) -> Option<String> {
    let mut tout = vec!["-C", depot];
    tout.extend(arguments);
    let s = outils::lancer(Path::new("git"), &tout, &[], Duration::from_secs(5)).await;
    s.ok().then(|| s.stdout.trim().to_string())
}

/// Quand le dépôt a changé de commit pour la dernière fois **d'une façon qui touche ce dossier**.
///
/// Un dépôt qui contient plusieurs apps (un dépôt de config, un outil et ses stacks) change de commit pour
/// l'une sans que les autres bougent : le dernier changement de HEAD ne dit rien de chacune. On remonte donc le
/// journal de HEAD, et on s'arrête au premier passage d'un commit à l'autre qui change le contenu du dossier.
async fn dernier_changement(depot: &str, dossier: &str) -> Option<String> {
    let journal = git(depot, &["reflog", "show", "--format=%H %gd", "--date=unix", "-n", &(JOURNAL + 1).to_string(), "HEAD"]).await?;
    let entrees: Vec<(&str, i64)> = journal
        .lines()
        .filter_map(|l| {
            let (commit, selecteur) = l.split_once(' ')?;
            let secondes = selecteur.strip_prefix("HEAD@{")?.strip_suffix('}')?.parse().ok()?;
            Some((commit, secondes))
        })
        .collect();
    for (i, (commit, quand)) in entrees.iter().enumerate() {
        let touche = match entrees.get(i + 1) {
            // La plus ancienne entrée connue : le clone lui-même, ou la limite de ce qu'on remonte.
            None => i + 1 < JOURNAL,
            Some((avant, _)) => {
                let s = outils::lancer(Path::new("git"), &["-C", depot, "diff", "--quiet", avant, commit, "--", dossier], &[], Duration::from_secs(5)).await;
                s.code != Some(0)
            }
        };
        if touche {
            return chrono::DateTime::from_timestamp(*quand, 0).map(|d| outils::date_de(d.into()));
        }
    }
    None
}

/// Lit un dépôt pour une app. Si le dépôt n'est pas sous le dossier de l'app (il le contient), ce qui se
/// rapporte à l'app seule (son dernier changement, ses modifications locales) est lu pour son dossier.
pub async fn lire(depot: &Path, app: &Path) -> Option<Clone> {
    let d = depot.to_str()?;
    let englobant = !depot.starts_with(app);
    let dossier_app = app.to_str()?;
    let mut statut = vec!["status", "--porcelain", "--untracked-files=no"];
    if englobant {
        statut.extend(["--", dossier_app]);
    }
    let (commit, date, branche, retard, statut, interne) = tokio::join!(
        git(d, &["rev-parse", "--short", "HEAD"]),
        git(d, &["log", "-1", "--format=%cI"]),
        git(d, &["rev-parse", "--abbrev-ref", "HEAD"]),
        git(d, &["rev-list", "--count", "HEAD..@{upstream}"]),
        git(d, &statut),
        git(d, &["rev-parse", "--absolute-git-dir"]),
    );
    let interne = interne.map(PathBuf::from);
    let change_le = if englobant { dernier_changement(d, dossier_app).await } else { interne.as_ref().and_then(|g| date_du_fichier(&g.join("logs/HEAD"))) };
    Some(Clone {
        dossier: d.to_string(),
        commit: commit.filter(|c| !c.is_empty())?,
        date: date.filter(|x| !x.is_empty()),
        branche: branche.filter(|b| !b.is_empty() && b != "HEAD"),
        retard: retard.and_then(|r| r.parse().ok()),
        fetch: interne.as_ref().and_then(|g| date_du_fichier(&g.join("FETCH_HEAD"))),
        change_le,
        modifications: statut.map(|s| s.lines().filter(|l| !l.trim().is_empty()).count() as u32),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commande(depot: &Path, arguments: &[&str]) {
        let s = std::process::Command::new("git").arg("-C").arg(depot).args(["-c", "user.name=essai", "-c", "user.email=essai@exemple.test", "-c", "init.defaultBranch=main"]).args(arguments).output().unwrap();
        assert!(s.status.success(), "git {arguments:?} : {}", String::from_utf8_lossy(&s.stderr));
    }

    /// Un dépôt qui contient deux apps : un commit qui ne touche que l'une ne change rien pour l'autre.
    #[tokio::test]
    async fn un_depot_englobant_se_date_dossier_par_dossier() {
        let t = tempfile::tempdir().unwrap();
        let depot = t.path().canonicalize().unwrap();
        for app in ["mqtt", "ui"] {
            std::fs::create_dir_all(depot.join("stack").join(app)).unwrap();
            std::fs::write(depot.join("stack").join(app).join("compose.yml"), "services: {}\n").unwrap();
        }
        commande(&depot, &["init", "-q"]);
        commande(&depot, &["add", "."]);
        commande(&depot, &["commit", "-q", "-m", "premier"]);
        let avant = lire(&depot, &depot.join("stack/mqtt")).await.unwrap();
        // Les dates du journal sont à la seconde : on laisse passer la seconde avant le commit suivant.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(depot.join("stack/ui/compose.yml"), "services: {ui: {}}\n").unwrap();
        commande(&depot, &["commit", "-q", "-a", "-m", "ui seulement"]);
        let mqtt = lire(&depot, &depot.join("stack/mqtt")).await.unwrap();
        let ui = lire(&depot, &depot.join("stack/ui")).await.unwrap();
        // Le commit du dépôt a avancé pour tout le monde, mais mqtt n'a pas changé depuis le premier commit.
        assert_ne!(avant.commit, mqtt.commit);
        assert_eq!(mqtt.commit, ui.commit);
        assert_eq!(mqtt.change_le, avant.change_le);
        assert!(outils::lire_date(ui.change_le.as_deref().unwrap()).unwrap() > outils::lire_date(mqtt.change_le.as_deref().unwrap()).unwrap());
        // Une modification sur place dans ui n'est pas comptée pour mqtt.
        std::fs::write(depot.join("stack/ui/compose.yml"), "services: {ui: {image: x}}\n").unwrap();
        assert_eq!(lire(&depot, &depot.join("stack/mqtt")).await.unwrap().modifications, Some(0));
        assert_eq!(lire(&depot, &depot.join("stack/ui")).await.unwrap().modifications, Some(1));
        // Un clone propre à l'app (le dépôt est sous son dossier) garde la date du dernier changement de HEAD.
        let propre = lire(&depot, depot.parent().unwrap()).await.unwrap();
        assert!(propre.change_le.is_some() && propre.modifications == Some(1));
    }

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
