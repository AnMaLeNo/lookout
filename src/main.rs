//! lookout : ce qui tourne en production sur une machine, par observation seule.
//!
//!   lookout                      ce qui tourne, lu maintenant (`--json` pour la forme complète)
//!   lookout serve                l'API, sur le socket Unix des réglages
//!   lookout lecteurs             les lecteurs de la bibliothèque, et ce que chacun voit ici
//!   lookout verifier <dossier>   les tests du contrat, pour un lecteur (`lecteurs/<mode>`)
//!
//! Les réglages de la machine : `--reglages <fichier>`, sinon `LOOKOUT_REGLAGES`, sinon
//! `~/.config/lookout/lookout.toml`, sinon `/etc/lookout/lookout.toml`.

mod bac;
mod clones;
mod http;
mod lecteurs;
mod modele;
mod observer;
mod outils;
mod portier;
mod ports;
mod reglages;
mod serveur;
mod traefik;
mod trousse;

use modele::{Acces, Etat, Rapport};
use reglages::Reglages;
use std::path::PathBuf;

const USAGE: &str = "usage : lookout [--json] | serve | lecteurs | verifier <dossier d'un lecteur> [--sans-bac] | version
        (réglages : --reglages <fichier>, ou LOOKOUT_REGLAGES)";

fn afficher(r: &Rapport) {
    println!("{} — lu le {} (bac à sable des lecteurs : {})", r.machine, r.lu_le, r.bac_a_sable);
    for a in &r.apps {
        let version = a.clones.first().map(|c| format!("{}{}", c.commit, c.retard.filter(|n| *n > 0).map(|n| format!(", {n} commit(s) de retard")).unwrap_or_default())).unwrap_or_else(|| "pas de clone".into());
        println!("\n{}  ({version})", a.nom);
        for u in &a.unites {
            let etat = match u.lue.etat {
                Etat::EnMarche => "en marche",
                Etat::Arretee => "arrêtée",
                Etat::EnEchec => "EN ÉCHEC",
                Etat::Redemarre => "redémarre",
            };
            println!("  {:<10} {} ({}){}", etat, u.lue.id, u.mode, u.lue.depuis.as_ref().map(|d| format!(", depuis le {d}")).unwrap_or_default());
        }
        for x in &a.adresses {
            let acces = match x.acces {
                Acces::Protegee => "protégée",
                Acces::Ouverte => "ouverte à tous",
                Acces::Portail => "portail",
                Acces::SansPortier => "sans portier",
                Acces::Inconnu => "accès inconnu",
            };
            println!("  {:<10} {} [{}] {}", if x.repond { "répond" } else { "MUETTE" }, x.hote.clone().unwrap_or_else(|| x.regle.clone()), x.exposition.join(", "), acces);
        }
        for d in &a.directes {
            println!("  {:<10} {} ({})", "directe", d.adresse, d.unite);
        }
        for e in &a.ecarts {
            println!("  ! {}", e.texte);
        }
        for f in &a.faits {
            println!("  · {}", f.texte);
        }
    }
    if !r.hors_racine.is_empty() {
        println!("\nHors des racines de production :");
        for h in &r.hors_racine {
            let quoi: Vec<String> = h.adresses.iter().map(|a| a.hote.clone().unwrap_or_else(|| a.regle.clone())).chain(h.directes.iter().map(|d| d.adresse.clone())).collect();
            println!("  {} ({}) : {}", h.unite.lue.id, h.unite.mode, quoi.join(", "));
        }
    }
    if !r.ecarts.is_empty() {
        println!("\nÉcarts :");
        for e in &r.ecarts {
            println!("  ! {}", e.texte);
        }
    }
    for (nom, s) in [("Traefik", &r.sources.traefik), ("portier", &r.sources.portier)] {
        if s.etat == "absent" {
            println!("\n({nom} n'est pas réglé sur cette machine.)");
        }
    }
}

async fn principal(mut arguments: Vec<String>) -> Result<i32, String> {
    let mut fichier: Option<PathBuf> = None;
    if let Some(i) = arguments.iter().position(|a| a == "--reglages") {
        fichier = Some(PathBuf::from(arguments.get(i + 1).ok_or(USAGE)?));
        arguments.drain(i..=i + 1);
    }
    let reglages = || -> Result<Reglages, String> { Reglages::lire(&fichier.clone().map(Ok).unwrap_or_else(Reglages::trouver)?) };
    match arguments.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] | ["--json"] => {
            let r = observer::observer(&reglages()?).await;
            if arguments.is_empty() {
                afficher(&r);
            } else {
                println!("{}", serde_json::to_string_pretty(&r).unwrap());
            }
            Ok(0)
        }
        ["serve"] => serveur::servir(reglages()?).await.map(|_| 0),
        ["lecteurs"] => {
            let r = reglages()?;
            let bibliotheque = r.dossier_lecteurs();
            println!("Bibliothèque : {}", bibliotheque.display());
            for l in lecteurs::trouver(&bibliotheque) {
                let lu = lecteurs::lire(&r.bac_a_sable, &l).await;
                let etat = match (lu.etat.present, lu.etat.lu) {
                    (false, true) => "absent de cette machine".to_string(),
                    (true, true) => format!("{} unité(s), en {} ms", lu.etat.unites, lu.etat.duree_ms),
                    _ => format!("ILLISIBLE : {}", lu.etat.message.unwrap_or_default()),
                };
                println!("  {:<16} {etat}", l.mode);
            }
            Ok(0)
        }
        ["verifier", dossier] | ["verifier", dossier, "--sans-bac"] => {
            let bac = if arguments.len() == 3 { "sans" } else { "exige" };
            let b = trousse::verifier(std::path::Path::new(dossier), bac).await?;
            println!("Lecteur « {} » (bac à sable : {})", b.mode, if bac == "sans" { "sans".to_string() } else { format!("{}, par {}", b.niveau.nom(), b.moyen.nom()) });
            if !b.present {
                println!("  Ce mode de lancement n'existe pas sur cette machine : rien n'a pu être vérifié.");
                return Ok(3);
            }
            for v in &b.verdicts {
                println!("  {} {}{}", if v.ok { "ok   " } else { "ÉCHEC" }, v.nom, if v.detail.is_empty() { String::new() } else { format!(" — {}", v.detail) });
            }
            println!("{}", if b.reussi() { "Le lecteur tient le contrat." } else { "Le lecteur ne tient pas le contrat." });
            Ok(if b.reussi() { 0 } else { 1 })
        }
        ["version"] | ["--version"] => {
            println!("lookout {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        _ => Err(USAGE.to_string()),
    }
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    // Le bac à sable se ferme dans un processus encore seul, avant tout fil d'exécution.
    if arguments.first().map(String::as_str) == Some("bac") {
        std::process::exit(bac::principal(&arguments[1..]));
    }
    let code = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio").block_on(principal(arguments)).unwrap_or_else(|e| {
        eprintln!("lookout : {e}");
        2
    });
    std::process::exit(code);
}
