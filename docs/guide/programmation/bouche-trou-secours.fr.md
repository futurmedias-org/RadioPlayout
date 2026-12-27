# Bouche-trou et secours

[English](bouche-trou-secours.md) · **Français**

Quand il manque du temps avant une heure fixe, l'automation ajoute un **bouche-trou** ; quand l'antenne se tait en AUTO, le serveur lance
une **reprise de secours**. Dans les deux cas, c'est de la musique tirée avec la rotation de la station, au plus juste : jamais un tapis
seul, jamais une émission d'une heure.

## Les sources, réglables à chaud par station

| Source | Réglage | Défaut | Exemple |
|---|---|---|---|
| **Comblages courts** (trou ou reste de moins de 60 s) | `--filler-short` | aucun | `MEDLEYS_COMBLAGES` |
| **Musique longue** | `--filler-long` | la **musique de l'heure** | défaut |
| **Catégorie de secours** | `--emergency-category` | les longs, puis toute la musique | `GOLD` |

```bash
radio-server station set RADIO --filler-short MEDLEYS_COMBLAGES --filler-long default --emergency-category GOLD
radio-server station show RADIO
```

`station show` écrit « courts (trou < 60 s) : MEDLEYS_COMBLAGES « MEDLEYS COMBLAGES » », « longs : musique de l'heure (defaut) »,
« secours : GOLD « 5 Gold » ». Le même résumé est écrit au démarrage du serveur. Aucun redémarrage : les réglages sont relus à chaque
demande. `default` (ou `-`) rend la valeur par défaut ; un code inconnu est refusé. L'option `run --emergency-category` l'emporte pour un
lancement.

La **musique de l'heure**, ce sont les catégories musicales des lignes du LOG de l'heure du trou (à défaut, celles des créneaux de son
horloge).

## Les règles de choix

- **Uniquement de la musique** (nature Musique), sauf dans une catégorie de comblages courts configurée, où tout élément jouable est
  accepté.
- **7 minutes au plus** : jamais une émission.
- Jamais un tapis, un jingle, un identifiant, un voice track, une pub, un flux ou une commande (hors comblage configuré).
- Jamais une fiche hors diffusion, un fichier manquant, une ligne déjà en attente dans la playlist.
- Jamais une catégorie dont le nom ou le code commence par « > » ou par « Z_ » / « Z » suivi d'un séparateur (« Z_HORS_DIFFUSION_COMBLAGE »,
  « Z ARCHIVES » ; « Zouk » reste diffusable), **sauf si elle est configurée explicitement**.
- **Rotation de la station** : séparations et pénalités de la génération, historique de diffusion, LOG planifié et playlist compris ; chaque
  titre retenu entre dans l'historique pour le suivant.

## Au plus juste, plusieurs titres

À chaque pas, dans l'ordre des sources (courts pour un reste de moins de 60 s, puis longs, secours, toute la musique), le générateur prend
le **plus court qui couvre le reste** du trou ; à défaut un titre de la source, et il recommence jusqu'au top. **Seul le dernier est coupé
en fondu** par l'heure fixe. Si la suite ne suffit pas (source épuisée), le moteur redemande quand le reste approche (huit demandes au plus
par heure fixe).

## La reprise de secours

Le détecteur de silence mesure la sortie hors du thread audio : **10 s sous −50 dBFS** (réglable par `--silence-dbfs` et
`--silence-seconds`). Quand le serveur tient l'antenne en AUTO :

1. déclencheur **Silence** du moteur d'actions (l'exploitant décide en premier) ;
2. après 5 s de grâce : élément suivant, ou reprise si rien ne joue ;
3. playlist vide : **remplissage de secours** (mêmes règles que le bouche-trou) ;
4. nouveau palier toutes les 15 s tant que le silence dure.

Chaque étape est un incident ; le retour du son journalise la durée du trou. **En ASSIST, en LIVE ou quand un studio tient l'antenne :
incident seulement**, jamais d'action.

## Contrôler

```bash
docker compose logs radio-server | grep -E "Bouche-trou|Secours"
```

Exemples : « Bouche-trou (catégorie MEDLEYS COMBLAGES, 1 titre) avant l'heure fixe 19:00 : trou de 0:42 (« … ») », « Bouche-trou
(musique de l'heure : 2 Superhit / 3 Hit, 12 titres) … », « Secours : 5 titre(s) de catégorie de secours 5 Gold (…) ». Jamais « Bed - … »
ni une émission. Dans la playlist, les lignes portent la note « bouche-trou avant l'heure fixe 19:00 » ou « secours : … ».

Décisions : [ADR-0011](../../adr/0011-programmation-musicale.fr.md) (complément « source des bouche-trous »),
[ADR-0015](../../adr/0015-securite-antenne-logger-reporting.fr.md).
