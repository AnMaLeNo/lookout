//! Les routes, lues dans l'API de Traefik : c'est la seule source des adresses.
//!
//! `serverStatus` n'est pas lu : sans sonde de santé réglée, Traefik marque `UP` une cible morte. C'est
//! lookout qui teste les cibles.

use crate::http::{self, Vers};
use crate::reglages;
use base64::Engine;
use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    /// `offer42@file`
    pub routeur: String,
    pub protocole: String,
    pub regle: String,
    pub hotes: Vec<String>,
    pub points_entree: Vec<String>,
    /// Ceux du routeur et ceux hérités de ses points d'entrée.
    pub middlewares: Vec<String>,
    pub actif: bool,
    pub erreurs: Vec<String>,
    /// `ip:port`. Pour une route interne : les adresses de ses points d'entrée, telles que Traefik les donne.
    pub cibles: Vec<String>,
    /// La route est servie par Traefik lui-même (son API, son tableau de bord) : elle n'a pas d'autre cible que lui.
    pub interne: bool,
}

/// Les noms d'hôte d'une règle : ``Host(`a`) || Host(`b`, `c`)``, ``HostSNI(`d`)``. `*` n'en est pas un.
pub fn hotes(regle: &str) -> Vec<String> {
    let appel = regex::Regex::new(r"\bHost(?:SNI)?\(([^)]*)\)").unwrap();
    let nom = regex::Regex::new(r"`([^`]+)`").unwrap();
    let mut hotes = Vec::new();
    for a in appel.captures_iter(regle) {
        for n in nom.captures_iter(&a[1]) {
            let h = n[1].to_lowercase();
            if h != "*" && !hotes.contains(&h) {
                hotes.push(h);
            }
        }
    }
    hotes
}

/// `http://127.0.0.1:3142/x` -> `127.0.0.1:3142` ; `https://app` -> `app:443`.
pub fn cible(url: &str) -> Option<String> {
    let (schema, reste) = url.split_once("://").unwrap_or(("", url));
    let hote = reste.split(['/', '?']).next()?;
    if hote.is_empty() {
        return None;
    }
    let avec_port = if hote.starts_with('[') { hote.contains("]:") } else { hote.contains(':') };
    Some(if avec_port { hote.to_string() } else { format!("{hote}:{}", if schema == "https" { 443 } else { 80 }) })
}

