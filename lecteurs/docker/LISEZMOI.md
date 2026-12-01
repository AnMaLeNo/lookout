# Lecteur « docker »

**Ce qu'il couvre** : les conteneurs de Docker, lancés par `docker compose` ou par `docker run`, qu'ils
tournent ou non.

**Ce qu'il lui faut** : `python3`, `ss` (iproute2, avec `--cgroup`), et le droit d'ouvrir le socket de Docker :
le compte de lookout doit être dans le groupe `docker`. Ce groupe donne tous les droits sur Docker ; le lecteur,
lui, n'envoie que des lectures. Le socket est `/var/run/docker.sock`, ou celui de `DOCKER_HOST` (`unix://…`),
ou celui d'un Docker sans root (`$XDG_RUNTIME_DIR/docker.sock`).

**Comment il lit**

- `GET /containers/json?all=1` puis `GET /containers/<id>/json` sur le socket, pour l'état, la date, les
  étiquettes, les réseaux et les ports ;
- `ss -ltn --cgroup`, pour savoir quels ports publiés sont réellement ouverts sur l'hôte, et pour retrouver
  ceux d'un conteneur en réseau hôte par son groupe de processus (`docker-<id>.scope`).

Il n'envoie aucun ordre à Docker, et **il ne réveille pas un Docker arrêté** : avec l'activation par socket,
ouvrir le socket suffit à démarrer le démon. Si aucun processus `dockerd` ne tourne, il rend le code 2 sans
toucher au socket (sauf si `DOCKER_HOST` est réglé).

**Ce qu'il rend**

| Champ | D'où il vient |
|---|---|
| `id` | le nom du conteneur (`catacombes-web-1`) |
| `etat` | `running` → `en-marche` ; `restarting` → `redemarre` ; sorti avec le code 0, créé sans être lancé, en pause → `arretee` ; sorti avec un autre code, ou mort → `en-echec` |
| `sante` | la sonde de santé de Docker, si le conteneur en a une : `healthy` → `ok`, `unhealthy` → `ko` |
| `depuis` | l'heure de démarrage d'un conteneur en marche, l'heure de fin d'un conteneur sorti |
| `ecoutes` | voir plus bas |
| `chemins` | le dossier du projet compose et ses fichiers compose (étiquettes `com.docker.compose.project.working_dir` et `…config_files`). **Jamais les montages.** Liste vide pour un conteneur lancé sans compose. |
| `revision` | l'étiquette `org.opencontainers.image.revision`, si l'image la porte |
| `version` | l'image, telle que le conteneur la nomme (`traefik:v3.6`) |
| `detail` | le code de sortie, « arrêtée sur ordre », « relancée N fois par Docker », « en pause »… |

Un conteneur sorti avec un code d'erreur est rendu `arretee`, et non `en-echec`, quand sa règle de relance est
`always` ou `unless-stopped` : Docker relance tout seul un tel conteneur quand il tombe, il n'est donc à l'arrêt
que parce qu'on le lui a demandé.

**Les écoutes**

- Un **port publié** (`ports:`) est rendu à l'adresse de l'hôte, `observee` si `ss` le voit ouvert, `declaree`
  sinon (Docker sans `docker-proxy` : le port n'a pas d'écoute sur l'hôte).
- Un conteneur en **réseau hôte** ouvre ses ports sur l'hôte : ils sont rendus `observee`, retrouvés par son
  groupe de processus.
- Sur **chaque réseau** où il est branché, le conteneur est rendu à son adresse, avec les ports que Docker
  annonce (`EXPOSE` de l'image, `expose:`, `ports:`), en `declaree` : Docker ne sait pas s'ils sont ouverts.
  C'est par là que lookout rattache la cible d'une route de Traefik (`172.30.0.6:8420`) à son conteneur.

`moteurs` vaut `docker.service`, `docker-*.scope` et `containerd.service`.

**Limites connues**

- **Un port ni annoncé ni publié est inconnu de Docker.** Si Traefik vise un tel port, lookout dira que la
  route ne mène à aucune unité connue. Ajoute `expose: ["<port>"]` au service compose.
- Un conteneur sans règle de relance, arrêté par `docker stop` et qui ne sort pas proprement (code 137 ou 143),
  est rendu `en-echec` : Docker ne dit pas qu'un arrêt a été demandé.
- Un conteneur qui tombe et que Docker relance en boucle est rendu `en-marche` s'il tourne à l'instant de la
  lecture ; `detail` dit combien de fois il a été relancé, et `depuis` est récent.
- Un conteneur lancé sans compose n'a aucun chemin : lookout ne peut le rattacher à une app que par ses
  adresses.
- Seuls les ports TCP sont rendus.
- Le script `essai` demande `docker compose` (v2) et télécharge l'image `busybox:1.37` à son premier lancement.

**Écrit par** : la session infra d'Antoine, sur agent-pc, le 2026-12-01. Trousse passée dans une VM Ubuntu 26.04
(Docker 29.1, Compose 2.40) ; lu sans erreur sur un Raspberry Pi 5 (Debian 12, Docker 29.6, 18 conteneurs,
0,13 s).
