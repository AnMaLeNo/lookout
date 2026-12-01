# lookout

Ce qui tourne en production sur une machine, **par observation seule**.

lookout ne déploie rien, ne démarre rien, n'écrit rien. Il lit ce que la machine fait réellement (les routes
de Traefik, les ports ouverts, ce que le mode de lancement fait tourner, les clones git, portier), recoupe ces
lectures et dit ce qui ne concorde pas. Rien n'est noté à la main par app : une information notée finit par
être fausse.

```
$ lookout
agent-pc — lu le 2026-12-01T00:00:33+01:00

offer42  (d33ef55)
  en marche  user:agent:offer42.service (systemd), depuis le 2026-11-29T22:14:12+01:00
  répond     offer.exemple.com [tailnet] protégée
  ! Le clone /home/agent/prod/offer42/repo a changé de commit après le démarrage de l'unité
    user:agent:offer42.service : ce qui tourne n'est peut-être pas ce commit.
```

Il sert de brique à d'autres outils : une page « Production » (agent-workspace), un outil de déploiement
(infra). Eux connaissent l'intention et font les gestes ; lookout donne les faits.

## Les deux règles d'une machine

lookout ne demande que deux choses à la machine, et c'est ce qui rend sa liste complète :

1. **Tout ce qui est servi en HTTP passe par Traefik**, tunnel compris. On ne peut alors pas être en ligne
   sans figurer dans la liste des routes. Pour le reste (un broker MQTT publié sur le réseau local), un port
   ouvert tenu par une unité d'une app connue est une **adresse directe**, affichée comme telle ; seul un port
   que personne ne réclame est un écart. Un port ouvert hors boucle locale reste une adresse directe même si
   Traefik le vise aussi : on le joint sans passer par Traefik, donc sans portier.
2. **Tout ce qui est en production a son code sous une racine de production** (`/home/agent/prod/`,
   `/srv/apps/`…). Une app = un sous-dossier direct d'une racine, et **son code est un clone à elle**, sous ce
   dossier (`<app>/repo`, ou le dossier lui-même). C'est ce qui rend visibles les services sans adresse web, et
   ce qui donne à chaque app sa version. lookout ne cherche pas de dépôt au-dessus du dossier d'une app : une
   app rangée dans le dépôt d'autre chose (un dépôt de configuration qui en contient plusieurs) s'affiche
   « pas de clone ». C'est voulu : lookout ne se plie pas à un rangement, c'est le rangement qui suit la règle.

Le mode de lancement, lui, est libre : systemd, Docker, Incus, autre chose. Ce qui en dépend est isolé dans
un **lecteur**, et lookout ne fournit que le contrat des lecteurs : voir [CONTRAT.md](CONTRAT.md).

## Ce qu'il lit

| Source | Ce qu'elle dit | Comment |
|---|---|---|
| Traefik | les adresses : nom d'hôte, point d'entrée, cible, middlewares, erreurs | son API, par une écoute locale |
| les cibles | si chacune répond | une connexion TCP, au moment de la lecture |
| les ports | ce qui écoute hors boucle locale, et quel groupe de processus le tient | `ss -ltn --cgroup` |
| les lecteurs | ce que chaque mode de lancement fait tourner | `lecteurs/<mode>/lecteur unites` |
| les clones | le commit de chaque clone sous le dossier de l'app, son retard au dernier fetch, ses modifications | `git`, sans jamais faire de fetch |
| portier | pour chaque nom d'hôte : protégé ou ouvert, combien d'invités | son API locale (`POST /lire` sur son socket Unix) |

Une route écrite vers l'API ou le tableau de bord de Traefik (`api@internal`, `dashboard@internal`) est une
adresse comme une autre : elle est rattachée à l'unité qui tient le point d'entrée, c'est-à-dire Traefik, et
l'écart `servie-sans-portier` vaut pour elle. Seules les routes que Traefik fabrique lui-même (la redirection
d'un point d'entrée vers un autre) sont laissées de côté.

Traefik ne dit pas si une cible répond : sans sonde de santé réglée, il marque `UP` une cible morte (vérifié
sur Traefik 3.8). lookout teste donc les cibles lui-même.