fn textes(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// L'adresse d'un point d'entrée, en `ip:port` : `:8080` -> `0.0.0.0:8080`, `100.64.0.1:443/tcp` -> `100.64.0.1:443`.
pub fn adresse_entree(adresse: &str) -> String {
    let a = adresse.split('/').next().unwrap_or(adresse);
    if a.starts_with(':') { format!("0.0.0.0{a}") } else { a.to_string() }
}

/// Assemble les routes à partir des réponses de l'API (`/api/<protocole>/routers`, `/services` et `/api/entrypoints`).
pub fn assembler(protocole: &str, routeurs: &Value, services: &Value, entrees: &Value) -> Vec<Route> {
    let adresse_de: HashMap<&str, String> = entrees.as_array().into_iter().flatten().filter_map(|e| Some((e["name"].as_str()?, adresse_entree(e["address"].as_str()?)))).collect();
    let mut cibles_de: HashMap<String, Vec<String>> = HashMap::new();
    for s in services.as_array().into_iter().flatten() {
        let Some(nom) = s["name"].as_str() else { continue };
        let serveurs = s["loadBalancer"]["servers"].as_array().into_iter().flatten();
        let cibles = serveurs.filter_map(|x| x["url"].as_str().and_then(cible).or_else(|| x["address"].as_str().map(str::to_string))).collect();
        cibles_de.insert(nom.to_string(), cibles);
    }
    let mut routes = Vec::new();
    for r in routeurs.as_array().into_iter().flatten() {
        let (Some(nom), Some(fournisseur)) = (r["name"].as_str(), r["provider"].as_str()) else { continue };
        let service = r["service"].as_str().unwrap_or("");
        // Ce que Traefik fabrique de lui-même (la redirection d'un point d'entrée vers un autre) n'est pas une route.
        if fournisseur == "internal" {
            continue;
        }
        // Une route écrite par quelqu'un vers l'API ou le tableau de bord de Traefik est une vraie adresse : elle
        // montre toute la configuration du proxy. On la garde ; sa seule cible est Traefik lui-même.
        let interne = service.ends_with("@internal");
        let service = if service.contains('@') { service.to_string() } else { format!("{service}@{fournisseur}") };
        let regle = r["rule"].as_str().unwrap_or("").to_string();
        let points_entree = textes(&r["entryPoints"]);
        let cibles = if interne { points_entree.iter().filter_map(|p| adresse_de.get(p.as_str()).cloned()).collect() } else { cibles_de.get(&service).cloned().unwrap_or_default() };
        routes.push(Route {
            routeur: nom.to_string(),
            protocole: protocole.to_string(),
            hotes: hotes(&regle),
            regle,
            points_entree,
            middlewares: textes(&r["middlewares"]),
            actif: r["status"].as_str() == Some("enabled"),
            erreurs: textes(&r["error"]),
            cibles,
            interne,
        });
    }
    routes.sort_by(|a, b| a.routeur.cmp(&b.routeur));
    routes
}

pub async fn lire(r: &reglages::Traefik) -> Result<Vec<Route>, String> {
    let (hote, base) = http::decouper(&r.api)?;
    let mut entetes = Vec::new();
    if let Some(fichier) = &r.mot_de_passe {
        let secret = std::fs::read_to_string(fichier).map_err(|e| format!("{} : {e}", fichier.display()))?;
        entetes.push(("authorization", format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(secret.trim()))));
    }
    let lire = |chemin: String| {
        let (hote, entetes) = (hote.clone(), entetes.clone());
        async move {
            let q = http::requete(Vers::Tcp(&hote), "GET", &chemin, &entetes, None, Duration::from_secs(5)).await.map_err(|e| format!("API de Traefik : {e}"))?;
            if q.code != 200 {
                return Err(format!("API de Traefik : {chemin} répond {}", q.code));
            }
            serde_json::from_slice::<Value>(&q.corps).map_err(|e| format!("API de Traefik : {chemin} : {e}"))
        }
    };
    let entrees = lire(format!("{base}/api/entrypoints?per_page=100000")).await?;
    let mut routes = Vec::new();
    for protocole in ["http", "tcp"] {
        // L'API rend 100 éléments par page si on ne dit rien.
        let routeurs = lire(format!("{base}/api/{protocole}/routers?per_page=100000")).await?;
        let services = lire(format!("{base}/api/{protocole}/services?per_page=100000")).await?;
        routes.extend(assembler(protocole, &routeurs, &services, &entrees));
    }
    Ok(routes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn noms_d_hote() {
        assert_eq!(hotes("Host(`offer.exemple.test`)"), ["offer.exemple.test"]);
        assert_eq!(hotes("Host(`A.test`) && PathPrefix(`/api`)"), ["a.test"]);
        assert_eq!(hotes("Host(`a.test`) || Host(`b.test`, `c.test`)"), ["a.test", "b.test", "c.test"]);
        assert_eq!(hotes("HostSNI(`*`)"), Vec::<String>::new());
        assert_eq!(hotes("PathPrefix(`/x`)"), Vec::<String>::new());
        assert_eq!(hotes("HostRegexp(`^pr-.*$`)"), Vec::<String>::new());
    }

    #[test]
    fn cibles() {
        assert_eq!(cible("http://127.0.0.1:3142").as_deref(), Some("127.0.0.1:3142"));
        assert_eq!(cible("http://172.18.0.7:8420/").as_deref(), Some("172.18.0.7:8420"));
        assert_eq!(cible("https://app").as_deref(), Some("app:443"));
        assert_eq!(cible("http://app").as_deref(), Some("app:80"));
        assert_eq!(cible("http://[::1]:80").as_deref(), Some("[::1]:80"));
    }

    /// Les formes exactes rendues par un Traefik 3.8 (relevées le 2026-11-30).
    #[test]
    fn assemble() {
        let routeurs = json!([
            {"entryPoints": ["traefik"], "service": "api@internal", "rule": "PathPrefix(`/api`)", "status": "enabled", "name": "api@internal", "provider": "internal"},
            {"entryPoints": ["essai"], "middlewares": ["garde@file"], "service": "nexistepas", "rule": "Host(`casse.exemple.test`)",
             "error": ["the service \"nexistepas@file\" does not exist"], "status": "disabled", "name": "casse@file", "provider": "file"},
            {"entryPoints": ["essai"], "middlewares": ["garde@file"], "service": "offer42", "rule": "Host(`offer.exemple.test`)", "status": "enabled", "name": "offer42@file", "provider": "file"},
            {"entryPoints": ["local"], "service": "api@internal", "rule": "PathPrefix(`/`)", "status": "enabled", "name": "lookout@file", "provider": "file"}
        ]);
        let services = json!([
            {"status": "enabled", "name": "api@internal", "provider": "internal"},
            {"loadBalancer": {"servers": [{"url": "http://127.0.0.1:3142"}]}, "status": "enabled", "name": "offer42@file", "provider": "file",
             "serverStatus": {"http://127.0.0.1:3142": "UP"}}
        ]);
        let entrees = json!([{"address": "127.0.0.1:8099", "name": "local"}, {"address": ":443", "name": "essai"}, {"address": ":8080/tcp", "name": "traefik"}]);
        let routes = assembler("http", &routeurs, &services, &entrees);
        // La route interne fabriquée par Traefik est écartée ; celle que quelqu'un a écrite vers son API est gardée.
        assert_eq!(routes.len(), 3);
        assert_eq!(routes[0].routeur, "casse@file");
        assert!(!routes[0].actif);
        assert_eq!(routes[0].erreurs.len(), 1);
        assert!(routes[0].cibles.is_empty());
        assert_eq!(routes[1].routeur, "lookout@file");
        assert!(routes[1].interne && routes[1].actif);
        assert_eq!(routes[1].cibles, ["127.0.0.1:8099"]);
        assert_eq!(routes[2].hotes, ["offer.exemple.test"]);
        assert_eq!(routes[2].cibles, ["127.0.0.1:3142"]);
        assert_eq!(routes[2].middlewares, ["garde@file"]);
        assert!(!routes[2].interne);
        assert_eq!(adresse_entree(":443"), "0.0.0.0:443");
        assert_eq!(adresse_entree("100.64.0.1:443/tcp"), "100.64.0.1:443");

        let tcp = assembler("tcp", &json!([{"entryPoints": ["essai"], "service": "mqtt", "rule": "HostSNI(`*`)", "status": "enabled", "name": "mqtt@file", "provider": "file"}]),
            &json!([{"loadBalancer": {"servers": [{"address": "127.0.0.1:1883"}]}, "name": "mqtt@file", "provider": "file"}]), &json!([]));
        assert_eq!(tcp[0].cibles, ["127.0.0.1:1883"]);
        assert!(tcp[0].hotes.is_empty());
    }
}
