//! Les formes : ce qu'un lecteur rend (le contrat), et ce que lookout rend (le rapport).

use serde::{Deserialize, Serialize};

// --- Le contrat du lecteur ---------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Etat {
    EnMarche,
    Arretee,
    EnEchec,
    Redemarre,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Sante {
    Ok,
    Ko,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    /// Un port réellement ouvert.
    Observee,
    /// Ce que le mode de lancement annonce (les ports d'une image), sans l'avoir vu ouvert.
    Declaree,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Ecoute {
    /// `ip:port`, telle que le proxy la joint.
    pub adresse: String,
    pub source: Source,
}

/// Pour serde, un champ `Option` absent vaut `None`. Le contrat veut le champ présent, quitte à valoir `null` :
/// un lecteur qui oublie un champ est hors contrat, il ne « sait » pas moins.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(d)
}

/// Une unité, telle qu'un lecteur la rend. Tous les champs sont obligatoires : ce qu'on ne sait pas vaut
/// `null` (ou une liste vide), on ne l'omet pas.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UniteLue {
    pub id: String,
    pub etat: Etat,
    #[serde(deserialize_with = "present")]
    pub sante: Option<Sante>,
    /// Depuis quand elle est dans cet état (RFC 3339), si le mode le sait.
    #[serde(deserialize_with = "present")]
    pub depuis: Option<String>,
    pub ecoutes: Vec<Ecoute>,
    /// D'où vient le code qui tourne : exécutable, dossier de travail, dossier du projet. Jamais les données.
    pub chemins: Vec<String>,
    /// Le commit qui tourne, quand le mode le sait.
    #[serde(deserialize_with = "present")]
    pub revision: Option<String>,
    /// Une désignation libre quand le code ne vient pas d'un dossier (une image).
    #[serde(deserialize_with = "present")]
    pub version: Option<String>,
    #[serde(deserialize_with = "present")]
    pub detail: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReponseLecteur {
    /// Motifs des unités de l'hôte qui servent de moteur à ce mode (`docker.service`, `docker-*.scope`).
    pub moteurs: Vec<String>,
    pub unites: Vec<UniteLue>,
}

// --- Le rapport --------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Unite {
    pub mode: String,
    #[serde(flatten)]
    pub lue: UniteLue,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Clone {
    pub dossier: String,
    pub commit: String,
    /// Date du commit (RFC 3339).
    pub date: Option<String>,
    pub branche: Option<String>,
    /// Commits de retard sur la branche suivie, **au dernier fetch**. `null` : pas de branche suivie.
    pub retard: Option<u32>,
    /// Quand le dernier fetch a eu lieu. lookout n'en fait jamais.
    pub fetch: Option<String>,
    /// Quand le clone a changé de commit pour la dernière fois.
    pub change_le: Option<String>,
    /// Nombre de fichiers suivis modifiés sur place.
    pub modifications: Option<u32>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Acces {
    /// portier est sur la route et dit « protégée ».
    Protegee,
    /// portier est sur la route et dit « ouverte à tous ».
    Ouverte,
    /// Le portail de portier lui-même.
    Portail,
    /// portier n'est pas sur la route : ce qu'il dit ne vaut rien.
    SansPortier,
    /// portier est sur la route mais n'a pas pu être lu, ou n'est pas réglé sur cette machine.
    Inconnu,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Portier {
    pub sur_la_route: bool,
    pub connue: Option<bool>,
    pub protegee: Option<bool>,
    pub portail: bool,
    pub invites: Option<u32>,
    pub invitations: Option<u32>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Cible {
    pub adresse: String,
    /// Une connexion TCP a abouti au moment de la lecture.
    pub repond: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Adresse {
    /// Le nom d'hôte servi ; `null` quand la règle n'en a pas.
    pub hote: Option<String>,
    pub regle: String,
    pub protocole: String,
    pub routeur: String,
    pub points_entree: Vec<String>,
    /// Ce que veulent dire ces points d'entrée sur cette machine (`tailnet`, `public`…).
    pub exposition: Vec<String>,
    pub cibles: Vec<Cible>,
    pub repond: bool,
    pub acces: Acces,
    pub portier: Option<Portier>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Directe {
    pub adresse: String,
    pub unite: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Constat {
    pub genre: String,
    pub texte: String,
}

impl Constat {
    pub fn new(genre: &str, texte: impl Into<String>) -> Self {
        Constat { genre: genre.to_string(), texte: texte.into() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct App {
    pub nom: String,
    pub dossiers: Vec<String>,
    pub clones: Vec<Clone>,
    pub unites: Vec<Unite>,
    pub adresses: Vec<Adresse>,
    /// Les ports ouverts hors boucle locale que tient une unité de l'app, sans passer par Traefik.
    pub directes: Vec<Directe>,
    /// Ce qui oppose deux observations : toujours anormal.
    pub ecarts: Vec<Constat>,
    /// Ce que seule l'intention permet de qualifier.
    pub faits: Vec<Constat>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct HorsRacine {
    pub unite: Unite,
    pub adresses: Vec<Adresse>,
    pub directes: Vec<Directe>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Port {
    pub adresse: String,
    /// Le groupe de processus qui tient le port, quand le système le dit.
    pub tenu_par: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct EtatLecteur {
    pub mode: String,
    pub present: bool,
    /// `false` : le lecteur n'a pas pu lire (ou a rendu une réponse hors contrat). Ses unités manquent alors.
    pub lu: bool,
    pub message: Option<String>,
    pub unites: usize,
    pub duree_ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct EtatSource {
    /// `ok`, `absent` (pas réglé sur cette machine) ou `illisible`.
    pub etat: String,
    pub message: Option<String>,
}

impl EtatSource {
    pub fn ok() -> Self {
        EtatSource { etat: "ok".into(), message: None }
    }
    pub fn absent() -> Self {
        EtatSource { etat: "absent".into(), message: None }
    }
    pub fn illisible(message: impl Into<String>) -> Self {
        EtatSource { etat: "illisible".into(), message: Some(message.into()) }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Sources {
    pub traefik: EtatSource,
    pub ports: EtatSource,
    pub portier: EtatSource,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Rapport {
    pub machine: String,
    pub lu_le: String,
    pub version: String,
    /// `complet`, `partiel` (le réseau n'est pas fermé aux lecteurs) ou `sans`.
    pub bac_a_sable: String,
    pub apps: Vec<App>,
    /// Les routes dont la cible n'appartient à aucune unité connue.
    pub routes_orphelines: Vec<Adresse>,
    /// Les unités servies ou exposées dont le code ne vient d'aucune racine de production.
    pub hors_racine: Vec<HorsRacine>,
    /// Les ports ouverts hors boucle locale que personne ne réclame.
    pub ports: Vec<Port>,
    pub lecteurs: Vec<EtatLecteur>,
    pub sources: Sources,
    pub ecarts: Vec<Constat>,
}