lookout ne fait que lire : aucune écriture, aucun `git fetch`, aucun déploiement. Les lecteurs, eux, sont du
code à qui l'on fait confiance : ils tournent avec les droits du compte de lookout, sans enfermement, et
n'entrent dans la bibliothèque que par ce dépôt (voir [CONTRAT.md](CONTRAT.md)).

## Ce qu'il rend

Une liste d'apps. Pour chacune : ses clones, ses unités, ses adresses (avec l'accès, adresse par adresse), ses
adresses directes, et deux listes de constats.

- **Les écarts** opposent deux observations ; ils sont toujours anormaux :

  | Genre | Ce que ça veut dire |
  |---|---|
  | `servie-sans-portier` | une adresse est servie sans que portier soit sur la route : ce que portier en dit ne vaut rien |
  | `cible-muette` | une route mène à une cible qui ne répond pas |
  | `route-en-erreur`, `route-sans-cible` | Traefik refuse la route, ou elle ne mène nulle part |
  | `route-sans-unite` | une route mène à une cible qu'aucune unité connue ne tient |
  | `port-non-reclame` | un port est ouvert hors boucle locale et aucune unité ne le réclame |
  | `revision-differente` | le commit qui tourne n'est pas celui du clone |
  | `clone-plus-recent` | le clone a changé de commit après le démarrage de l'unité |
  | `unite-en-echec`, `unite-en-mauvaise-sante` | le mode de lancement le dit lui-même |
  | `unite-entre-deux-apps` | une unité a du code sous deux apps : lookout ne choisit pas |
  | `lecteur-illisible`, `traefik-illisible`, `ports-illisibles`, `portier-illisible`, `racine-illisible`, | une source n'a pas pu être lue : ce qu'elle aurait dit manque |

- **Les faits** ne se qualifient qu'avec l'intention, que lookout ne connaît pas : `rien-ne-tourne` (un dossier
  de production sans unité : un projet arrêté exprès ?), `tout-est-arrete`, `modifications-locales`.

Hors des apps, le rapport donne aussi les routes orphelines, les unités servies ou exposées dont le code ne
vient d'aucune racine, les ports non réclamés, et l'état de chaque lecteur et de chaque source.

L'accès d'une adresse vaut `protegee`, `ouverte`, `portail`, `sans-portier` ou `inconnu`. Il est **calculé** :
« protégée » veut dire que le middleware de portier est sur la route **et** que portier dit protégée. Pour
portier, deux noms d'hôte sont deux apps : l'accès se lit adresse par adresse.

