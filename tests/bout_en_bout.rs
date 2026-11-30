//! Le binaire, de bout en bout : la trousse refuse un mauvais lecteur, le bac à sable ferme vraiment, et le
//! rapport recoupe un faux Traefik, un faux portier, un vrai dépôt git et un vrai processus.

use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const LOOKOUT: &str = env!("CARGO_BIN_EXE_lookout");

fn faux() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/faux")
}

/// Ce que cette machine sait fermer (`complet`, `partiel` ou `sans`), avec le moyen donné ou celui qu'elle choisit.
fn niveau_par(moyen: &str) -> String {
    let s = Command::new(LOOKOUT).args(["bac", "--niveau"]).env("LOOKOUT_BAC_MOYEN", moyen).output().unwrap();
    String::from_utf8_lossy(&s.stdout).split_whitespace().next().unwrap_or("sans").to_string()
}

fn niveau() -> String {
    niveau_par("")
}

fn trousse(defaut: &str) -> (i32, String) {
    let mut c = Command::new(LOOKOUT);
    c.arg("verifier").arg(faux()).env("FAUX_LECTEUR", defaut);
    if niveau() == "sans" {
        c.arg("--sans-bac");
    }
    let s = c.output().unwrap();
    (s.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&s.stdout), String::from_utf8_lossy(&s.stderr)))
}

#[test]
fn la_trousse_accepte_un_bon_lecteur() {
    let (code, texte) = trousse("");
    if niveau() == "sans" {
        // Sans bac à sable, la trousse ne peut pas prouver que le lecteur ne peut pas agir : elle ne valide pas.
        assert_eq!(code, 1, "{texte}");
        assert!(texte.contains("bac à sable absent"), "{texte}");
    } else {
        assert_eq!(code, 0, "{texte}");
        assert!(texte.contains("Le lecteur tient le contrat."), "{texte}");
    }
}

#[test]
fn la_trousse_refuse_un_lecteur_qui_ne_rend_pas_ce_qui_tourne() {
    let (code, texte) = trousse("menteur");
    assert_eq!(code, 1, "{texte}");
    assert!(texte.contains("ÉCHEC l'unité d'essai est rendue une fois lancée"), "{texte}");
}

#[test]
fn la_trousse_refuse_une_reponse_hors_contrat() {
    let (code, texte) = trousse("bavard");
    assert_eq!(code, 1, "{texte}");
    assert!(texte.contains("ÉCHEC `unites` rend une réponse qui tient le contrat"), "{texte}");
    assert!(texte.contains("en_plus"), "{texte}");
}

#[test]
fn la_trousse_refuse_un_lecteur_trop_lent() {
    let (code, texte) = trousse("lent");
    assert_eq!(code, 1, "{texte}");
    assert!(texte.contains("pas de réponse en 5 s"), "{texte}");
}

#[test]
fn la_trousse_refuse_une_ecoute_ouverte_rendue_comme_declaree() {
    let (code, texte) = trousse("declare");
    assert_eq!(code, 1, "{texte}");
    assert!(texte.contains("n'est rendu que comme « declaree »"), "{texte}");
}

#[test]
fn la_trousse_refuse_un_lecteur_qui_a_besoin_d_ecrire() {
    if niveau() == "sans" {
        return;
    }
    let (code, texte) = trousse("ecrit");
    assert_eq!(code, 1, "{texte}");
    assert!(texte.contains("cache :"), "{texte}");
    assert!(!faux().join("cache").exists(), "le lecteur a pu écrire");
}

