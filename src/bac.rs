//! Le bac à sable : ce que lookout lance pour lire (un lecteur, `git`, `ss`) ne peut ni écrire, ni prendre de
//! privilège, ni ouvrir de connexion TCP.
//!
//! lookout se relance lui-même (`lookout bac <dossier temporaire> -- <commande…>`) : ce petit processus, encore
//! seul et sans autre fil, se ferme les droits puis laisse la place à la commande. Les restrictions tiennent
//! pour elle et pour tout ce qu'elle lance.
//!
//! - **Aucun nouveau privilège** (`no_new_privs`) : `sudo` et les programmes setuid ne marchent plus.
//! - **Landlock, fichiers** : tout se lit, rien ne s'écrit, sauf dans un dossier temporaire à elle et `/dev/null`.
//! - **Landlock, réseau** (noyau 6.7 et suivants) : ni connexion ni écoute TCP. Les sockets Unix restent
//!   ouverts : c'est par eux qu'on parle à systemd, à Docker ou à Incus.
//!
//! Ce n'est pas une frontière de confidentialité : un lecteur lit ce que le compte de lookout peut lire.

use landlock::{ABI, Access, AccessFs, AccessNet, CompatLevel, Compatible, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus};
use std::os::unix::process::CommandExt;
use std::path::Path;

/// Ce que le noyau de cette machine sait fermer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Niveau {
    /// Fichiers et réseau.
    Complet,
    /// Fichiers seulement.
    Partiel,
    /// Rien : pas de Landlock sur ce noyau.
    Sans,
}

impl Niveau {
    pub fn nom(self) -> &'static str {
        match self {
            Niveau::Complet => "complet",
            Niveau::Partiel => "partiel",
            Niveau::Sans => "sans",
        }
    }
}

fn fermer_fichiers(temporaire: &Path) -> Result<bool, String> {
    let abi = ABI::V5;
    let e = |e: &dyn std::fmt::Display| e.to_string();
    let lecture = AccessFs::from_read(abi);
    let regles = Ruleset::default()
        .handle_access(AccessFs::from_all(abi))
        .map_err(|x| e(&x))?
        .create()
        .map_err(|x| e(&x))?
        .add_rule(PathBeneath::new(PathFd::new("/").map_err(|x| e(&x))?, lecture))
        .map_err(|x| e(&x))?
        .add_rule(PathBeneath::new(PathFd::new(temporaire).map_err(|x| e(&x))?, AccessFs::from_all(abi)))
        .map_err(|x| e(&x))?
        .add_rule(PathBeneath::new(PathFd::new("/dev/null").map_err(|x| e(&x))?, AccessFs::ReadFile | AccessFs::WriteFile | AccessFs::Truncate))
        .map_err(|x| e(&x))?;
    let etat = regles.restrict_self().map_err(|x| e(&x))?;
    Ok(etat.ruleset != RulesetStatus::NotEnforced)
}

fn fermer_reseau() -> bool {
    let regles = Ruleset::default().set_compatibility(CompatLevel::HardRequirement).handle_access(AccessNet::from_all(ABI::V4)).and_then(|r| r.create());
    match regles.and_then(|r| r.restrict_self()) {
        Ok(etat) => etat.ruleset == RulesetStatus::FullyEnforced,
        Err(_) => false,
    }
}

/// Ferme les droits du processus courant et dit ce qui a pu l'être.
fn fermer(temporaire: &Path) -> Niveau {
    // SAFETY: prctl avec PR_SET_NO_NEW_PRIVS ne touche qu'aux attributs du processus courant.
    unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
    match fermer_fichiers(temporaire) {
        Ok(true) => {
            if fermer_reseau() {
                Niveau::Complet
            } else {
                Niveau::Partiel
            }
        }
        _ => Niveau::Sans,
    }
}

/// `lookout bac --niveau` : ce que ce noyau sait fermer.
/// `lookout bac <temporaire> -- <commande…>` : ferme, puis laisse la place à la commande.
pub fn principal(arguments: &[String]) -> i32 {
    if arguments.first().map(String::as_str) == Some("--niveau") {
        let temporaire = std::env::temp_dir();
        println!("{}", fermer(&temporaire).nom());
        return 0;
    }
    let (Some(temporaire), Some("--"), Some(commande)) = (arguments.first(), arguments.get(1).map(String::as_str), arguments.get(2)) else {
        eprintln!("usage : lookout bac <dossier temporaire> -- <commande…>");
        return 2;
    };
    let niveau = fermer(Path::new(temporaire));
    if niveau == Niveau::Sans && std::env::var("LOOKOUT_BAC").as_deref() != Ok("sans") {
        eprintln!("lookout : ce noyau ne sait pas fermer le système de fichiers (Landlock) ; rien n'est lancé");
        return 126;
    }
    let erreur = std::process::Command::new(commande).args(&arguments[3..]).exec();
    eprintln!("lookout : {commande} : {erreur}");
    127
}

/// Le niveau de cette machine, demandé une fois à un processus à part (se fermer les droits est sans retour).
pub fn niveau() -> Niveau {
    let sortie = std::env::current_exe().ok().and_then(|exe| std::process::Command::new(exe).args(["bac", "--niveau"]).output().ok());
    match sortie.as_ref().map(|s| String::from_utf8_lossy(&s.stdout).trim().to_string()).as_deref() {
        Some("complet") => Niveau::Complet,
        Some("partiel") => Niveau::Partiel,
        _ => Niveau::Sans,
    }
}
