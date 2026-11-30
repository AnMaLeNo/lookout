//! La trousse : les tests du contrat, les mêmes pour tous les lecteurs (`lookout verifier lecteurs/<mode>`).
//!
//! Elle se sert du script `essai` du lecteur pour lancer une vraie petite unité dans ce mode, puis interroge le
//! lecteur **dans les conditions où lookout le lance** (bac à sable, délai). Un lecteur qui a besoin d'écrire,
//! d'un privilège ou du réseau échoue donc ici, avant d'entrer dans la bibliothèque.

use crate::bac::{self, Niveau};
use crate::lecteurs::{self, Lecteur};
use crate::modele::{Etat, ReponseLecteur, Source, UniteLue};
use crate::outils;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub struct Verdict {
    pub nom: &'static str,
    pub ok: bool,
    pub detail: String,
}

pub struct Bilan {
    pub mode: String,
    /// `false` : le mode de lancement n'existe pas sur cette machine, rien n'a pu être vérifié.
    pub present: bool,
    pub niveau: Niveau,
    pub moyen: bac::Moyen,
    pub verdicts: Vec<Verdict>,
}

impl Bilan {
    pub fn reussi(&self) -> bool {
        self.present && !self.verdicts.is_empty() && self.verdicts.iter().all(|v| v.ok)
    }
}

fn port_libre() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").and_then(|e| e.local_addr()).map(|a| a.port()).unwrap_or(0)
}

async fn essai(script: &Path, action: &str, dossier: &Path, port: u16) -> Result<(), String> {
    let s = tokio::time::timeout(Duration::from_secs(60), tokio::process::Command::new(script).arg(action).arg(dossier).arg(port.to_string()).stdin(std::process::Stdio::null()).output()).await;
    match s {
        Ok(Ok(o)) if o.status.success() => Ok(()),
        Ok(Ok(o)) => Err(format!("`essai {action}` rend {} : {}", o.status, String::from_utf8_lossy(&o.stderr).trim())),
        Ok(Err(e)) => Err(format!("`essai {action}` : {e}")),
        Err(_) => Err(format!("`essai {action}` ne rend pas la main en 60 s")),
    }
}

async fn attendre_port(port: u16, ouvert: bool) -> bool {
    let fin = Instant::now() + Duration::from_secs(15);
    while Instant::now() < fin {
        if tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_ok() == ouvert {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    false
}

fn du_dossier<'a>(r: &'a ReponseLecteur, dossier: &Path) -> Vec<&'a UniteLue> {
    r.unites.iter().filter(|u| u.chemins.iter().any(|c| Path::new(c).starts_with(dossier))).collect()
}

fn tient_le_port(u: &UniteLue, port: u16, source: Option<Source>) -> bool {
    u.ecoutes.iter().any(|e| source.is_none_or(|s| e.source == s) && outils::adresse(&e.adresse).is_some_and(|(_, p)| p == port))
}

