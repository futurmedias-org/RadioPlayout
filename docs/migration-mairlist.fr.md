# Migration depuis mAirList

[English](migration-mairlist.md) · **Français**

`radio-server migrate-mairlist` reprend une base mAirList (schéma v24, MariaDB ou MySQL) dans la base du serveur : catégories,
médiathèque, marqueurs, attributs, masques de diffusion, règles de rotation, séquences musicales, horloges, grille, écrans
publicitaires, campagnes et historique de diffusion. La commande est **idempotente** (relancer met à jour, rien ne double) et
**n'écrit jamais dans la base source**. Tout ce qui ne se traduit pas est écrit dans le rapport, jamais perdu en silence.
Décision et détail des conversions : [ADR-0032](adr/0032-migration-mairlist.fr.md).

Rien n'est propre à une station dans l'importateur : la famille de chaque dossier (musique, habillage, pub…), les dossiers de
rotation prioritaires et les codes des listes d'écran sont **déduits des noms** par défaut, et se corrigent par un **fichier de
correspondance** (`--mapping`), généré puis relu avec `--print-mapping`.

## Procédure

Les exemples supposent une station `RADIO` déjà créée (`radio-server station add RADIO "Ma radio"`) et une médiathèque montée sous
`/srv/audio`. Dans un conteneur, la commande est `/app/radio-server` (`docker compose exec radio-server /app/radio-server …`,
`kubectl exec deploy/<release> -c radio-server -- /app/radio-server …`). Sur un hôte Ubuntu 26.04 (noyau 7.0), une commande lancée par
`kubectl exec` peut s'arrêter sans message au bout de quelques secondes (code 139) : la lancer dans un pod ponctuel (docs/kubernetes.md,
« Précautions et limites »). L'historique de diffusion n'étant importé qu'une fois, un import interrompu pendant l'as-run laisse des
lignes `Source = mairlist` à supprimer avant de recommencer.

1. **Médias** : copier les stockages mAirList sous la racine de la médiathèque (`rsync`, `rclone`), en gardant l'arborescence de
   chaque stockage (`D:\mairlist\Musique\…` → `/srv/audio/Musique/…`).
2. **Base source** : exporter les tables utiles de la base mAirList, sans la table `playlist` (heures déjà jouées, volumineuse) :

   ```bash
   mariadb-dump --single-transaction --quick <base_mairlist> items item_folders folders item_cuemarkers item_attributes \
     item_restrictions playlistlog playlist_info folder_config config station_config musictemplates musictemplate_assignment \
     templates template_assignment subplaylists item_campaigns item_campaign_entries item_campaign_stations storages > mairlist.sql
   ```

   puis la charger dans une base `mairlist_src` lisible par le compte du serveur :

   ```bash
   mariadb -e "CREATE DATABASE mairlist_src CHARACTER SET utf8mb4; GRANT SELECT ON mairlist_src.* TO 'radio'@'%';"
   mariadb mairlist_src < mairlist.sql
   ```