/// Les deux moyens de fermer les fichiers (Landlock, bubblewrap) tiennent les mêmes promesses.
#[test]
fn le_bac_a_sable_ferme() {
    for moyen in ["landlock", "bwrap"] {
        if niveau_par(moyen) == "sans" {
            eprintln!("moyen « {moyen} » absent de cette machine : non vérifié");
            continue;
        }
        let bac = |t: &Path, commande: &[&str]| Command::new(LOOKOUT).arg("bac").arg(t).arg("--").args(commande).env("LOOKOUT_BAC_MOYEN", moyen).env("TMPDIR", t).output().unwrap();
        let t = tempfile::tempdir().unwrap();
        let dehors = tempfile::tempdir().unwrap();
        let cible = dehors.path().join("ecrit");
        let script = format!("touch {} 2>/dev/null; echo ecriture=$?; touch \"$TMPDIR/dedans\"; echo temporaire=$?; echo x > /dev/null; echo nul=$?", cible.display());
        let texte = String::from_utf8_lossy(&bac(t.path(), &["sh", "-c", &script]).stdout).to_string();
        assert!(texte.contains("ecriture=1"), "{moyen} : {texte}");
        assert!(texte.contains("temporaire=0"), "{moyen} : {texte}");
        assert!(texte.contains("nul=0"), "{moyen} : {texte}");
        assert!(!cible.exists(), "{moyen}");
        assert!(t.path().join("dedans").exists(), "{moyen}");
        // Aucun nouveau privilège : le drapeau du noyau est posé pour la commande et ce qu'elle lance.
        assert!(String::from_utf8_lossy(&bac(t.path(), &["grep", "NoNewPrivs", "/proc/self/status"]).stdout).contains('1'), "{moyen}");
        // Le réseau : aucun socket IP ne se crée, même vers une écoute locale ouverte à l'instant ; un socket Unix, si.
        let _ecoute = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let essai = "import socket\nfor nom, famille, genre in [('tcp', socket.AF_INET, socket.SOCK_STREAM), ('udp', socket.AF_INET, socket.SOCK_DGRAM), ('tcp6', socket.AF_INET6, socket.SOCK_STREAM), ('unix', socket.AF_UNIX, socket.SOCK_STREAM)]:\n    try:\n        socket.socket(famille, genre); print(nom, 'ouvert')\n    except OSError:\n        print(nom, 'ferme')";
        let texte = String::from_utf8_lossy(&bac(t.path(), &["python3", "-c", essai]).stdout).to_string();
        assert_eq!(texte.lines().collect::<Vec<_>>(), ["tcp ferme", "udp ferme", "tcp6 ferme", "unix ouvert"], "{moyen}");
    }
}

/// Passé le délai, la commande est arrêtée avec tout ce qu'elle a lancé, quel que soit le moyen.
#[test]
fn un_lecteur_trop_lent_ne_reste_pas_en_vie() {
    for moyen in ["landlock", "bwrap"] {
        if niveau_par(moyen) == "sans" {
            continue;
        }
        // Une marque dans l'environnement, pour reconnaître les processus de cet essai-ci (d'autres tests
        // lancent le même lecteur lent au même moment).
        let marque = format!("LOOKOUT_ESSAI_MARQUE={}-{moyen}", std::process::id());
        let (nom, valeur) = marque.split_once('=').unwrap();
        let s = Command::new(LOOKOUT).arg("verifier").arg(faux()).env("FAUX_LECTEUR", "lent").env("LOOKOUT_BAC_MOYEN", moyen).env(nom, valeur).output().unwrap();
        assert_eq!(s.status.code(), Some(1), "{moyen}");
        std::thread::sleep(std::time::Duration::from_millis(300));
        let restes: Vec<String> = std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter(|e| std::fs::read(e.path().join("environ")).is_ok_and(|env| env.split(|o| *o == 0).any(|v| v == marque.as_bytes())))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(restes.is_empty(), "{moyen} : des processus du lecteur tournent encore ({restes:?})");
    }
}

// --- Le rapport --------------------------------------------------------------------------------

/// Un faux serveur HTTP : répond à chaque requête par ce que rend `repondre(méthode, chemin, corps)`.
fn servir<F: Fn(&str, &str, &str) -> String + Send + 'static>(mut accepter: impl FnMut() -> Option<Box<dyn Flux>> + Send + 'static, repondre: F) {
    std::thread::spawn(move || {
        while let Some(mut flux) = accepter() {
            let mut lecteur = BufReader::new(flux.cloner());
            let mut premiere = String::new();
            if lecteur.read_line(&mut premiere).is_err() {
                continue;
            }
            let mut longueur = 0usize;
            loop {
                let mut ligne = String::new();
                if lecteur.read_line(&mut ligne).unwrap_or(0) == 0 || ligne == "\r\n" {
                    break;
                }
                if let Some(v) = ligne.to_lowercase().strip_prefix("content-length:") {
                    longueur = v.trim().parse().unwrap_or(0);
                }
            }
            let mut corps = vec![0u8; longueur];
            let _ = lecteur.read_exact(&mut corps);
            let mots: Vec<&str> = premiere.split_whitespace().collect();
            let reponse = repondre(mots.first().unwrap_or(&""), mots.get(1).unwrap_or(&""), &String::from_utf8_lossy(&corps));
            let _ = write!(flux, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}", reponse.len(), reponse);
        }
    });
}