pub async fn verifier(dossier_lecteur: &Path, bac: &str) -> Result<Bilan, String> {
    let dossier_lecteur = dossier_lecteur.canonicalize().map_err(|e| format!("{} : {e}", dossier_lecteur.display()))?;
    let mode = dossier_lecteur.file_name().and_then(|n| n.to_str()).ok_or("dossier de lecteur sans nom")?.to_string();
    let lecteur = Lecteur { mode: mode.clone(), executable: dossier_lecteur.join("lecteur") };
    let script: PathBuf = dossier_lecteur.join("essai");
    for (f, quoi) in [(&lecteur.executable, "lecteur"), (&script, "essai")] {
        if !f.is_file() {
            return Err(format!("{} : il manque l'exécutable « {quoi} »", dossier_lecteur.display()));
        }
    }
    if !dossier_lecteur.join("LISEZMOI.md").is_file() {
        return Err(format!("{} : il manque LISEZMOI.md", dossier_lecteur.display()));
    }
    let (niveau, moyen) = tokio::task::spawn_blocking(bac::niveau).await.unwrap_or((Niveau::Sans, bac::Moyen::Aucun));
    let mut b = Bilan { mode, present: false, niveau, moyen, verdicts: Vec::new() };
    let mut note = |nom: &'static str, r: Result<String, String>| {
        let ok = r.is_ok();
        b.verdicts.push(Verdict { nom, ok, detail: r.unwrap_or_else(|e| e) });
        ok
    };

    match lecteurs::present(bac, &lecteur).await {
        Ok(true) => {}
        Ok(false) => return Ok(b),
        Err(e) => {
            note("`present` répond par le code 0 ou 1", Err(e));
            b.present = true;
            return Ok(b);
        }
    }
    drop(note);
    b.present = true;
    let mut note = |nom: &'static str, r: Result<String, String>| {
        let ok = r.is_ok();
        b.verdicts.push(Verdict { nom, ok, detail: r.unwrap_or_else(|e| e) });
        ok
    };
    note("`present` répond par le code 0 ou 1", Ok("le mode existe sur cette machine".into()));

    // Un appel inconnu : un code d'erreur, jamais une réponse vide qui passerait pour « rien ne tourne ».
    let s = outils::lancer(bac, &lecteur.executable, &["appel-qui-n-existe-pas"], &[], lecteurs::DELAI).await;
    note(
        "un appel inconnu rend un code d'erreur et un message",
        match s.code {
            Some(2) if !s.stderr.is_empty() => Ok("code 2".into()),
            Some(2) => Err("code 2, mais rien sur la sortie d'erreur".into()),
            autre => Err(format!("code {autre:?} (2 attendu)")),
        },
    );

    let temporaire = tempfile::Builder::new().prefix("lookout-essai-").tempdir().map_err(|e| e.to_string())?;
    let dossier = temporaire.path().canonicalize().map_err(|e| e.to_string())?;
    let port = port_libre();

    // Avant : rien ne tourne depuis le dossier d'essai.
    let (avant, duree) = lecteurs::unites(bac, &lecteur).await;
    let lisible = note(
        "`unites` rend une réponse qui tient le contrat",
        avant.as_ref().map(|r| format!("{} unité(s), en {} ms", r.unites.len(), duree.as_millis())).map_err(Clone::clone),
    );
    if !lisible {
        return Ok(b);
    }
    note("avant le lancement, aucune unité ne vient du dossier d'essai", if du_dossier(avant.as_ref().unwrap(), &dossier).is_empty() { Ok(String::new()) } else { Err("une unité s'y trouve déjà".into()) });

    // Le lancement.
    if let Err(e) = essai(&script, "demarrer", &dossier, port).await {
        note("`essai demarrer` lance une unité d'essai", Err(e));
        let _ = essai(&script, "arreter", &dossier, port).await;
        return Ok(b);
    }
    let lancee = attendre_port(port, true).await;
    note("`essai demarrer` lance une unité d'essai", if lancee { Ok(format!("elle répond sur le port {port}")) } else { Err(format!("rien ne répond sur 127.0.0.1:{port} après 15 s")) });

    let mut id_vu: Option<String> = None;
    if lancee {
        let (pendant, _) = lecteurs::unites(bac, &lecteur).await;
        match &pendant {
            Err(e) => {
                note("l'unité d'essai est rendue une fois lancée", Err(e.clone()));
            }
            Ok(r) => {
                let trouvees = du_dossier(r, &dossier);
                let ok = note(
                    "l'unité d'essai est rendue une fois lancée, avec un chemin sous son dossier",
                    match trouvees.len() {
                        1 => Ok(format!("id « {} »", trouvees[0].id)),
                        0 => Err(format!("aucune unité n'a de chemin sous {}", dossier.display())),
                        n => Err(format!("{n} unités ont un chemin sous {}", dossier.display())),
                    },
                );
                if ok {
                    let u = trouvees[0];
                    id_vu = Some(u.id.clone());
                    note("elle est « en-marche »", if u.etat == Etat::EnMarche { Ok(String::new()) } else { Err(format!("état rendu : {:?}", u.etat)) });
                    note(
                        "son écoute est rendue, observée",
                        if tient_le_port(u, port, Some(Source::Observee)) {
                            Ok(format!("port {port}"))
                        } else if tient_le_port(u, port, None) {
                            Err(format!("le port {port} n'est rendu que comme « declaree » alors qu'il est ouvert"))
                        } else {
                            Err(format!("le port {port} n'est pas dans ses écoutes"))
                        },
                    );
                    note("personne d'autre ne réclame son écoute", if r.unites.iter().filter(|x| tient_le_port(x, port, Some(Source::Observee))).count() == 1 { Ok(String::new()) } else { Err(format!("plusieurs unités réclament le port {port}")) });
                }
            }
        }
        // L'id est stable d'un appel à l'autre.
        if let Some(id) = &id_vu {
            let (encore, _) = lecteurs::unites(bac, &lecteur).await;
            let meme = encore.as_ref().ok().map(|r| du_dossier(r, &dossier).iter().any(|u| &u.id == id)).unwrap_or(false);
            note("l'id est le même à l'appel suivant", if meme { Ok(String::new()) } else { Err("l'id a changé, ou l'unité a disparu".into()) });
        }
    }

    // L'arrêt.
    let arretee = essai(&script, "arreter", &dossier, port).await;
    let ferme = attendre_port(port, false).await;
    note("`essai arreter` arrête l'unité d'essai", arretee.and_then(|_| if ferme { Ok(String::new()) } else { Err(format!("le port {port} répond encore")) }));
    let (apres, _) = lecteurs::unites(bac, &lecteur).await;
    note(
        "une fois arrêtée, elle n'est plus rendue « en-marche »",
        match &apres {
            Err(e) => Err(e.clone()),
            Ok(r) => match du_dossier(r, &dossier).iter().find(|u| u.etat == Etat::EnMarche) {
                None => Ok(String::new()),
                Some(u) => Err(format!("« {} » est encore rendue en marche", u.id)),
            },
        },
    );
    note(
        "le lecteur a tourné dans le bac à sable (ni écriture, ni privilège, ni réseau)",
        match (bac, niveau) {
            ("sans", _) | (_, Niveau::Sans) => Err("bac à sable absent sur cette machine : ce point n'a pas pu être vérifié".into()),
            (_, Niveau::Partiel) => Ok(format!("fichiers fermés par {} ; le réseau n'a pas pu l'être", moyen.nom())),
            (_, Niveau::Complet) => Ok(format!("fichiers fermés par {}, réseau fermé", moyen.nom())),
        },
    );
    Ok(b)
}
