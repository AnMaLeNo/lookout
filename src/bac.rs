//! Le bac à sable : ce que lookout lance pour lire (un lecteur, `git`, `ss`) ne peut ni écrire, ni prendre de
//! privilège, ni joindre le réseau.
//!
//! lookout se relance lui-même (`lookout bac <dossier temporaire> -- <commande…>`) : ce petit processus, encore
//! seul et sans autre fil, se ferme les droits puis laisse la place à la commande. Les restrictions tiennent
//! pour elle et pour tout ce qu'elle lance.
//!
//! - **Aucun nouveau privilège** (`no_new_privs`) : `sudo` et les programmes setuid ne marchent plus.
//! - **Les fichiers** : tout se lit, rien ne s'écrit, sauf dans un dossier temporaire à elle et `/dev/null`.
//!   Deux moyens, selon ce que le noyau sait faire : **Landlock** (Linux 5.13 et suivants, s'il est compilé et
//!   activé), sinon **bubblewrap** (`bwrap` : un espace de montage où tout est en lecture seule ; il faut les
//!   espaces de noms d'utilisateur). Le noyau de Raspberry Pi OS, par exemple, n'a pas Landlock.
//! - **Le réseau** (seccomp) : aucun socket IPv4 ni IPv6 ne se crée, donc ni TCP ni UDP. Les sockets Unix et
//!   netlink restent ouverts : c'est par eux qu'on parle à systemd, à Docker, à Incus ou au noyau (`ss`).
//!
//! Ce que ce bac ne ferme pas : les sockets Unix. Si le compte de lookout peut commander quelque chose par
//! un socket (le gestionnaire de services du compte, Docker, Incus), ce qu'on enferme ici le peut aussi. Le bac
//! protège d'un lecteur maladroit, pas d'un lecteur malveillant (voir CONTRAT.md). Ce n'est pas non plus une
//! frontière de confidentialité : un lecteur lit les fichiers que le compte de lookout peut lire.

use landlock::{ABI, Access, AccessFs, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus};
use std::os::unix::process::CommandExt;
use std::path::Path;

/// Ce qui a pu être fermé sur cette machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Niveau {
    /// Fichiers et réseau.
    Complet,
    /// Fichiers seulement.
    Partiel,
    /// Rien : ni Landlock ni bubblewrap.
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

/// Ce qui ferme les fichiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moyen {
    Landlock,
    Bubblewrap,
    Aucun,
}

impl Moyen {
    pub fn nom(self) -> &'static str {
        match self {
            Moyen::Landlock => "landlock",
            Moyen::Bubblewrap => "bwrap",
            Moyen::Aucun => "aucun",
        }
    }
}