trait Flux: Read + Write + Send {
    fn cloner(&self) -> Box<dyn Read + Send>;
}
impl Flux for std::net::TcpStream {
    fn cloner(&self) -> Box<dyn Read + Send> {
        Box::new(self.try_clone().unwrap())
    }
}
impl Flux for std::os::unix::net::UnixStream {
    fn cloner(&self) -> Box<dyn Read + Send> {
        Box::new(self.try_clone().unwrap())
    }
}

fn git(dossier: &Path, arguments: &[&str]) {
    let s = Command::new("git").arg("-C").arg(dossier).args(["-c", "user.name=essai", "-c", "user.email=essai@exemple.test", "-c", "init.defaultBranch=main"]).args(arguments).output().unwrap();
    assert!(s.status.success(), "git {arguments:?} : {}", String::from_utf8_lossy(&s.stderr));
}

struct Monde {
    _t: tempfile::TempDir,
    reglages: PathBuf,
    socket: PathBuf,
    dossier: PathBuf,
    port: u16,
}

impl Drop for Monde {
    fn drop(&mut self) {
        let _ = Command::new(faux().join("essai")).arg("arreter").arg(&self.dossier).arg(self.port.to_string()).status();
    }
}

/// Une machine d'essai : une racine avec deux apps (dont une qui tourne), un faux Traefik, un faux portier, et
/// le faux lecteur pour bibliothèque.
fn monde() -> Monde {
    let t = tempfile::tempdir().unwrap();
    let base = t.path().canonicalize().unwrap();
    let racine = base.join("prod");
    let depot = racine.join("demo/repo");
    std::fs::create_dir_all(&depot).unwrap();
    std::fs::create_dir_all(racine.join("endormie")).unwrap();
    git(&depot, &["init", "-q"]);
    std::fs::write(depot.join("LISEZMOI"), "demo\n").unwrap();
    git(&depot, &["add", "."]);
    git(&depot, &["commit", "-q", "-m", "premier"]);

    // L'unité : un vrai processus, lancé depuis le clone, qui écoute pour de bon.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    assert!(Command::new(faux().join("essai")).arg("demarrer").arg(&depot).arg(port.to_string()).stdout(Stdio::null()).status().unwrap().success());
    for _ in 0..50 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    let traefik = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let adresse_traefik = traefik.local_addr().unwrap();
    servir(
        move || traefik.accept().ok().map(|(f, _)| Box::new(f) as Box<dyn Flux>),
        move |_, chemin, _| {
            if chemin.starts_with("/api/http/routers") {
                serde_json::json!([
                    {"entryPoints": ["tailnet"], "middlewares": ["portier@file"], "service": "demo", "rule": "Host(`demo.exemple.test`)", "status": "enabled", "name": "demo@file", "provider": "file"},
                    {"entryPoints": ["tunnel"], "service": "demo", "rule": "Host(`demo-public.exemple.test`)", "status": "enabled", "name": "demo-public@file", "provider": "file"},
                    {"entryPoints": ["tailnet"], "middlewares": ["portier@file"], "service": "fantome", "rule": "Host(`fantome.exemple.test`)", "status": "enabled", "name": "fantome@file", "provider": "file"}
                ])
                .to_string()
            } else if chemin.starts_with("/api/http/services") {
                serde_json::json!([
                    {"loadBalancer": {"servers": [{"url": format!("http://127.0.0.1:{port}")}]}, "name": "demo@file", "provider": "file"},
                    {"loadBalancer": {"servers": [{"url": "http://127.0.0.1:9"}]}, "name": "fantome@file", "provider": "file"}
                ])
                .to_string()
            } else {
                "[]".to_string()
            }
        },
    );

    let socket_portier = base.join("portier.sock");
    let portier = std::os::unix::net::UnixListener::bind(&socket_portier).unwrap();
    servir(
        move || portier.accept().ok().map(|(f, _)| Box::new(f) as Box<dyn Flux>),
        |methode, chemin, corps| {
            assert_eq!((methode, chemin), ("POST", "/lire"));
            let demandes: Value = serde_json::from_str(corps).unwrap();
            // La forme de portier (commit b5d00af) : les apps dans l'ordre demandé, dates en secondes.
            let apps: Vec<Value> = demandes["hotes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|h| {
                    let h = h.as_str().unwrap();
                    serde_json::json!({"hote": h, "url": format!("https://{h}/"), "connue": h != "fantome.exemple.test", "portail": false, "protegee": true, "derniere_demande": 1796071582,
                        "membres": [{"email": "a@exemple.test", "depuis": 1796000000, "origine": "invitation"}], "invitations": []})
                })
                .collect();
            serde_json::json!({ "machine": "essai", "portail": "auth.exemple.test", "apps": apps }).to_string()
        },
    );

    let socket = base.join("lookout.sock");
    let reglages = base.join("lookout.toml");
    let bac = if niveau() == "sans" { "sans" } else { "exige" };
    std::fs::write(
        &reglages,
        format!(
            "machine = \"essai\"\nracines = [\"{}\"]\nsocket = \"{}\"\nlecteurs = \"{}\"\nbac_a_sable = \"{bac}\"\n[traefik]\napi = \"http://{adresse_traefik}\"\n[points_entree]\ntailnet = \"tailnet\"\ntunnel = \"public\"\n[portier]\nsocket = \"{}\"\n",
            racine.display(),
            socket.display(),
            faux().parent().unwrap().display(),
            socket_portier.display()
        ),
    )
    .unwrap();
    Monde { _t: t, reglages, socket, dossier: depot, port }
}

