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
| `moteurs` | Les unités de l'hôte qui servent de moteur à ce mode, par motifs (`*` vaut n'importe quoi) : `docker.service`, `docker-*.scope`. Un port publié par Docker est tenu, vu de l'hôte, par `docker.service`, et le lecteur d'un autre mode (systemd) le rend donc lui aussi. lookout retire leurs écoutes aux unités des autres modes qui correspondent à un moteur déclaré : elles reviennent aux unités de ce mode-ci, qui doivent donc les rendre elles-mêmes. Liste vide si le mode n'en a pas. |

Un lecteur rend **tout** ce que son mode fait tourner, sans trier : c'est lookout qui retient ce qui vient
d'une racine de production, ce qui est servi par Traefik et ce qui tient un port ouvert.

## Ce qu'un lecteur doit respecter

1. **Il ne fait que lire.** lookout le lance à chaque fois qu'on regarde ce qui tourne : regarder ne doit rien
   changer à la machine. Aucun démarrage, aucun arrêt, aucun ordre donné au mode de lancement, aucune écriture
   en dehors d'un cache à lui s'il en a vraiment besoin. Attention aux démons activés par leur socket : ouvrir
   le socket d'un Docker arrêté le démarre. Un lecteur vérifie d'abord que le démon tourne, et sinon rend le
   code 2 sans toucher au socket (voir `lecteurs/docker/`).
2. **Il ne devine jamais.** Ce qu'il ne sait pas vaut `null`.
3. **« Rien ne tourne » et « je n'ai pas pu lire » sont deux réponses différentes.** La première : une liste
   vide et le code 0. La seconde : le code 2 et un message sur la sortie d'erreur. lookout affiche alors
   « illisible », pas « arrêté ».
4. **Il répond en moins de 5 secondes.** Passé ce délai, lookout l'arrête avec tout ce qu'il a lancé.

Pour lire, un lecteur est libre : il tourne avec les droits du compte de lookout, sans enfermement. Il peut
interroger le mode de lancement par son socket ou son API, lire `/proc`, lancer les commandes de la machine,
se servir de `sudo` si le compte de lookout l'a. Son LISEZMOI dit ce dont il a besoin.

**Un lecteur est donc du code à qui l'on fait confiance.** Il n'entre dans la bibliothèque que par le dépôt, et
n'arrive sur une machine qu'avec une mise à jour voulue de lookout. Ce choix est celui du propriétaire de
lookout (décembre 2026) : les lecteurs ne viennent que de ses propres sessions, qui ont déjà tous les droits
sur ses machines, et un enfermement les limitait sans rien protéger. Le jour où la bibliothèque accepterait un
lecteur venu d'ailleurs, il serait relu de près avant d'entrer.

## Le script `essai`

```
essai demarrer <dossier> <port>    lance, dans ce mode, une unité dont le code vient de <dossier>
                                   et qui écoute sur 127.0.0.1:<port> ; rend la main une fois lancée
essai arreter  <dossier> <port>    l'arrête et ne laisse rien derrière
```

Il sert aux tests du contrat. Lui agit : il lance et arrête, mais seulement son unité d'essai.

## Les tests du contrat

```
lookout verifier lecteurs/<mode>
```

La trousse est la même pour tous les lecteurs. Elle lance l'unité d'essai, interroge le lecteur comme lookout
le fait, et vérifie :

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
