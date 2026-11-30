# Le contrat du lecteur

lookout n'impose aucun mode de lancement : systemd, Docker, Incus, autre chose. Ce qui dépend du mode de
lancement est isolé dans un **lecteur**, et lookout ne fournit pas les lecteurs : il fournit ce contrat.
Celui qui choisit un mode de lancement écrit son lecteur, le publie ici, et toutes les machines s'en servent.

Un lecteur répond à une seule question : **qu'est-ce que ce mode de lancement fait tourner sur cette
machine ?** Il ne sait rien de Traefik, de portier, de git ni des racines de production : c'est lookout qui
recoupe.

## La forme

Un dossier `lecteurs/<mode>/`, avec trois fichiers :

```
lecteurs/<mode>/
├── lecteur        un exécutable, dans n'importe quel langage
├── essai          un exécutable : de quoi lancer et arrêter une unité d'essai dans ce mode
└── LISEZMOI.md    le mode couvert, ce qu'il faut pour lire, comment il lit, les limites connues, qui l'a écrit
```

`<mode>` est le nom du mode de lancement, en minuscules (`systemd`, `docker`, `incus`).

## Les deux appels

```
lecteur present    ce mode de lancement existe-t-il sur cette machine ?   code 0 = oui, code 1 = non
lecteur unites     tout ce que ce mode fait tourner, en JSON sur la sortie standard, code 0
```

Tout autre appel rend le code 2 et un message sur la sortie d'erreur.

## Ce que `unites` rend

```json
{
  "moteurs": ["docker.service", "docker-*.scope"],
  "unites": [
    {
      "id": "catacombes-web-1",
      "etat": "en-marche",
      "sante": "ok",
      "depuis": "2026-11-29T22:14:12+01:00",
      "ecoutes": [ { "adresse": "172.18.0.7:8420", "source": "declaree" } ],
      "chemins": ["/srv/apps/catacombes/repo"],
      "revision": "4f2a91c",
      "version": "catacombes-web:local",
      "detail": null
    }
  ]
}
```

**Tous les champs sont obligatoires.** Ce que le lecteur ne sait pas vaut `null` (ou une liste vide) ; un champ
absent ou un champ en trop met la réponse hors contrat.

| Champ | Ce que c'est |
|---|---|
| `id` | L'identifiant de l'unité dans ce mode. Stable d'un appel à l'autre, unique dans la réponse. |
| `etat` | `en-marche`, `arretee`, `en-echec` ou `redemarre`. Rien d'autre. |
| `sante` | `ok`, `ko`, ou `null` si le mode n'a pas de notion de santé. |
| `depuis` | Depuis quand l'unité est dans cet état, en RFC 3339, ou `null`. |
| `ecoutes` | Les adresses `ip:port` où l'unité répond, **telles que le proxy les joint** (pour un conteneur : son adresse sur le réseau du proxy, pas un port interne). Chacune est `observee` (un port réellement ouvert) ou `declaree` (ce que le mode annonce sans l'avoir vu ouvert). |
| `chemins` | D'où vient **le code** qui tourne : l'exécutable, le dossier de travail, le dossier du projet. Des chemins absolus. **Jamais les données ni les montages** : un conteneur qui monte un dossier n'en vient pas. |
| `revision` | Le commit **qui tourne**, si le mode le sait (une étiquette d'image), sinon `null`. |
| `version` | Une désignation libre quand le code ne vient pas d'un dossier (`eclipse-mosquitto:2.0.18`), sinon `null`. |
| `detail` | Une phrase libre (la raison d'un échec), ou `null`. |
| `moteurs` | Les unités de l'hôte qui servent de moteur à ce mode, par motifs (`*` vaut n'importe quoi). Un port publié par Docker est tenu, vu de l'hôte, par `docker.service` : c'est ce qui dit à lookout à quel mode il revient. Le plus sûr reste de rendre l'écoute dans l'unité concernée. Liste vide si le mode n'en a pas. |

Un lecteur rend **tout** ce que son mode fait tourner, sans trier : c'est lookout qui retient ce qui vient
d'une racine de production, ce qui est servi par Traefik et ce qui tient un port ouvert.

## Ce qu'un lecteur doit respecter

1. **Il ne fait que lire.** Aucune écriture, aucun démarrage, aucun arrêt, aucun ordre donné au mode de
   lancement. C'est la règle que le bac à sable ne garantit pas entièrement : voir « Ce que le bac à sable
   ne ferme pas ».
2. **Il tourne sans privilège et sans réseau.** lookout le lance dans un bac à sable : aucun nouveau privilège
   (`sudo` ne marche plus), rien ne s'écrit hors d'un dossier temporaire à lui (`$TMPDIR`) et de `/dev/null`,
   et aucun socket IPv4 ou IPv6 ne se crée (ni TCP, ni UDP, même vers la machine elle-même). **Les sockets
   Unix restent ouverts** : c'est par eux, et par des commandes locales, qu'un lecteur parle à la machine.
3. **Si lire demande un droit dangereux, il passe par un relais qui ne laisse passer que les lectures utiles.**
   Le socket de Docker donne tous les droits, et même la lecture détaillée d'un conteneur rend ses secrets : un
   lecteur Docker lit à travers un relais du socket limité à la liste des conteneurs et des réseaux. Le relais
   fait partie de « ce qu'il faut pour lire », écrit dans le LISEZMOI.
4. **Il ne devine jamais.** Ce qu'il ne sait pas vaut `null`.
5. **« Rien ne tourne » et « je n'ai pas pu lire » sont deux réponses différentes.** La première : une liste
   vide et le code 0. La seconde : le code 2 et un message sur la sortie d'erreur. lookout affiche alors
   « illisible », pas « arrêté ».
6. **Il répond en moins de 5 secondes.**

### Ce que le bac à sable ne ferme pas

**Le canal par lequel un lecteur lit est souvent aussi un canal de commande, et le bac à sable ne sait pas
distinguer les deux.** Vérifié : un programme enfermé qui peut parler au gestionnaire de services du compte
(`systemctl --user`, donc `systemd-run --user`) peut lui faire lancer n'importe quelle commande, hors du bac.
De même, le socket de Docker ou celui d'Incus, si le compte de lookout peut les ouvrir, donnent tous les
droits.

Deux conséquences :

- Pour Docker, Incus et les modes du même genre : le compte de lookout **ne doit pas** pouvoir ouvrir leur
  socket (pas dans le groupe `docker`, ni `incus-admin`), et le lecteur passe par un relais limité aux
  lectures (règle 3).
- Pour systemd, il n'y a pas de relais aujourd'hui : le lecteur `systemd` lit par `systemctl show`, et ce qui
  garantit qu'il ne fait que cela, c'est sa relecture, pas le noyau.

Le bac à sable protège donc d'un lecteur maladroit (il ne peut ni écrire, ni prendre de privilège, ni joindre
le réseau), pas d'un lecteur malveillant. **Un lecteur est du code à qui l'on fait confiance** : il n'entre
dans la bibliothèque que par le dépôt, et n'arrive sur une machine qu'avec une mise à jour voulue de lookout.