fn landlock(temporaire: &Path) -> Result<bool, String> {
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

/// Les arguments de bubblewrap : tout en lecture seule, un `/dev` minimal, le dossier temporaire en écriture.
fn arguments_bwrap(temporaire: &Path) -> Vec<std::ffi::OsString> {
    let t = temporaire.as_os_str();
    ["--ro-bind", "/", "/", "--dev", "/dev", "--bind"].iter().map(|x| x.into()).chain([t.into(), t.into(), "--".into()]).collect()
}

fn bwrap_marche(temporaire: &Path) -> bool {
    std::process::Command::new("bwrap").args(arguments_bwrap(temporaire)).arg("true").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}

#[cfg(target_arch = "x86_64")]
const ARCHITECTURE: u32 = 0xC000_003E;
#[cfg(target_arch = "aarch64")]
const ARCHITECTURE: u32 = 0xC000_00B7;

/// Ferme le réseau par un filtre seccomp : aucun socket IPv4 ou IPv6 (donc ni TCP ni UDP), pas d'io_uring (qui
/// ouvrirait des sockets sans passer par le filtre), et pas d'injection de frappes dans le terminal (TIOCSTI).
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
fn fermer_reseau() -> bool {
    const CHARGER: u16 = 0x20; // BPF_LD | BPF_W | BPF_ABS
    const EGAL: u16 = 0x15; // BPF_JMP | BPF_JEQ | BPF_K
    const AU_MOINS: u16 = 0x35; // BPF_JMP | BPF_JGE | BPF_K
    const RENDRE: u16 = 0x06; // BPF_RET | BPF_K
    const PERMIS: u32 = 0x7fff_0000; // SECCOMP_RET_ALLOW
    const REFUS: u32 = 0x0005_0000 | libc::EACCES as u32; // SECCOMP_RET_ERRNO
    const TUER: u32 = 0x8000_0000; // SECCOMP_RET_KILL_PROCESS
    let i = |code: u16, jt: u8, jf: u8, k: u32| libc::sock_filter { code, jt, jf, k };
    // seccomp_data : nr à 0, arch à 4, args[0] à 16, args[1] à 24 (mots de poids faible, machines petit-boutistes).
    let programme = [
        i(CHARGER, 0, 0, 4),
        i(EGAL, 0, 14, ARCHITECTURE), // une autre architecture (appels 32 bits) : tuer
        i(CHARGER, 0, 0, 0),
        i(AU_MOINS, 12, 0, 0x4000_0000), // l'ABI x32 : tuer
        i(EGAL, 10, 0, libc::SYS_io_uring_setup as u32),
        i(EGAL, 2, 0, libc::SYS_socket as u32),
        i(EGAL, 5, 0, libc::SYS_ioctl as u32),
        i(RENDRE, 0, 0, PERMIS),
        i(CHARGER, 0, 0, 16), // socket(domaine, …)
        i(EGAL, 5, 0, libc::AF_INET as u32),
        i(EGAL, 4, 0, libc::AF_INET6 as u32),
        i(RENDRE, 0, 0, PERMIS),
        i(CHARGER, 0, 0, 24), // ioctl(fd, demande, …)
        i(EGAL, 1, 0, libc::TIOCSTI as u32),
        i(RENDRE, 0, 0, PERMIS),
        i(RENDRE, 0, 0, REFUS),
        i(RENDRE, 0, 0, TUER),
    ];
    let filtre = libc::sock_fprog { len: programme.len() as u16, filter: programme.as_ptr() as *mut libc::sock_filter };
    // SAFETY: le programme vit jusqu'au retour de prctl, qui le copie dans le noyau ; il ne touche qu'au processus courant.
    unsafe { libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &filtre as *const libc::sock_fprog) == 0 }
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
fn fermer_reseau() -> bool {
    false
}

/// Choisit ce qui fermera les fichiers. Landlock s'applique tout de suite, au processus courant ; bubblewrap
/// s'appliquera au lancement de la commande.
fn fermer_fichiers(temporaire: &Path) -> Moyen {
    let force = std::env::var("LOOKOUT_BAC_MOYEN").unwrap_or_default();
    if force != "bwrap" && force != "aucun" && landlock(temporaire) == Ok(true) {
        return Moyen::Landlock;
    }
    if force != "landlock" && force != "aucun" && bwrap_marche(temporaire) {
        return Moyen::Bubblewrap;
    }
    Moyen::Aucun
}

/// `lookout bac --niveau` : ce que cette machine sait fermer, et par quel moyen.
/// `lookout bac <temporaire> -- <commande…>` : ferme, puis laisse la place à la commande.
pub fn principal(arguments: &[String]) -> i32 {
    let niveau_seul = arguments.first().map(String::as_str) == Some("--niveau");
    let parties = (arguments.first(), arguments.get(1).map(String::as_str), arguments.get(2));
    let temporaire_essai;
    let (temporaire, commande) = match (niveau_seul, parties) {
        (true, _) => {
            temporaire_essai = match tempfile::Builder::new().prefix("lookout-").tempdir() {
                Ok(t) => t,
                Err(_) => return 1,
            };
            (temporaire_essai.path().to_path_buf(), None)
        }
        (false, (Some(t), Some("--"), Some(c))) => (std::path::PathBuf::from(t), Some(c)),
        _ => {
            eprintln!("usage : lookout bac <dossier temporaire> -- <commande…>");
            return 2;
        }
    };
    // SAFETY: prctl avec PR_SET_NO_NEW_PRIVS ne touche qu'aux attributs du processus courant.
    unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
    let moyen = fermer_fichiers(&temporaire);
    let reseau = fermer_reseau();
    let niveau = match (moyen, reseau) {
        (Moyen::Aucun, _) => Niveau::Sans,
        (_, true) => Niveau::Complet,
        (_, false) => Niveau::Partiel,
    };
    let Some(commande) = commande else {
        println!("{} {}", niveau.nom(), moyen.nom());
        return 0;
    };
    if niveau == Niveau::Sans && std::env::var("LOOKOUT_BAC").as_deref() != Ok("sans") {
        eprintln!("lookout : cette machine ne sait pas fermer le système de fichiers (ni Landlock ni bubblewrap) ; rien n'est lancé");
        return 126;
    }
    let erreur = match moyen {
        Moyen::Bubblewrap => std::process::Command::new("bwrap").args(arguments_bwrap(&temporaire)).arg(commande).args(&arguments[3..]).exec(),
        _ => std::process::Command::new(commande).args(&arguments[3..]).exec(),
    };
    eprintln!("lookout : {commande} : {erreur}");
    127
}

/// Le niveau de cette machine et son moyen, demandés une fois à un processus à part (se fermer les droits est
/// sans retour).
pub fn niveau() -> (Niveau, Moyen) {
    let sortie = std::env::current_exe().ok().and_then(|exe| std::process::Command::new(exe).args(["bac", "--niveau"]).output().ok());
    let texte = sortie.as_ref().map(|s| String::from_utf8_lossy(&s.stdout).trim().to_string()).unwrap_or_default();
    let mut mots = texte.split_whitespace();
    let niveau = match mots.next() {
        Some("complet") => Niveau::Complet,
        Some("partiel") => Niveau::Partiel,
        _ => Niveau::Sans,
    };
    let moyen = match mots.next() {
        Some("landlock") => Moyen::Landlock,
        Some("bwrap") => Moyen::Bubblewrap,
        _ => Moyen::Aucun,
    };
    (niveau, moyen)
}
