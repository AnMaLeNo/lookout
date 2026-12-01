//! L'observation : lire chaque source au moment de la demande, recouper, et dire ce qui ne concorde pas.
//!
//! lookout ne connaît pas l'intention. Un **écart** oppose deux observations (une route vers une cible qui ne
//! répond pas) : il est toujours anormal. Un **fait** ne se qualifie qu'avec l'intention (un dossier sans rien
//! qui tourne peut être un projet arrêté exprès) : lookout le donne sans le juger.

use crate::modele::*;
use crate::reglages::{Reglages, motif};
use crate::{clones, lecteurs, outils, portier, ports, traefik};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Ce qui a été lu, avant recoupement. Les tests fabriquent cette forme à la main.
pub struct Lu {
    pub routes: Result<Vec<traefik::Route>, String>,
    /// `None` : Traefik n'est pas réglé sur cette machine.
    pub traefik_regle: bool,
    pub ecoutes: Result<Vec<ports::Ecoute>, String>,
    pub lectures: Vec<lecteurs::Lecture>,
    /// Les dossiers d'apps trouvés sous les racines : (nom, dossier).
    pub dossiers: Vec<(String, PathBuf)>,
    pub racines_illisibles: Vec<String>,
    pub clones: HashMap<PathBuf, Vec<Clone>>,
    /// Les cibles qui ont accepté une connexion.
    pub repondent: BTreeSet<String>,
    pub portier: Option<Result<HashMap<String, portier::Hote>, String>>,
}

/// Une écoute tient-elle ce point d'entrée ? Même port, et même adresse si les deux en ont une précise.
fn meme_port_et_adresse_compatible(ecoute: &str, entree: &str) -> bool {
    match (outils::adresse(ecoute), outils::adresse(entree)) {
        (Some((ip_e, port_e)), Some((ip_c, port_c))) => port_e == port_c && (ip_e == ip_c || outils::joker(&ip_e) || outils::joker(&ip_c)),
        _ => false,
    }
}

fn sous(chemin: &str, dossier: &Path) -> bool {
    Path::new(chemin).starts_with(dossier)
}

async fn repond(cible: String) -> (String, bool) {
    let ok = matches!(tokio::time::timeout(Duration::from_millis(1500), tokio::net::TcpStream::connect(&cible)).await, Ok(Ok(_)));
    (cible, ok)
}

/// Les sous-dossiers directs des racines : une app chacun.
fn dossiers_des_racines(racines: &[PathBuf]) -> (Vec<(String, PathBuf)>, Vec<String>) {
    let (mut dossiers, mut illisibles) = (Vec::new(), Vec::new());
    for racine in racines {
        match std::fs::read_dir(racine) {
            Err(e) => illisibles.push(format!("{} : {e}", racine.display())),
            Ok(entrees) => {
                for e in entrees.flatten() {
                    let Some(nom) = e.file_name().to_str().map(str::to_string) else { continue };
                    if !nom.starts_with('.') && e.path().is_dir() {
                        dossiers.push((nom, e.path()));
                    }
                }
            }
        }
    }
    dossiers.sort();
    (dossiers, illisibles)
}

pub async fn lire(r: &Reglages) -> Lu {
    let routes = async {
        match &r.traefik {
            Some(t) => traefik::lire(t).await,
            None => Ok(Vec::new()),
        }
    };
    let lectures = async {
        let tous = lecteurs::trouver(&r.dossier_lecteurs());
        let mut taches = tokio::task::JoinSet::new();
        for l in tous {
            taches.spawn(async move { lecteurs::lire(&l).await });
        }
        let mut lectures = taches.join_all().await;
        lectures.sort_by(|a, b| a.etat.mode.cmp(&b.etat.mode));
        lectures
    };
    let (routes, ecoutes, lectures) = tokio::join!(routes, ports::lire(), lectures);
    let (dossiers, racines_illisibles) = dossiers_des_racines(&r.racines);

    let mut taches = tokio::task::JoinSet::new();
    for (_, dossier) in &dossiers {
        let dossier = dossier.clone();
        taches.spawn(async move {
            let mut lus = Vec::new();
            for d in clones::trouver(&dossier) {
                if let Some(c) = clones::lire(&d, &dossier).await {
                    lus.push(c);
                }
            }
            (dossier, lus)
        });
    }
    let clones: HashMap<PathBuf, Vec<Clone>> = taches.join_all().await.into_iter().collect();

    // Une route interne n'a pas de cible à sonder : c'est Traefik lui-même, qui vient de répondre.
    let cibles: BTreeSet<String> = routes.iter().flatten().filter(|x| !x.interne).flat_map(|x| x.cibles.iter().cloned()).collect();
    let mut taches = tokio::task::JoinSet::new();
    for c in cibles {
        taches.spawn(repond(c));
    }
    let repondent = taches.join_all().await.into_iter().filter(|(_, ok)| *ok).map(|(c, _)| c).collect();

    let portier = match &r.portier {
        None => None,
        Some(p) => {
            let hotes: Vec<String> = routes.iter().flatten().flat_map(|x| x.hotes.iter().cloned()).collect::<BTreeSet<_>>().into_iter().collect();
            Some(portier::lire(&p.socket, &hotes).await)
        }
    };
    Lu { routes, traefik_regle: r.traefik.is_some(), ecoutes, lectures, dossiers, racines_illisibles, clones, repondent, portier }
}