fn genres(constats: &Value) -> Vec<String> {
    constats.as_array().unwrap().iter().map(|c| c["genre"].as_str().unwrap().to_string()).collect()
}

fn verifier_rapport(r: &Value, m: &Monde) {
    assert_eq!(r["machine"], "essai");
    assert_eq!(r["sources"]["traefik"]["etat"], "ok", "{}", r["sources"]);
    assert_eq!(r["sources"]["portier"]["etat"], "ok", "{}", r["sources"]);
    let apps = r["apps"].as_array().unwrap();
    assert_eq!(apps.iter().map(|a| a["nom"].as_str().unwrap()).collect::<Vec<_>>(), ["demo", "endormie"]);
    let demo = &apps[0];
    assert_eq!(demo["unites"].as_array().unwrap().len(), 1, "{demo}");
    assert_eq!(demo["unites"][0]["mode"], "faux");
    assert_eq!(demo["unites"][0]["etat"], "en-marche");
    assert_eq!(demo["clones"][0]["dossier"], m.dossier.to_str().unwrap());
    assert_eq!(demo["clones"][0]["commit"].as_str().unwrap().len(), 7);
    assert_eq!(demo["clones"][0]["branche"], "main");
    assert_eq!(demo["clones"][0]["retard"], Value::Null);
    let adresses = demo["adresses"].as_array().unwrap();
    assert_eq!(adresses.len(), 2, "{demo}");
    let par_hote = |h: &str| adresses.iter().find(|a| a["hote"] == h).unwrap();
    let privee = par_hote("demo.exemple.test");
    assert_eq!(privee["acces"], "protegee");
    assert_eq!(privee["repond"], true);
    assert_eq!(privee["exposition"][0], "tailnet");
    assert_eq!(privee["portier"]["invites"], 1);
    // La même app sous un autre nom, sans portier sur la route : « protégée » chez portier ne vaut rien.
    let publique = par_hote("demo-public.exemple.test");
    assert_eq!(publique["acces"], "sans-portier");
    assert_eq!(publique["exposition"][0], "public");
    assert!(genres(&demo["ecarts"]).contains(&"servie-sans-portier".to_string()), "{}", demo["ecarts"]);
    // Le clone contient serveur.py, non suivi : ce ne sont pas des modifications de fichiers suivis.
    assert_eq!(demo["clones"][0]["modifications"], 0);
    assert_eq!(genres(&apps[1]["faits"]), ["rien-ne-tourne"]);
    // Une route vers une cible que personne ne tient et qui ne répond pas.
    assert_eq!(r["routes_orphelines"][0]["hote"], "fantome.exemple.test");
    assert_eq!(r["routes_orphelines"][0]["repond"], false);
    assert_eq!(r["routes_orphelines"][0]["portier"]["connue"], false);
    let ecarts = genres(&r["ecarts"]);
    assert!(ecarts.contains(&"cible-muette".to_string()) && ecarts.contains(&"route-sans-unite".to_string()), "{ecarts:?}");
}