3. **Correspondance** : écrire celle que l'importateur déduit, la relire et la corriger.

   ```bash
   SRC="Server=mariadb;Database=mairlist_src;User=radio;Password=…;CharSet=utf8mb4"
   radio-server migrate-mairlist RADIO --source "$SRC" --print-mapping > correspondance.json
   ```

   Le fichier est commenté (chemin de chaque dossier, règle appliquée). Un dossier racine sans famille reconnue apparaît en `Other`
   avec la mention « à préciser » : lui donner sa famille. La [section suivante](#fichier-de-correspondance) décrit le format.
4. **Simulation** : compter sans rien écrire.

   ```bash
   radio-server migrate-mairlist RADIO --source "$SRC" --root /srv/audio --mapping correspondance.json --dry-run
   ```

   Le rapport donne les compteurs, la **correspondance appliquée** et les avertissements ; il est écrit en entier dans
   `/tmp/migrate-mairlist-<date>.txt` (voir [Rapport](#rapport)). À lire : éléments ignorés, fichiers absents, dossiers « Other »,
   commandes et flux désactivés, affectations « Special ».
5. **Import** : la même commande sans `--dry-run`. Relancer après une correction met à jour.
6. **Scan** : `radio-server scan RADIO --keep-metadata` complète format, sonie, forme d'onde et fichiers manquants **sans écraser** les
   titres, artistes, albums et années curés dans mAirList.
7. **Vérification** : `program clocks RADIO`, `program sequences RADIO`, `program lists RADIO`, `program campaigns RADIO --all`,
   `program rules RADIO`, `program category-rules RADIO`, puis `program generate RADIO <yyyy-MM-dd> 24` et comparer une journée
   à la même journée dans mAirList (mêmes dossiers aux mêmes positions, durées d'écran, séparations respectées).

## Options

| Option | Rôle |
|---|---|
| `--source "<connexion>"` | Chaîne de connexion MySqlConnector de la base mAirList (lecture seule). Obligatoire. |
| `--root <dossier>` | Racine locale des médias : remplace le préfixe des stockages mAirList. Obligatoire pour importer. |
| `--prefix "<chemin>"` | Préfixe commun des stockages mAirList (`defaultLocation`), par exemple `D:\mairlist`. Par défaut : le dossier commun à tous les stockages de la base (un seul stockage : son dossier parent). |
| `--mapping <fichier>` | Fichier de correspondance (JSON, commentaires admis). Sans lui : règles par nom intégrées. |
| `--screen-prefix <X>` | Préfixe des codes de listes d'écran (défaut `ECRAN` : `ECRAN15`, `ECRAN45`) ; l'emporte sur celui du fichier. |
| `--print-mapping` | Écrit la correspondance déduite (JSON commenté) sur la sortie standard et s'arrête ; `--root` inutile. |
| `--dry-run` | Simulation : compteurs et correspondance, rien n'est écrit ; règles, horloges, grille, campagnes et as-run ne sont pas évalués (ils dépendent des identifiants créés). |
| `--no-asrun` | Ne reprend pas l'historique de diffusion (`playlistlog`). |
| `--asrun-from yyyy-MM-dd` | Historique à partir de cette date locale seulement. |
| `--no-check-files` | Ne vérifie pas la présence des fichiers sous `--root` (copie des médias pas finie) ; le scan corrigera. |

`clock screens <station> [--from-mairlist --source "…"] [--mapping …] [--screen-prefix …] [--dry-run]` utilise la même
correspondance pour placer les créneaux « Écran » dans des horloges déjà importées (complément de l'ADR-0032 du 2026-09-30).

## Fichier de correspondance

JSON, commentaires `//` et virgules finales admis, propriétés inconnues refusées (une faute de frappe arrête la commande avec un
message clair). Toutes les propriétés sont facultatives. Les clés de dossier, de stockage et de sous-playlist sont **l'identifiant
mAirList** (`idx`) ou **le nom**, sans tenir compte de la casse.

```jsonc
{
  // Familles imposées : le dossier et tous ses sous-dossiers (sauf règle de sous-dossier ou dossier imposé plus bas).
  "folders": {
    "1": "Music",              // 1 MUSIQUE
    "2": "Jingle",             // 2 HABILLAGE
    "Émissions": "Other",
    "Chroniques": "News"
  },
  // Famille par défaut des racines de scan créées pour chaque stockage.
  "storages": { "Bruitages": "Jingle" },
  // Règles par nom supplémentaires, essayées avant les règles intégrées (motifs séparés par « | », sans accents ni casse).
  "rootRules": [ { "match": "podcast|replay", "kind": "Other" } ],
  "subfolderRules": [ { "match": "liner", "kind": "Sweeper" } ],
  // false : seules les familles et règles de ce fichier s'appliquent.
  "builtInRules": true,
  // Dossiers de rotation, du plus prioritaire au moins prioritaire : catégorie principale d'un titre rangé dans plusieurs dossiers.
  "rotationFolders": [ "7", "6", "5", "Classiques" ],
  // Listes d'écran : préfixe des codes et listes imposées par sous-playlist (code et/ou minute d'insertion).
  "screenCodePrefix": "ECRAN",
  "screens": {
    "1": { "code": "ECRAN15", "minute": 15 },
    "Écran spécial": { "code": "SPECIAL", "minute": null }
  }
}
```

Familles possibles (`kind`) : `Music`, `Jingle`, `Id` (indicatif, top horaire), `Sweeper`, `Ad`, `News`, `Voicetrack`, `Bed`,
`Stream`, `Command`, `Other`.

Ordre de décision pour un dossier, du plus fort au plus faible :

1. le dossier lui-même est dans `folders` ;
2. c'est un sous-dossier et son nom correspond à une règle de sous-dossier (`subfolderRules`, puis règles intégrées) ;
3. on remonte vers la racine : le premier parent qui est dans `folders` ou dont le nom correspond à une règle de sous-dossier donne
   sa famille ;
4. le nom de la racine correspond à une règle de racine (`rootRules`, puis règles intégrées) ;
5. sinon `Other`, signalé dans le rapport.

`--print-mapping` écrit les racines et les seuls sous-dossiers dont la famille diffère de celle de leur parent : relu tel quel, il
redonne exactement les mêmes décisions, et un dossier créé plus tard dans mAirList reste couvert par les règles par nom.

## Règles par défaut

Sans fichier de correspondance (ou pour ce qu'il ne précise pas) :

| Élément | Règle intégrée |
|---|---|
| Dossier racine | `musique`, `music`, `titres`, `chansons`, `songs` → Music · `habillage`, `jingle`, `jing`, `imaging`, `identite` → Jingle · `pub`, `publicite`, `advert`, `spots`, `annonceurs`, `commercial` → Ad · `voice`, `voix` → Voicetrack · `info`, `news`, `journal`, `flash` → News · `tapis`, `bed` → Bed · `flux`, `stream`, `relais` → Stream · `script`, `commande`, `command` → Command · sinon Other (la première règle qui correspond l'emporte) |
| Sous-dossier | hérite de son parent ; `sweeper` → Sweeper ; `top horaire`, `station id`, `stationid`, `identifiant` → Id |
| Stockage (racine de scan) | mêmes règles que les dossiers racines, sur le nom du stockage |
| Catégorie principale d'un titre dans plusieurs dossiers | le dossier de rotation le plus prioritaire : ceux que tirent les modèles musicaux puis les modèles d'heure, dans leur ordre d'apparition ; sinon le dossier le plus précis (le plus profond), les corbeilles (`corbeille`, `trash`, `poubelle`) en dernier |
| Préfixe des stockages | dossier commun à tous les `defaultLocation` |
| Liste d'écran d'une sous-playlist | minute lue dans le nom (`Écran pub H15`, `PUB - H45`, `Écran de 14h30` → 30, `Écran :45`) → code `ECRAN` + minute et événement d'insertion à cette minute ; sans minute : code tiré du nom (12 caractères), sans insertion automatique |
| Code d'une catégorie | nom sans accents ni préfixe numérique, en majuscules (`1 Nouveauté` → `NOUVEAUTE`), dédoublonné par suffixe `_2` |

Le préfixe `ECRAN` remplace l'ancien code `PUB15` / `PUB45` : pour garder les codes d'une base déjà importée avec eux, relancer
avec `--screen-prefix PUB` (ou `"screenCodePrefix": "PUB"` dans le fichier), sinon de nouvelles listes seraient créées à côté.

## Rapport

```
SIMULATION mAirList en 4,2 s
  avertissements                     37
  categories creees                 412
  elements crees                   8150
  elements en doublon de fichier      3
  elements ignores                   25
  elements multi-dossiers            68
  fichiers absents                   12
  racines de scan                     7
Correspondance appliquee :
  préfixe des stockages mAirList : « D:\mairlist » (déduit, --prefix pour l'imposer) → /srv/audio
  dossier #1 « 1 MUSIQUE » → Music (imposé par la correspondance)
  dossier #2 « 2 HABILLAGE » → Jingle (règle « habillage|jingle|jing|imaging|identite »)
  dossier #228 « SWEEPERS » → Sweeper (règle « sweeper »)
  dossier #140 « BRUITAGES » → Other (aucune règle ne correspond : à préciser (folders))
  stockage « Musique » → racine de scan /srv/audio/Musique (Music)
  dossiers de rotation (tirés par les modèles) : « 6 Superhit », « 5 Hit », « 7 Nouveauté », « 9 Classiques »
  sous-playlist « Écran pub H15 » → liste ECRAN15, insérée à H+15
37 avertissement(s), rapport complet dans /tmp/migrate-mairlist-20261030-101500.txt
```

Le fichier complet reprend les compteurs, toute la correspondance et chaque avertissement (5 000 au plus). Un import réel écrit
le fichier dès qu'il y a un avertissement.

## Ce qui est repris, et comment

mAirList fabrique une heure en croisant un **modèle d'heure** (`templates` : structure, début et fin d'heure, blocs musicaux,
écrans, remplissage), un **modèle musical** (`musictemplates` : pour chaque bloc, la suite des dossiers à boucler) et un **tirage
par pénalités** dans chaque dossier (séparations artiste, titre et piste, budget `MaxPenalty`, surcharges par dossier). Les écrans
publicitaires sont des sous-playlists remplies depuis les campagnes. Radio Playout a les mêmes notions : horloges, séquences
musicales, règles de rotation par pénalités, listes d'écran et campagnes.

| mAirList | Radio Playout |
|---|---|
| `items` + `storages` | éléments de la médiathèque ; une racine de scan par stockage, chemins re-basés sur `--root` ; `totalduration` → durée, `amplification` → gain forcé |
| `item_cuemarkers` | marqueurs (secondes → ms) : CueIn/Out, `StartNext` → segue, `Ramp1-3` → intro 1-3, HookIn/Fade/Out, Outro, `FadeOut` → durée de fondu depuis la fin, `FadeIn` → durée depuis le cue-in, boucle ; une paire incohérente est abandonnée, jamais corrigée |
| `item_attributes` | Année, Genre, BPM, Mood, Langue, ISRC, Album, Album Artist, Éditeur, Copyright / Label, Compositeur, Lyricist → champs de la fiche ; le reste dans le commentaire |
| `folders` / `item_folders` | un dossier = une catégorie, arbre conservé, famille selon la correspondance ; un élément dans plusieurs dossiers prend le dossier de rotation le plus prioritaire, les autres appartenances sont comptées et signalées |
| `item_restrictions` (168 h) | masque de diffusion de 168 heures et période de validité ; mAirList commence au lundi 0 h, Radio Playout au dimanche |
| `config` / `folder_config` | règles de rotation (heures → minutes, pénalités × 10, `MaxPenalty`) ; une surcharge de dossier vaut pour sa catégorie et ses descendants sans surcharge propre |
| `musictemplates` + affectations | séquences musicales (blocs → catégories) ; un élément fixe dans une séquence est signalé |
| `templates` + affectations | horloges (Random → tirage, MusicBlock → remplissage jusqu'au temps cumulé, sous-playlist → créneau « Écran » enchaîné, Advertising → écran pub, AutoHookContainer → extraits à venir, Specific → élément fixe, début et fin d'heure → repères souples) ; grille jour × heure ; affectations « Special » signalées |
| `subplaylists` | listes d'écran (durée cible) et événement horaire d'insertion à la minute de l'écran |
| `item_campaigns` / `item_campaign_entries` | campagnes (période, priorité, activation), passages jour × heure × écran |
| `playlistlog` | as-run (heure locale → UTC, source `mairlist`, auditeurs) et compteurs de diffusion : la mémoire de séparation existe dès le premier jour ; repris une seule fois |
| `Command` (scripts `.mls`), `Stream` sans URL | importés **désactivés**, raison en commentaire : à recréer en actions ou à compléter |

Non repris : la table `playlist` (heures déjà jouées : l'as-run suffit, la génération se rejoue), les comptes et verrous
d'édition (les comptes du serveur existent déjà), les enveloppes de volume, les éléments composites (`Package`, `Container`).