**Ce que lookout ne voit pas** : un programme lancé à la main hors des racines, sans adresse ni port ; le DNS
(une route publique dont le nom n'a pas d'enregistrement paraît en ligne sans l'être) ; les ports UDP.

## S'en servir

```
lookout                      ce qui tourne, lu maintenant
lookout --json               la forme complète (celle de l'API)
lookout serve                l'API, sur le socket Unix des réglages
lookout lecteurs             les lecteurs de la bibliothèque, et ce que chacun voit ici
lookout verifier <dossier>   les tests du contrat, pour un lecteur
```

L'API est un socket Unix, en lecture seule : `GET /` rend le rapport, lu au moment de la demande ; `GET /sante`
rend `ok`. Le droit d'y accéder est le droit sur le fichier (mode 0660).

```bash
curl -s --unix-socket ~/prod/lookout/data/lookout.sock http://localhost/ | jq '.apps[].nom'
```

## Installer sur une machine

Il faut `cargo` (Rust 1.88 ou plus), `git` et `ss` (iproute2, avec `--cgroup`). Le compte sous lequel lookout
tourne doit pouvoir lire ce que ses lecteurs lisent : chaque lecteur dit dans son LISEZMOI ce qu'il lui faut.

```
~/prod/lookout/
├── repo/    clone du dépôt, sur main, sans modification locale (le binaire est dans target/)
└── data/    lookout.toml (les réglages de la machine) et lookout.sock
```

```bash
mkdir -p ~/prod/lookout/data && cd ~/prod/lookout
git clone https://github.com/AnMaLeNo/lookout.git repo
(cd repo && cargo build --release --locked)
cp repo/deploy/lookout.exemple.toml data/lookout.toml        # puis règle la machine (ci-dessous)
mkdir -p ~/.config/lookout && ln -sf ~/prod/lookout/data/lookout.toml ~/.config/lookout/lookout.toml
ln -sf ~/prod/lookout/repo/target/release/lookout ~/.local/bin/lookout
cp repo/deploy/lookout.service ~/.config/systemd/user/
systemctl --user daemon-reload && systemctl --user enable --now lookout
```

Mettre à jour : `deploy/update.sh` (`git pull --ff-only`, compilation, relance).

### Régler une machine

`data/lookout.toml`, commenté dans [`deploy/lookout.exemple.toml`](deploy/lookout.exemple.toml). C'est tout ce
qui s'écrit à la main, et rien n'y est par app :

- les **racines** de production ;
- l'écoute locale de l'**API de Traefik** ;
- ce que veut dire chaque **point d'entrée** (`tailnet` → réservé au tailnet, `tunnel` → public, et `local`
  pour celui de l'API de Traefik, qui ne se joint que de la machine) ;
- le socket de **portier**, s'il est là ;
- les groupes de processus du **système**, à ne pas prendre pour des apps (`ssh.socket`…). Lance `lookout`
  une première fois : les ports non réclamés te donnent les noms.

### Ouvrir l'API de Traefik

lookout lit l'API de Traefik par une écoute réservée à la machine, jamais par un nom public. Dans les réglages
statiques de Traefik :

```yaml
entryPoints:
  lookout:
    address: "127.0.0.1:8099"      # aucun middleware sur ce point d'entrée
api: {}
```

et une route, dans ses réglages dynamiques :

```yaml
http:
  routers:
    lookout:
      rule: "PathPrefix(`/api`)"
      entryPoints: [lookout]
      service: api@internal
```

Ce que l'API révèle (noms d'hôte, adresses internes, middlewares) n'est pas un secret, mais une écoute sur
127.0.0.1 s'ouvre à tout compte et à tout conteneur en réseau hôte : sur une machine partagée, ajoute un
`basicAuth` et donne son fichier à lookout (`mot_de_passe`).

## La bibliothèque des lecteurs

`lecteurs/<mode>/`, un dossier par mode de lancement. Aujourd'hui : `systemd` (les services de la machine) et
`docker` (les conteneurs).

Tu as choisi un mode de lancement qui n'a pas de lecteur ? Écris-le : [CONTRAT.md](CONTRAT.md) dit ce qu'il
doit rendre et respecter, `lookout verifier lecteurs/<mode>` dit s'il tient le contrat. Tu as trouvé un défaut
dans un lecteur ? Corrige-le ici : toutes les machines en profitent à leur prochaine mise à jour.

## La CI

- À chaque push et à chaque pull request : `cargo test`, puis la trousse sur chaque lecteur dont le mode existe
  sur la machine de la CI.
- **Une pull request qui ne touche que `lecteurs/<mode>/` est fusionnée par la CI seule**, si les tests passent
  **et** si la trousse a réellement tourné sur ce lecteur dans la CI. Si le mode n'existe pas dans la CI (la
  trousse rend le code 3), rien n'est fusionné tout seul : il faut une personne.
- Seules les pull requests venant d'une branche du dépôt sont fusionnées ainsi, pas celles d'un fork.

Un lecteur publié arrive sur une machine quand on y met lookout à jour, jamais avant.

## Développer

```bash
cargo test                                   # 30 tests : le recoupement, le contrat, le binaire de bout en bout
cargo run -- verifier lecteurs/systemd       # la trousse, sur un vrai lecteur
```

```
src/main.rs       la ligne de commande
src/observer.rs   lire les sources, recouper, dire les écarts
src/modele.rs     les formes : le contrat du lecteur, le rapport
src/lecteurs.rs   trouver et lancer les lecteurs, vérifier leur réponse
src/trousse.rs    les tests du contrat
src/traefik.rs    les routes        src/ports.rs    les ports ouverts
src/clones.rs     les clones git    src/portier.rs  portier
src/serveur.rs    l'API             src/reglages.rs les réglages de la machine
lecteurs/         la bibliothèque   tests/          le binaire de bout en bout, avec un faux lecteur
```