### Les deux moyens

Le bac à sable a deux moyens de fermer les fichiers, selon la machine : Landlock, ou bubblewrap quand le noyau
n'a pas Landlock (celui de Raspberry Pi OS, par exemple). Un lecteur doit marcher avec les deux ; la trousse
dit lequel a servi, et `LOOKOUT_BAC_MOYEN=landlock` ou `bwrap` force l'un ou l'autre pour l'essayer.

Ce que le bac à sable ferme aussi, et qui surprend : avec Landlock, un lecteur ne peut pas lire
`/proc/<pid>/cwd`, `/proc/<pid>/exe` ni `/proc/<pid>/environ` des autres processus (le noyau l'interdit à un
processus enfermé). Ne compte donc pas dessus : interroge le mode de lancement (`systemctl show`, l'API de
Docker), pas les processus.

Le bac à sable empêche d'agir ; ce n'est pas une frontière de confidentialité complète. Un lecteur lit les
fichiers que le compte de lookout peut lire.

## Le script `essai`

```
essai demarrer <dossier> <port>    lance, dans ce mode, une unité dont le code vient de <dossier>
                                   et qui écoute sur 127.0.0.1:<port> ; rend la main une fois lancée
essai arreter  <dossier> <port>    l'arrête et ne laisse rien derrière
```

Il sert aux tests du contrat. Lui n'est pas dans le bac à sable : il agit.

## Les tests du contrat

```
lookout verifier lecteurs/<mode>
```

La trousse est la même pour tous les lecteurs. Elle lance l'unité d'essai, interroge le lecteur **dans les
conditions où lookout le lance**, et vérifie :

- `present` répond par le code 0 ou 1 ; un appel inconnu rend le code 2 et un message ;
- `unites` rend une réponse qui tient le contrat, dans le délai ;
- avant le lancement, aucune unité ne vient du dossier d'essai ;
- une fois lancée, l'unité d'essai est rendue une seule fois, `en-marche`, avec un chemin sous son dossier et
  son écoute `observee`, que personne d'autre ne réclame ;
- son `id` est le même à l'appel suivant ;
- une fois arrêtée, elle n'est plus rendue `en-marche`.

Code de sortie : 0 si le lecteur tient le contrat, 1 sinon, 3 si le mode n'existe pas sur cette machine (rien
n'a pu être vérifié).

## Publier un lecteur

1. Écris `lecteurs/<mode>/` et passe la trousse sur une machine où le mode existe.
2. Ouvre une pull request qui ne touche que `lecteurs/<mode>/`, avec la sortie de la trousse dans la description.
3. La CI rejoue la trousse là où elle le peut et fusionne seule si elle passe (voir README, « La CI »).

Corriger un lecteur suit le même chemin. Une machine utilise la bibliothèque à la version de son lookout :
elle ne reçoit un lecteur nouveau ou corrigé qu'en mettant lookout à jour.