fn lancer(arguments: &[&str], m: &Monde) -> Output {
    Command::new(LOOKOUT).args(arguments).env("LOOKOUT_REGLAGES", &m.reglages).output().unwrap()
}

#[test]
fn le_rapport_recoupe_les_sources() {
    let m = monde();
    let s = lancer(&["--json"], &m);
    assert!(s.status.success(), "{}", String::from_utf8_lossy(&s.stderr));
    let r: Value = serde_json::from_slice(&s.stdout).unwrap();
    verifier_rapport(&r, &m);
    // La forme lisible dit la même chose.
    let texte = String::from_utf8_lossy(&lancer(&[], &m).stdout).to_string();
    assert!(texte.contains("demo.exemple.test [tailnet] protégée"), "{texte}");
    assert!(texte.contains("sans portier"), "{texte}");
    assert!(texte.contains("Aucune unité ne tourne depuis ce dossier."), "{texte}");
    // lookout n'a rien écrit dans le clone.
    let s = Command::new("git").arg("-C").arg(&m.dossier).args(["status", "--porcelain"]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&s.stdout).lines().filter(|l| !l.starts_with("??")).count(), 0);
}

#[test]
fn l_api_repond_sur_son_socket() {
    use std::os::unix::fs::PermissionsExt;
    let m = monde();
    struct Enfant(std::process::Child);
    impl Drop for Enfant {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut serveur = Enfant(Command::new(LOOKOUT).arg("serve").env("LOOKOUT_REGLAGES", &m.reglages).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let mut flux = None;
    for _ in 0..50 {
        if let Ok(f) = std::os::unix::net::UnixStream::connect(&m.socket) {
            flux = Some(f);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let demander = |mut f: std::os::unix::net::UnixStream, chemin: &str| {
        write!(f, "GET {chemin} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n").unwrap();
        let mut reponse = String::new();
        f.read_to_string(&mut reponse).unwrap();
        reponse
    };
    let reponse = demander(flux.expect("le socket ne répond pas"), "/");
    assert_eq!(std::fs::metadata(&m.socket).unwrap().permissions().mode() & 0o777, 0o660);
    assert!(reponse.starts_with("HTTP/1.1 200"), "{reponse}");
    let corps = reponse.split("\r\n\r\n").nth(1).unwrap();
    verifier_rapport(&serde_json::from_str(corps).unwrap(), &m);
    assert!(demander(std::os::unix::net::UnixStream::connect(&m.socket).unwrap(), "/sante").ends_with("ok\n"));
    // Un second lookout ne prend pas la place du premier.
    let second = lancer(&["serve"], &m);
    assert_eq!(second.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&second.stderr).contains("répond déjà"));
    // Arrêté proprement, il retire son socket.
    unsafe { libc_kill(serveur.0.id() as i32) };
    serveur.0.wait().unwrap();
    assert!(!m.socket.exists());
}

unsafe fn libc_kill(pid: i32) {
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    unsafe { kill(pid, 15) };
}

#[test]
fn sans_reglages_un_message_clair() {
    let s = Command::new(LOOKOUT).env("LOOKOUT_REGLAGES", "/nulle/part.toml").output().unwrap();
    assert_eq!(s.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&s.stderr).contains("/nulle/part.toml"));
}