/// Recoupe ce qui a été lu. Aucune lecture ici : c'est la partie que les tests exercent.
pub fn recouper(r: &Reglages, lu: Lu) -> Rapport {
    let mut ecarts: Vec<Constat> = Vec::new();
    let systeme = |feuille: Option<&str>| feuille.is_some_and(|f| r.systeme.iter().any(|m| motif(m, f)));

    // --- Les sources ---
    let mut sources = Sources {
        traefik: if !lu.traefik_regle { EtatSource::absent() } else { EtatSource::ok() },
        ports: EtatSource::ok(),
        portier: EtatSource::absent(),
    };
    let routes = lu.routes.unwrap_or_else(|e| {
        sources.traefik = EtatSource::illisible(e.clone());
        ecarts.push(Constat::new("traefik-illisible", format!("Les routes n'ont pas pu être lues : {e}")));
        Vec::new()
    });
    let ecoutes = lu.ecoutes.unwrap_or_else(|e| {
        sources.ports = EtatSource::illisible(e.clone());
        ecarts.push(Constat::new("ports-illisibles", format!("Les ports ouverts n'ont pas pu être lus : {e}")));
        Vec::new()
    });
    let portier_lu: Option<HashMap<String, portier::Hote>> = match lu.portier {
        None => None,
        Some(Ok(h)) => {
            sources.portier = EtatSource::ok();
            Some(h)
        }
        Some(Err(e)) => {
            sources.portier = EtatSource::illisible(e.clone());
            ecarts.push(Constat::new("portier-illisible", format!("portier n'a pas pu être lu : {e}")));
            None
        }
    };
    for x in &lu.racines_illisibles {
        ecarts.push(Constat::new("racine-illisible", format!("Racine de production illisible : {x}")));
    }
    let mut etats_lecteurs = Vec::new();
    let (mut unites, mut moteurs): (Vec<Unite>, Vec<(String, String)>) = (Vec::new(), Vec::new());
    for l in lu.lectures {
        if !l.etat.lu {
            ecarts.push(Constat::new("lecteur-illisible", format!("Le lecteur « {} » n'a pas pu lire : {}", l.etat.mode, l.etat.message.clone().unwrap_or_default())));
        }
        moteurs.extend(l.moteurs.into_iter().map(|m| (l.etat.mode.clone(), m)));
        unites.extend(l.unites);
        etats_lecteurs.push(l.etat);
    }

    // --- Les moteurs ---
    // Un port publié par Docker est tenu, vu de l'hôte, par `docker.service` : le lecteur systemd le rend donc
    // lui aussi. Une unité qui est le moteur d'un autre mode ne réclame aucune écoute : elles reviennent aux
    // unités de ce mode (ou sortent en port non réclamé, avec le nom du moteur, si ce mode ne les rend pas).
    for u in unites.iter_mut() {
        let nom = u.lue.id.rsplit(':').next().unwrap_or(&u.lue.id).to_string();
        if moteurs.iter().any(|(mode, m)| *mode != u.mode && (motif(m, &u.lue.id) || motif(m, &nom))) {
            u.lue.ecoutes.clear();
        }
    }

    // --- Les apps : un sous-dossier direct d'une racine ---
    let mut dossiers_de: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for (nom, dossier) in &lu.dossiers {
        dossiers_de.entry(nom.clone()).or_default().push(dossier.clone());
    }
    // À quelle app revient chaque unité : celle sous laquelle tombent ses chemins.
    let mut app_de: Vec<Option<String>> = Vec::new();
    for u in &unites {
        let apps: BTreeSet<&String> = dossiers_de.iter().filter(|(_, ds)| ds.iter().any(|d| u.lue.chemins.iter().any(|c| sous(c, d)))).map(|(nom, _)| nom).collect();
        if apps.len() > 1 {
            let noms: Vec<&str> = apps.iter().map(|s| s.as_str()).collect();
            ecarts.push(Constat::new("unite-entre-deux-apps", format!("L'unité {} ({}) a du code sous plusieurs apps ({}) : elle n'est rattachée à aucune.", u.lue.id, u.mode, noms.join(", "))));
            app_de.push(None);
        } else {
            app_de.push(apps.into_iter().next().cloned());
        }
    }

    // --- Les routes : une adresse par (routeur, nom d'hôte) ---
    let middleware_portier = r.portier.as_ref().map(|p| p.middleware.as_str());
    let mut adresses_de: HashMap<usize, Vec<Adresse>> = HashMap::new();
    let mut orphelines: Vec<Adresse> = Vec::new();
    let mut constats_de: HashMap<usize, Vec<Constat>> = HashMap::new();
    // Ce que veulent dire les points d'entrée d'une route sur cette machine (`tailnet`, `public`, `local`…).
    let exposition_de = |route: &traefik::Route| -> Vec<String> {
        let mut exposition: Vec<String> = Vec::new();
        for p in &route.points_entree {
            let sens = r.points_entree.get(p).cloned().unwrap_or_else(|| p.clone());
            if !exposition.contains(&sens) {
                exposition.push(sens);
            }
        }
        exposition
    };
    for route in &routes {
        // Une route interne est servie par le Traefik qui vient de répondre à lookout : elle répond si elle est active.
        let cibles: Vec<Cible> = route.cibles.iter().map(|c| Cible { adresse: c.clone(), repond: if route.interne { route.actif } else { lu.repondent.contains(c) } }).collect();
        // L'unité qui tient une des cibles : une écoute observée d'abord, déclarée sinon.
        let tient = |source: Source| unites.iter().position(|u| u.lue.ecoutes.iter().any(|e| e.source == source && route.cibles.iter().any(|c| outils::repond_pour(&e.adresse, c))));
        let proprietaire = if route.interne {
            // L'unité qui tient le point d'entrée, c'est-à-dire Traefik : celle, unique, qui a ce port ouvert. Dans
            // un conteneur, l'adresse du point d'entrée est celle du conteneur (`:443`) : seul le port se compare.
            let tiennent: Vec<usize> = (0..unites.len())
                .filter(|i| unites[*i].lue.ecoutes.iter().any(|e| e.source == Source::Observee && route.cibles.iter().any(|c| meme_port_et_adresse_compatible(&e.adresse, c))))
                .collect();
            if tiennent.len() == 1 { Some(tiennent[0]) } else { None }
        } else {
            tient(Source::Observee).or_else(|| tient(Source::Declaree))
        };
        let locale = !exposition_de(route).is_empty() && exposition_de(route).iter().all(|e| e == "local");
        let sur_la_route = middleware_portier.is_some_and(|m| route.middlewares.iter().any(|x| motif(m, x)));
        let noms: Vec<Option<String>> = if route.hotes.is_empty() { vec![None] } else { route.hotes.iter().cloned().map(Some).collect() };
        for hote in noms {
            let designation = hote.clone().unwrap_or_else(|| format!("la route {}", route.routeur));
            let info = hote.as_ref().and_then(|h| portier_lu.as_ref().and_then(|p| p.get(h)));
            let acces = if !sur_la_route {
                Acces::SansPortier
            } else {
                match info {
                    Some(i) if i.portail => Acces::Portail,
                    Some(i) if i.protegee => Acces::Protegee,
                    Some(_) => Acces::Ouverte,
                    None => Acces::Inconnu,
                }
            };
            let portier = middleware_portier.map(|_| Portier {
                sur_la_route,
                connue: info.map(|i| i.connue),
                protegee: info.map(|i| i.protegee),
                portail: info.is_some_and(|i| i.portail),
                invites: info.map(|i| i.membres.len() as u32),
                invitations: info.map(|i| i.invitations.len() as u32),
            });
            let exposition = exposition_de(route);
            let a = Adresse {
                hote,
                regle: route.regle.clone(),
                protocole: route.protocole.clone(),
                routeur: route.routeur.clone(),
                points_entree: route.points_entree.clone(),
                exposition,
                repond: cibles.iter().any(|c| c.repond),
                cibles: cibles.clone(),
                acces,
                portier,
            };
            let mut constats = Vec::new();
            if !route.actif || !route.erreurs.is_empty() {
                constats.push(Constat::new("route-en-erreur", format!("{designation} : Traefik refuse la route {} ({}).", route.routeur, if route.erreurs.is_empty() { "désactivée".to_string() } else { route.erreurs.join(" ; ") })));
            } else if route.interne {
                // Rien à sonder : sa cible est Traefik.
            } else if cibles.is_empty() {
                constats.push(Constat::new("route-sans-cible", format!("{designation} : la route {} n'a aucune cible.", route.routeur)));
            } else if !a.repond {
                constats.push(Constat::new("cible-muette", format!("{designation} : la cible {} ne répond pas.", route.cibles.join(", "))));
            }
            // « Protégée » ne vaut que si portier est sur la route. Le portail, lui, fait sa propre connexion.
            // Un point d'entrée « local » ne se joint que de la machine : portier n'a rien à y garder.
            if middleware_portier.is_some() && route.protocole == "http" && !sur_la_route && !locale && !info.is_some_and(|i| i.portail) {
                constats.push(Constat::new("servie-sans-portier", format!("{designation} est servie sans passer par portier : ce que portier en dit ne vaut rien.")));
            }
            match proprietaire {
                Some(i) => {
                    adresses_de.entry(i).or_default().push(a);
                    constats_de.entry(i).or_default().extend(constats);
                }
                None => {
                    if route.actif && !cibles.is_empty() && !route.interne {
                        constats.push(Constat::new("route-sans-unite", format!("{designation} : la cible {} n'appartient à aucune unité connue.", route.cibles.join(", "))));
                    }
                    ecarts.extend(constats);
                    orphelines.push(a);
                }
            }
        }
    }

    // --- Les ports ouverts hors boucle locale ---
    let mut directes_de: HashMap<usize, Vec<Directe>> = HashMap::new();
    let mut ports: Vec<Port> = Vec::new();
    for e in &ecoutes {
        if outils::boucle_locale(&e.ip) {
            continue;
        }
        let adresse = e.adresse();
        let proprietaire = unites.iter().position(|u| u.lue.ecoutes.iter().any(|x| x.source == Source::Observee && outils::adresse(&x.adresse) == Some((e.ip.clone(), e.port))));
        // Un port ouvert hors boucle locale se joint sans passer par Traefik, même si Traefik le vise aussi :
        // il est toujours donné comme adresse directe.
        match proprietaire {
            Some(i) if app_de[i].is_some() => directes_de.entry(i).or_default().push(Directe { adresse, unite: unites[i].lue.id.clone() }),
            _ if systeme(e.feuille()) => {}
            Some(i) => directes_de.entry(i).or_default().push(Directe { adresse, unite: unites[i].lue.id.clone() }),
            None => {
                let moteur = e.feuille().and_then(|f| moteurs.iter().find(|(_, m)| motif(m, f)).map(|(mode, _)| mode.clone()));
                let tenu_par = match (e.feuille(), moteur) {
                    (Some(f), Some(mode)) => Some(format!("{f} (moteur du mode « {mode} »)")),
                    (f, _) => f.map(str::to_string),
                };
                ecarts.push(Constat::new("port-non-reclame", format!("Le port {adresse} est ouvert hors boucle locale et personne ne le réclame{}.", tenu_par.as_ref().map(|t| format!(" (tenu par {t})")).unwrap_or_default())));
                ports.push(Port { adresse, tenu_par });
            }
        }
    }

    // --- L'assemblage, app par app ---
    let mut apps: Vec<App> = Vec::new();
    for (nom, dossiers) in &dossiers_de {
        let indices: Vec<usize> = (0..unites.len()).filter(|i| app_de[*i].as_ref() == Some(nom)).collect();
        let les_clones: Vec<Clone> = dossiers.iter().flat_map(|d| lu.clones.get(d).cloned().unwrap_or_default()).collect();
        let (mut les_ecarts, mut faits) = (Vec::new(), Vec::new());
        let (mut adresses, mut directes) = (Vec::new(), Vec::new());
        for i in &indices {
            let u = &unites[*i];
            adresses.extend(adresses_de.remove(i).unwrap_or_default());
            directes.extend(directes_de.remove(i).unwrap_or_default());
            les_ecarts.extend(constats_de.remove(i).unwrap_or_default());
            if u.lue.etat == Etat::EnEchec {
                les_ecarts.push(Constat::new("unite-en-echec", format!("L'unité {} est en échec{}.", u.lue.id, u.lue.detail.as_ref().map(|d| format!(" : {d}")).unwrap_or_default())));
            }
            if u.lue.sante == Some(Sante::Ko) {
                les_ecarts.push(Constat::new("unite-en-mauvaise-sante", format!("L'unité {} tourne mais se dit en mauvaise santé.", u.lue.id)));
            }
            // Ce qui tourne est-il ce qui est dans le clone ?
            let clone = les_clones.iter().filter(|c| u.lue.chemins.iter().any(|x| sous(x, Path::new(&c.dossier)))).max_by_key(|c| c.dossier.len());
            if let (Some(c), Etat::EnMarche) = (clone, u.lue.etat) {
                match (&u.lue.revision, &u.lue.depuis, &c.change_le) {
                    (Some(rev), _, _) => {
                        if !(rev.starts_with(&c.commit) || c.commit.starts_with(rev.as_str())) {
                            les_ecarts.push(Constat::new("revision-differente", format!("L'unité {} tourne au commit {rev}, le clone {} est au commit {}.", u.lue.id, c.dossier, c.commit)));
                        }
                    }
                    (None, Some(depuis), Some(change)) => {
                        if let (Some(d), Some(ch)) = (outils::lire_date(depuis), outils::lire_date(change))
                            && ch > d + chrono::Duration::seconds(5)
                        {
                            les_ecarts.push(Constat::new("clone-plus-recent", format!("Le clone {} a changé de commit après le démarrage de l'unité {} : ce qui tourne n'est peut-être pas ce commit.", c.dossier, u.lue.id)));
                        }
                    }
                    _ => {}
                }
            }
        }
        if indices.is_empty() {
            faits.push(Constat::new("rien-ne-tourne", "Aucune unité ne tourne depuis ce dossier."));
        } else if !indices.iter().any(|i| unites[*i].lue.etat == Etat::EnMarche) {
            faits.push(Constat::new("tout-est-arrete", "Aucune unité de cette app n'est en marche."));
        }
        for c in &les_clones {
            if c.modifications.is_some_and(|n| n > 0) {
                faits.push(Constat::new("modifications-locales", format!("Le clone {} a {} fichier(s) modifié(s) sur place.", c.dossier, c.modifications.unwrap_or(0))));
            }
        }
        apps.push(App {
            nom: nom.clone(),
            dossiers: dossiers.iter().map(|d| d.display().to_string()).collect(),
            clones: les_clones,
            unites: indices.iter().map(|i| unites[*i].clone()).collect(),
            adresses,
            directes,
            ecarts: les_ecarts,
            faits,
        });
    }

    // --- Ce qui est servi ou exposé sans venir d'une racine ---
    let mut hors_racine: Vec<HorsRacine> = Vec::new();
    for (i, u) in unites.iter().enumerate() {
        let (adresses, directes) = (adresses_de.remove(&i).unwrap_or_default(), directes_de.remove(&i).unwrap_or_default());
        ecarts.extend(constats_de.remove(&i).unwrap_or_default());
        if !adresses.is_empty() || !directes.is_empty() {
            hors_racine.push(HorsRacine { unite: u.clone(), adresses, directes });
        }
    }

    Rapport {
        machine: r.machine.clone(),
        lu_le: outils::maintenant(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        apps,
        routes_orphelines: orphelines,
        hors_racine,
        ports,
        lecteurs: etats_lecteurs,
        sources,
        ecarts,
    }
}

pub async fn observer(r: &Reglages) -> Rapport {
    let lu = lire(r).await;
    recouper(r, lu)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lecteurs::Lecture;

    fn reglages(portier: bool) -> Reglages {
        let texte = format!(
            "machine = \"essai\"\nracines = [\"/prod\"]\nsocket = \"/tmp/x.sock\"\nsysteme = [\"ssh.socket\", \"traefik.service\"]\n[traefik]\napi = \"http://127.0.0.1:1\"\n[points_entree]\ntailnet = \"tailnet\"\ntunnel = \"public\"\n{}",
            if portier { "[portier]\nsocket = \"/tmp/p.sock\"\n" } else { "" }
        );
        toml::from_str(&texte).unwrap()
    }

    fn unite(id: &str, etat: Etat, ecoutes: &[&str], chemins: &[&str]) -> Unite {
        Unite {
            mode: "systemd".into(),
            lue: UniteLue {
                id: id.into(),
                etat,
                sante: None,
                depuis: Some("2026-11-29T22:00:00+01:00".into()),
                ecoutes: ecoutes.iter().map(|a| Ecoute { adresse: a.to_string(), source: Source::Observee }).collect(),
                chemins: chemins.iter().map(|c| c.to_string()).collect(),
                revision: None,
                version: None,
                detail: None,
            },
        }
    }

    fn route(nom: &str, hote: &str, entree: &str, cible: &str, middlewares: &[&str]) -> traefik::Route {
        traefik::Route {
            routeur: format!("{nom}@file"),
            protocole: "http".into(),
            regle: format!("Host(`{hote}`)"),
            hotes: vec![hote.into()],
            points_entree: vec![entree.into()],
            middlewares: middlewares.iter().map(|m| m.to_string()).collect(),
            actif: true,
            erreurs: vec![],
            cibles: vec![cible.into()],
            interne: false,
        }
    }

    fn ecoute(ip: &str, port: u16, groupe: &str) -> ports::Ecoute {
        ports::Ecoute { ip: ip.into(), port, groupe: Some(groupe.into()) }
    }

    fn clone(dossier: &str, commit: &str, change_le: &str) -> Clone {
        Clone { dossier: dossier.into(), commit: commit.into(), date: None, branche: Some("main".into()), retard: Some(0), fetch: None, change_le: Some(change_le.into()), modifications: Some(0) }
    }

    fn lu(unites: Vec<Unite>, routes: Vec<traefik::Route>, ecoutes: Vec<ports::Ecoute>, dossiers: &[&str]) -> Lu {
        let repondent = routes.iter().flat_map(|r| r.cibles.iter().cloned()).collect();
        Lu {
            routes: Ok(routes),
            traefik_regle: true,
            ecoutes: Ok(ecoutes),
            lectures: vec![Lecture { etat: EtatLecteur { mode: "systemd".into(), present: true, lu: true, message: None, unites: unites.len(), duree_ms: 1 }, moteurs: vec![], unites }],
            dossiers: dossiers.iter().map(|d| (d.to_string(), PathBuf::from(format!("/prod/{d}")))).collect(),
            racines_illisibles: vec![],
            clones: HashMap::new(),
            repondent,
            portier: None,
        }
    }

    fn genres(constats: &[Constat]) -> Vec<&str> {
        constats.iter().map(|c| c.genre.as_str()).collect()
    }

    fn hote_portier(connue: bool, protegee: bool, portail: bool) -> portier::Hote {
        portier::Hote { hote: String::new(), connue, protegee, portail, membres: vec![], invitations: vec![] }
    }

    #[test]
    fn une_app_saine() {
        let mut l = lu(
            vec![unite("offer42.service", Etat::EnMarche, &["127.0.0.1:3142"], &["/usr/bin/node", "/prod/offer42/repo/server"])],
            vec![route("offer42", "offer.exemple.test", "tailnet", "127.0.0.1:3142", &["portier@file"])],
            vec![ecoute("127.0.0.1", 3142, "/app.slice/offer42.service"), ecoute("0.0.0.0", 22, "/system.slice/ssh.socket")],
            &["offer42"],
        );
        l.clones.insert(PathBuf::from("/prod/offer42"), vec![clone("/prod/offer42/repo", "09155eb", "2026-11-29T21:00:00+01:00")]);
        l.portier = Some(Ok(HashMap::from([("offer.exemple.test".to_string(), hote_portier(true, true, false))])));
        let r = recouper(&reglages(true), l);
        assert_eq!(r.apps.len(), 1);
        let a = &r.apps[0];
        assert_eq!(a.unites.len(), 1);
        assert_eq!(a.adresses.len(), 1);
        assert_eq!(a.adresses[0].acces, Acces::Protegee);
        assert_eq!(a.adresses[0].exposition, ["tailnet"]);
        assert!(a.adresses[0].repond);
        assert!(a.ecarts.is_empty(), "{:?}", a.ecarts);
        assert!(a.faits.is_empty());
        // ssh.socket est rangé « système » : ni port non réclamé, ni écart.
        assert!(r.ports.is_empty() && r.ecarts.is_empty(), "{:?}", r.ecarts);
        assert!(r.routes_orphelines.is_empty() && r.hors_racine.is_empty());
    }

    #[test]
    fn protegee_ne_vaut_que_si_portier_est_sur_la_route() {
        let unites = vec![unite("a.service", Etat::EnMarche, &["127.0.0.1:3000"], &["/prod/a/repo"])];
        let ecoutes = vec![ecoute("127.0.0.1", 3000, "/a.service")];
        // portier dit « protégée », mais le middleware n'est pas sur la route.
        let mut l = lu(unites.clone(), vec![route("a", "a.exemple.test", "tunnel", "127.0.0.1:3000", &[])], ecoutes.clone(), &["a"]);
        l.portier = Some(Ok(HashMap::from([("a.exemple.test".to_string(), hote_portier(true, true, false))])));
        let r = recouper(&reglages(true), l);
        assert_eq!(r.apps[0].adresses[0].acces, Acces::SansPortier);
        assert_eq!(r.apps[0].adresses[0].exposition, ["public"]);
        assert_eq!(genres(&r.apps[0].ecarts), ["servie-sans-portier"]);
        // Le portail fait sa propre connexion : il n'est pas un écart.
        let mut l = lu(unites.clone(), vec![route("a", "auth.exemple.test", "tunnel", "127.0.0.1:3000", &[])], ecoutes.clone(), &["a"]);
        l.portier = Some(Ok(HashMap::from([("auth.exemple.test".to_string(), hote_portier(true, false, true))])));
        assert!(recouper(&reglages(true), l).apps[0].ecarts.is_empty());
        // Sur la route, ouverte à tous : c'est « ouverte », sans écart.
        let mut l = lu(unites.clone(), vec![route("a", "a.exemple.test", "tunnel", "127.0.0.1:3000", &["portier@file"])], ecoutes.clone(), &["a"]);
        l.portier = Some(Ok(HashMap::from([("a.exemple.test".to_string(), hote_portier(false, false, false))])));
        let r = recouper(&reglages(true), l);
        assert_eq!(r.apps[0].adresses[0].acces, Acces::Ouverte);
        assert_eq!(r.apps[0].adresses[0].portier.as_ref().unwrap().connue, Some(false));
        assert!(r.apps[0].ecarts.is_empty());
        // portier illisible : l'accès est « inconnu », jamais supposé.
        let mut l = lu(unites.clone(), vec![route("a", "a.exemple.test", "tunnel", "127.0.0.1:3000", &["portier@file"])], ecoutes.clone(), &["a"]);
        l.portier = Some(Err("socket fermé".into()));
        let r = recouper(&reglages(true), l);
        assert_eq!(r.apps[0].adresses[0].acces, Acces::Inconnu);
        assert_eq!(genres(&r.ecarts), ["portier-illisible"]);
        // Sans portier sur la machine : pas d'écart, pas de bloc portier.
        let l = lu(unites, vec![route("a", "a.exemple.test", "tunnel", "127.0.0.1:3000", &[])], ecoutes, &["a"]);
        let r = recouper(&reglages(false), l);
        assert!(r.apps[0].ecarts.is_empty() && r.apps[0].adresses[0].portier.is_none());
    }

    #[test]
    fn routes_qui_clochent() {
        let unites = vec![unite("a.service", Etat::EnMarche, &["127.0.0.1:3000"], &["/prod/a/repo"])];
        let mut muette = lu(unites.clone(), vec![route("a", "a.exemple.test", "tailnet", "127.0.0.1:3000", &[])], vec![], &["a"]);
        muette.repondent.clear();
        let r = recouper(&reglages(false), muette);
        assert_eq!(genres(&r.apps[0].ecarts), ["cible-muette"]);
        assert!(!r.apps[0].adresses[0].repond);

        // Une route vers une cible que personne ne tient.
        let r = recouper(&reglages(false), lu(unites.clone(), vec![route("x", "x.exemple.test", "tailnet", "127.0.0.1:9999", &[])], vec![], &["a"]));
        assert_eq!(r.routes_orphelines.len(), 1);
        assert_eq!(genres(&r.ecarts), ["route-sans-unite"]);
        assert!(r.apps[0].adresses.is_empty());

        // Une route que Traefik refuse.
        let mut cassee = route("a", "a.exemple.test", "tailnet", "127.0.0.1:3000", &[]);
        cassee.actif = false;
        cassee.erreurs = vec!["the service \"a@file\" does not exist".into()];
        cassee.cibles.clear();
        let r = recouper(&reglages(false), lu(unites, vec![cassee], vec![], &["a"]));
        assert_eq!(genres(&r.ecarts), ["route-en-erreur"]);
    }

    #[test]
    fn ports_ouverts() {
        let unites = vec![
            unite("front.service", Etat::EnMarche, &["100.64.0.1:8765", "127.0.0.1:8765"], &["/prod/aw/bin/aw"]),
            unite("jeu.service", Etat::EnMarche, &["0.0.0.0:47984"], &["/usr/bin/jeu"]),
        ];
        let ecoutes = vec![
            ecoute("100.64.0.1", 8765, "/front.service"),
            ecoute("127.0.0.1", 8765, "/front.service"),
            ecoute("0.0.0.0", 47984, "/jeu.service"),
            ecoute("100.64.0.1", 443, "/system.slice/traefik.service"),
            ecoute("0.0.0.0", 5555, "/user@1001.service/app.slice/mystere.service"),
            ecoute("127.0.0.1", 6000, "/session-6.scope"),
        ];
        let r = recouper(&reglages(false), lu(unites, vec![], ecoutes, &["aw"]));
        // Une unité d'une app qui tient un port hors boucle locale : une adresse directe.
        assert_eq!(r.apps[0].directes.len(), 1);
        assert_eq!(r.apps[0].directes[0].adresse, "100.64.0.1:8765");
        // Une unité connue, hors de toute racine, qui tient un port : hors racine.
        assert_eq!(r.hors_racine.len(), 1);
        assert_eq!(r.hors_racine[0].unite.lue.id, "jeu.service");
        // Un port que personne ne réclame : un écart, avec le groupe qui le tient. La boucle locale est ignorée.
        assert_eq!(r.ports.len(), 1);
        assert_eq!(r.ports[0].adresse, "0.0.0.0:5555");
        assert_eq!(r.ports[0].tenu_par.as_deref(), Some("mystere.service"));
        assert_eq!(genres(&r.ecarts), ["port-non-reclame"]);
    }

    #[test]
    fn un_port_ouvert_reste_une_adresse_directe_meme_servi_par_traefik() {
        // Traefik vise l'adresse Tailscale du service : on le joint aussi sans passer par Traefik, donc sans portier.
        let unites = vec![unite("front.service", Etat::EnMarche, &["100.64.0.1:8765"], &["/prod/aw/bin/aw"])];
        let r = recouper(&reglages(false), lu(unites, vec![route("aw", "agent.exemple.test", "tunnel", "100.64.0.1:8765", &[])], vec![ecoute("100.64.0.1", 8765, "/front.service")], &["aw"]));
        assert_eq!(r.apps[0].directes.len(), 1);
        assert_eq!(r.apps[0].adresses.len(), 1);
        // Une cible sur la boucle locale ne se joint que par Traefik : pas d'adresse directe.
        let unites = vec![unite("a.service", Etat::EnMarche, &["127.0.0.1:3000"], &["/prod/aw/x"])];
        let r = recouper(&reglages(false), lu(unites, vec![route("a", "a.exemple.test", "tunnel", "127.0.0.1:3000", &[])], vec![ecoute("127.0.0.1", 3000, "/a.service")], &["aw"]));
        assert!(r.apps[0].directes.is_empty());
    }

    #[test]
    fn une_route_vers_l_api_de_traefik_est_une_vraie_adresse() {
        let traefik_unite = || unite("traefik", Etat::EnMarche, &["100.64.0.1:443", "127.0.0.1:8099"], &["/prod/traefik/compose"]);
        let caddy = || {
            let mut u = unite("caddy", Etat::EnMarche, &[], &["/prod/site/repo"]);
            u.lue.ecoutes = vec![Ecoute { adresse: "172.30.0.14:443".into(), source: Source::Declaree }];
            u
        };
        let interne = |nom: &str, hote: &str, entree: &str, adresse: &str, middlewares: &[&str]| {
            let mut x = route(nom, hote, entree, adresse, middlewares);
            x.interne = true;
            x
        };
        // Le tableau de bord, protégé : rattaché à l'unité qui tient le point d'entrée, sans écart. Dans un
        // conteneur, Traefik donne `:443` : seul le port se compare, et une écoute seulement déclarée ne compte pas.
        let mut l = lu(vec![caddy(), traefik_unite()], vec![interne("dashboard", "traefik.exemple.test", "tailnet", "0.0.0.0:443", &["portier@file"])], vec![], &["traefik", "site"]);
        l.repondent.clear();
        l.portier = Some(Ok(HashMap::from([("traefik.exemple.test".to_string(), hote_portier(true, true, false))])));
        let r = recouper(&reglages(true), l);
        let app = r.apps.iter().find(|a| a.nom == "traefik").unwrap();
        assert_eq!(app.adresses.len(), 1);
        assert_eq!((app.adresses[0].acces, app.adresses[0].repond), (Acces::Protegee, true));
        assert!(app.ecarts.is_empty() && r.ecarts.is_empty(), "{:?} {:?}", app.ecarts, r.ecarts);
        // Le middleware saute : l'écart sonne, ce qui était le trou.
        let mut l = lu(vec![traefik_unite()], vec![interne("dashboard", "traefik.exemple.test", "tailnet", "0.0.0.0:443", &[])], vec![], &["traefik"]);
        l.portier = Some(Ok(HashMap::new()));
        assert_eq!(genres(&recouper(&reglages(true), l).apps[0].ecarts), ["servie-sans-portier"]);
        // L'API réservée à la machine (point d'entrée « local ») : listée, sans écart de portier.
        let mut reglages_locaux = reglages(true);
        reglages_locaux.points_entree.insert("lookout".into(), "local".into());
        let mut sans_hote = interne("lookout", "x", "lookout", "127.0.0.1:8099", &[]);
        sans_hote.hotes.clear();
        let mut l = lu(vec![traefik_unite()], vec![sans_hote.clone()], vec![], &["traefik"]);
        l.portier = Some(Ok(HashMap::new()));
        let r = recouper(&reglages_locaux, l);
        assert_eq!(r.apps[0].adresses[0].exposition, ["local"]);
        assert!(r.apps[0].ecarts.is_empty(), "{:?}", r.apps[0].ecarts);
        // Personne ne tient le point d'entrée (ou deux unités) : la route sort à part, sans faux écart.
        let mut l = lu(vec![], vec![sans_hote], vec![], &[]);
        l.portier = Some(Ok(HashMap::new()));
        let r = recouper(&reglages_locaux, l);
        assert_eq!(r.routes_orphelines.len(), 1);
        assert!(r.ecarts.is_empty(), "{:?}", r.ecarts);
    }

    #[test]
    fn ce_qui_tourne_et_ce_qui_est_dans_le_clone() {
        // systemd ne connaît pas le commit : le clone a bougé après le démarrage.
        let mut l = lu(vec![unite("a.service", Etat::EnMarche, &[], &["/prod/a/repo/server"])], vec![], vec![], &["a"]);
        l.clones.insert(PathBuf::from("/prod/a"), vec![clone("/prod/a/repo", "d33ef55", "2026-11-29T23:04:49+01:00")]);
        assert_eq!(genres(&recouper(&reglages(false), l).apps[0].ecarts), ["clone-plus-recent"]);
        // Le mode connaît le commit qui tourne, et ce n'est pas celui du clone.
        let mut u = unite("web-1", Etat::EnMarche, &[], &["/prod/a/repo"]);
        u.lue.revision = Some("4f2a91c0aa".into());
        let mut l = lu(vec![u.clone()], vec![], vec![], &["a"]);
        l.clones.insert(PathBuf::from("/prod/a"), vec![clone("/prod/a/repo", "d33ef55", "2026-11-29T23:04:49+01:00")]);
        assert_eq!(genres(&recouper(&reglages(false), l).apps[0].ecarts), ["revision-differente"]);
        // Même commit, en long d'un côté et en court de l'autre : rien.
        let mut l = lu(vec![u], vec![], vec![], &["a"]);
        l.clones.insert(PathBuf::from("/prod/a"), vec![clone("/prod/a/repo", "4f2a91c", "2026-11-29T23:04:49+01:00")]);
        assert!(recouper(&reglages(false), l).apps[0].ecarts.is_empty());
    }

    #[test]
    fn faits_et_unites_mal_rangees() {
        let unites = vec![
            unite("b.service", Etat::Arretee, &[], &["/prod/b/repo"]),
            unite("c.service", Etat::EnEchec, &[], &["/prod/c/repo"]),
            unite("double.service", Etat::EnMarche, &[], &["/prod/b/repo/x", "/prod/c/repo/y"]),
            // /prod/abc n'est pas sous /prod/a : pas de rattachement par simple préfixe de texte.
            unite("abc.service", Etat::EnMarche, &[], &["/prod/abc/x"]),
        ];
        let r = recouper(&reglages(false), lu(unites, vec![], vec![], &["a", "b", "c"]));
        let app = |nom: &str| r.apps.iter().find(|a| a.nom == nom).unwrap();
        assert_eq!(genres(&app("a").faits), ["rien-ne-tourne"]);
        assert!(app("a").unites.is_empty());
        assert_eq!(genres(&app("b").faits), ["tout-est-arrete"]);
        assert_eq!(genres(&app("c").ecarts), ["unite-en-echec"]);
        assert_eq!(app("b").unites.len(), 1);
        assert_eq!(genres(&r.ecarts), ["unite-entre-deux-apps"]);
    }

    #[test]
    fn une_source_illisible_se_voit() {
        let mut l = lu(vec![], vec![], vec![], &["a"]);
        l.routes = Err("connexion refusée".into());
        l.ecoutes = Err("ss : introuvable".into());
        l.lectures = vec![Lecture { etat: EtatLecteur { mode: "docker".into(), present: true, lu: false, message: Some("réponse hors contrat".into()), unites: 0, duree_ms: 3 }, moteurs: vec![], unites: vec![] }];
        l.racines_illisibles = vec!["/prod2 : Permission denied".into()];
        let r = recouper(&reglages(false), l);
        assert_eq!(genres(&r.ecarts), ["traefik-illisible", "ports-illisibles", "racine-illisible", "lecteur-illisible"]);
        assert_eq!(r.sources.traefik.etat, "illisible");
        assert_eq!(r.sources.portier.etat, "absent");
    }

    /// Le cas du Pi : `docker-proxy` vit dans le groupe de `docker.service`, donc le lecteur systemd rend les
    /// ports publiés par Docker, que le lecteur docker rend aussi pour le bon conteneur.
    #[test]
    fn les_ecoutes_d_un_moteur_reviennent_aux_unites_de_son_mode() {
        let moteur = unite("system:docker.service", Etat::EnMarche, &["100.64.0.1:443", "127.0.0.1:8099", "0.0.0.0:1883"], &["/usr/bin/dockerd"]);
        let mut traefik_c = unite("traefik", Etat::EnMarche, &["100.64.0.1:443", "127.0.0.1:8099"], &["/prod/traefik"]);
        traefik_c.mode = "docker".into();
        let mut mqtt = unite("mqtt", Etat::EnMarche, &["0.0.0.0:1883"], &["/prod/mqtt"]);
        mqtt.mode = "docker".into();
        let mut tableau = route("dashboard", "traefik.exemple.test", "tailnet", "0.0.0.0:443", &[]);
        tableau.interne = true;
        let lecture = |mode: &str, moteurs: &[&str], unites: Vec<Unite>| Lecture {
            etat: EtatLecteur { mode: mode.into(), present: true, lu: true, message: None, unites: unites.len(), duree_ms: 1 },
            moteurs: moteurs.iter().map(|m| m.to_string()).collect(),
            unites,
        };
        // Dans les deux ordres de lecture : le résultat ne dépend pas du lecteur qui passe en premier.
        for inverse in [false, true] {
            let mut l = lu(vec![], vec![tableau.clone()], vec![ecoute("100.64.0.1", 443, "/system.slice/docker.service"), ecoute("0.0.0.0", 1883, "/system.slice/docker.service")], &["traefik", "mqtt"]);
            l.lectures = vec![lecture("docker", &["docker.service", "docker-*.scope"], vec![traefik_c.clone(), mqtt.clone()]), lecture("systemd", &[], vec![moteur.clone()])];
            if inverse {
                l.lectures.reverse();
            }
            let r = recouper(&reglages(false), l);
            let app = |nom: &str| r.apps.iter().find(|a| a.nom == nom).unwrap();
            // La route du tableau de bord revient au conteneur traefik, seul à tenir le port 443.
            assert_eq!(app("traefik").adresses.len(), 1, "inverse={inverse}");
            assert!(r.routes_orphelines.is_empty(), "inverse={inverse}");
            // Les adresses directes vont aux conteneurs, pas à docker.service.
            assert_eq!(app("traefik").directes.iter().map(|d| d.unite.as_str()).collect::<Vec<_>>(), ["traefik"]);
            assert_eq!(app("mqtt").directes.iter().map(|d| (d.adresse.as_str(), d.unite.as_str())).collect::<Vec<_>>(), [("0.0.0.0:1883", "mqtt")]);
            assert!(r.hors_racine.is_empty() && r.ports.is_empty() && r.ecarts.is_empty(), "inverse={inverse} : {:?}", r.ecarts);
        }
    }

    #[test]
    fn un_port_tenu_par_le_moteur_d_un_mode() {
        let mut l = lu(vec![], vec![], vec![ecoute("0.0.0.0", 1883, "/system.slice/docker.service")], &[]);
        l.lectures[0].moteurs = vec!["docker.service".into(), "docker-*.scope".into()];
        let r = recouper(&reglages(false), l);
        assert_eq!(r.ports[0].tenu_par.as_deref(), Some("docker.service (moteur du mode « systemd »)"));
    }
}
