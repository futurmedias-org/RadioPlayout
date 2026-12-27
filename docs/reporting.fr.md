# Journal de diffusion et relevés de droits

[English](reporting.md) · **Français**

Le journal de diffusion (as-run) est écrit par l'antenne (serveur ou studio qui tient l'antenne) dans la table `AsRun`,
une ligne par élément réellement diffusé (heure de départ UTC, durée jouée, source, note « coupé » le cas échéant).
Les exports le croisent avec la médiathèque pour les données de droits : auteur, compositeur, éditeur, label, ISRC.

Redémarrage du serveur pendant un titre (complément ADR-0008 du 2026-10-03) : le titre repris compte **une** fois (même départ, donc même
clé), écrit à sa fin avec la durée réellement diffusée (sans le trou de l'arrêt) et la note « repris après redémarrage (arrêt de 6 s) » ;
un titre non repris (fin trop proche, heure fixe passée pendant l'arrêt) est écrit à la reprise avec la note « interrompu (redémarrage) »
et la durée diffusée jusqu'à l'arrêt.

Avec le flux de secours (complément ADR-0051 du 2026-11-08), le secours n'écrit rien : ce qu'il a joué entièrement pendant l'arrêt n'est
pas au journal (ligne de playlist notée « passé pendant l'arrêt (flux de secours) » ; un incident par ligne, durable, avec son type et son
heure prévue : « Passé pendant l'arrêt (flux de secours) : publicité « … », prévu à 21:30:49 », à croiser pour les preuves de passage). Le titre
que le serveur rejoint en cours de route est écrit une fois, avec la durée diffusée par le serveur et la note « repris à 0:02 après
redémarrage (début pendant l'arrêt) ». Aucun titre n'est compté deux fois.

## Commandes

```bash
radio-server report summary RADIO 2026-09-01 2026-10-01
radio-server report export RADIO 2026-09-01 2026-10-01 --format sacem --out /var/lib/radio-server/exports
radio-server report export RADIO 2026-09-21 2026-09-22 --format xml
```

Les dates sont des jours locaux de la station (borne de fin exclue). Sans `--out`, le fichier est écrit dans le dossier courant
sous le nom `<station>-<format>-<aaaammjj>-<aaaammjj>.csv|xml`. En conteneur (système de fichiers en lecture seule), passer `--out` sur le
volume de données, par exemple `/var/lib/radio-server/exports`, puis récupérer le fichier (`docker compose cp`, `kubectl cp`).

## Formats

Tous les CSV : séparateur `;`, UTF-8 **avec BOM** (Excel français), fin de ligne CRLF, champs contenant `;` `"` ou un retour à
la ligne entre guillemets doublés. Les relevés de droits ne contiennent que la musique (`Kind = Music`) ; le CSV et le XML
génériques contiennent tout (jingles, pubs, infos, voice tracks).

| Format | Colonnes | Dates | Durée |
|---|---|---|---|
| `csv` | DebutUTC, DebutLocal, Type, Titre, Artiste, Auteur, Compositeur, Editeur, Label, ISRC, DureeJouee, DureeElement, Source, Note | `yyyy-MM-dd HH:mm:ss` | `hh:mm:ss` |
| `sacem` (France) | Date, Heure, Titre, Interprete, Auteur, Compositeur, Editeur, Duree, ISRC, Label | `dd/MM/yyyy`, `HH:mm:ss` | `hh:mm:ss` |
| `sabam` (Belgique) | Datum/Date, Uur/Heure, Titel/Titre, Uitvoerder/Interprete, Auteur, Componist/Compositeur, Uitgever/Editeur, Duur/Duree (s), ISRC, Label, Radio | `yyyy-MM-dd`, `HH:mm:ss` | secondes entières |
| `suisa` (Suisse) | Sendedatum, Sendezeit, Titel, Interpret, Autor, Komponist, Verlag, Dauer, ISRC, Label, Sender | `dd.MM.yyyy`, `HH:mm:ss` | `hh:mm:ss` |
| `xml` | `<asrun version="1" station fromUtc toUtc timeZone><entry startedUtc startedLocal kind><title/><artist/><author/><composer/><publisher/><label/><isrc/><playedMs/><durationMs/><source/><note/></entry>…` | ISO 8601 | ms |

Les sociétés de gestion acceptent des relevés tabulaires ; ces gabarits reprennent les colonnes qu'elles demandent, dans un ordre
lisible. Si un portail impose un gabarit exact (en-têtes, codes), l'ajuster ici (`ReportService.Export`) : c'est un rendu pur, testé.

## Données manquantes

`report summary` compte les titres musicaux diffusés sans auteur, compositeur ou ISRC (`MissingRightsData`). Les tags de fichiers
fournissent le compositeur (TCOM) et l'ISRC (TSRC) quand ils existent ; l'auteur des paroles n'est pas dans les tags génériques :
il se renseigne dans la médiathèque (champs `Author`, `Composer`, `Publisher`, jamais écrasés par un nouveau scan).
La migration mAirList (jalon 13) reprendra ces champs de la base existante quand ils y sont.

## Conservation

Le journal n'est jamais purgé automatiquement. L'enregistreur d'antenne (audio logger) conserve 62 jours par défaut, un fichier
MP3 par heure locale : `<racine>/<station>/<aaaa-MM-jj>/<HH>.mp3`.
