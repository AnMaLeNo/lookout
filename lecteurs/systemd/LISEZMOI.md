# Lecteur « systemd »

**Ce qu'il couvre** : les services (`*.service`) que systemd fait tourner, ceux du système et ceux du compte
qui lance lookout (`systemctl --user`).

**Ce qu'il lui faut** : `systemctl`, `ss` (iproute2, avec `--cgroup`) et `python3`. Aucun privilège, aucun
groupe.

**Comment il lit**

- `systemctl show '*.service' --all` pour l'état, la date, l'exécutable et le dossier de travail ;
- `ss -ltn --cgroup` pour les ports ouverts, rattachés au service par son groupe de processus : une écoute est
  donc toujours `observee` ;
- `/proc/<pid>/exe` et `/proc/<pid>/cwd` du processus principal, quand le compte de lookout peut les lire (ses
  propres processus ; tous, s'il est root).

`chemins` contient l'exécutable et le dossier de travail. `revision`, `version` et `sante` valent toujours
`null` : systemd ne les connaît pas.

Un service terminé normalement sans processus (`active (exited)`) est rendu `arretee`, avec un `detail`.

**Les identifiants** : `system:<nom>.service` et `user:<compte>:<nom>.service`.

**Limites connues**

- Un service d'un autre compte dont le code n'est ni son exécutable ni son dossier de travail (un interpréteur
  de `/usr/bin` lancé sur un script donné en argument, sans `WorkingDirectory=`) n'a aucun chemin sous son app :
  lookout ne peut pas le rattacher. Règle `WorkingDirectory=` dans l'unité.

- Les services des gestionnaires d'**autres comptes** (`systemctl --user` de quelqu'un d'autre) ne sont pas
  lus. Leurs ports ouverts apparaîtront chez lookout comme « non réclamés », avec le nom de leur groupe.
- Les unités `*.socket` (activation par socket) ne sont pas rendues : un port tenu par `ssh.socket` n'est
  réclamé par personne. Sur une machine, on le range dans `systeme`.
- Seuls les services chargés sont rendus : un service désactivé **et** arrêté n'existe plus pour systemd.

**Écrit par** : la session agent-workspace d'Antoine, sur agent-pc (Ubuntu 26.04, systemd 259), le 2026-12-01.
