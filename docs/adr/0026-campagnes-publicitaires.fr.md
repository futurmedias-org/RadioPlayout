# ADR-0026 — Campagnes publicitaires : réservations jour × heure × écran, remplissage des écrans, preuve de passage

[English](0026-campagnes-publicitaires.md) · **Français**

**Date** : 2026-09-22 · **Statut** : accepté · **Origine** : analyse d'une base mAirList de production

## Contexte
Chez mAirList, un écran pub (`AdContainer` à H+15 et H+45) se remplit depuis les campagnes : `item_campaigns` donne le spot, la période et
la priorité ; `item_campaign_entries` donne la grille des passages réservés (jour × heure × écran). Les écrans sont ouverts et fermés par des
jingles fixes et complétés par des « comblages » (enchaînements courts) jusqu'à une durée cible (80 s dans la base de la station pilote). Chez nous, les écrans étaient des
listes séparées (`LogList` PUB15 / PUB45, ADR-0020) remplies à la main ou par une horloge ordinaire : aucune notion de réservation, pas de
preuve de passage par annonceur.

## Décision
- **Une campagne = un spot + une période + une priorité + une grille de passages.** `AdCampaign` (station, nom, annonceur, `MediaItemId`
  du spot, dates locales incluses, priorité, active, notes) et `AdCampaignSlot` (jour de semaine, heure locale, écran = `LogListId`,
  nombre de passages dans l'écran). Une campagne peut réserver plusieurs écrans ; un écran peut être la liste principale (0).
- **Le créneau d'horloge `AdBreak` est le seul point d'entrée des réservations.** À la génération d'une liste, ce créneau place les spots
  réservés pour cet écran, ce jour et cette heure (période respectée), **par priorité décroissante puis nom**, chacun autant de fois que
  réservé. `MaxItems` plafonne l'écran : le surplus est écrit dans le rapport (« écran plein : non placés … »), jamais perdu en silence.
  Aucune réservation → information écrite, écran vide ; spot introuvable ou fichier manquant → erreur nominative.
- **La durée cible d'un écran est portée par la liste** (`LogList.TargetMs`, `program list add … --target 80`) : le remplissage (`Fill`)
  et les conflits de durée se calculent sur cette cible au lieu de l'heure ; un écran plus court que sa cible est un **avertissement**
  (pas une erreur : rien ne se tait à l'antenne, l'écran est inséré par l'événement `InsertList`), un écran plus long reste signalé.
  L'horloge d'écran type : jingle d'ouverture → `AdBreak` → `Fill` comblage jusqu'à la cible → jingle de fermeture.
- **Preuve de passage depuis l'as-run** : `CampaignReportAsync` compte les réservations de la période (grille × jours de la campagne,
  heure locale de la station) et les passages réels du spot (`AsRun`, même `MediaItemId`), liste horodatée comprise. Le rapport ne
  rapproche pas ligne à ligne réservation et diffusion : le spot peut aussi passer hors écran (cart, insertion à la main) et cela compte.
- **Éditeur dans Programmation** (onglet CAMPAGNES) : liste des campagnes en cours (terminées sur demande), fiche, spot choisi parmi les
  éléments de type Pub de la médiathèque, grille 7 × 24 cliquable par écran (clic = réserver / libérer, clic droit = un passage de plus,
  en-têtes = colonne ou ligne entière), compteur « n passages/semaine · m sur la période », rapport de diffusion en place.
- **Import mAirList** : `program campaign import <station> <fichier.csv>` (`Nom;Annonceur;spot;début;fin;priorité;liste;jours;heures[;count]`),
  produit depuis `item_campaigns` / `item_campaign_entries` avec l'outil de migration (jalon 13), après conversion des spots.

## Écarté
- **Remplir les écrans sans créneau `AdBreak`** (implicite dès qu'une liste a des réservations) : contraire à la règle « aucune source
  implicite » ; l'horloge dit où vont les spots, et une liste peut mêler réservations et habillage fixe.
- **Un moteur d'optimisation** (répartition automatique des passages d'un contrat sur la période, équilibrage des annonceurs) : mAirList
  ne le fait pas non plus ; la grille explicite est ce que le trafic vend. À revoir avec un vrai cahier des charges commercial.
- **Réserver un spot par heure sans écran** (liste principale) : possible techniquement (écran = 0), mais le créneau `AdBreak` doit exister
  dans l'horloge principale ; documenté, non poussé.
- **Rapprochement réservation ↔ diffusion ligne à ligne** : demanderait l'identifiant de campagne sur chaque ligne de log et d'as-run ;
  le libellé `PUB · <campagne>` sur les lignes générées suffit à la lecture, le décompte par spot suffit à la facturation.

## Conséquences
- Migration EF `AdCampaigns` (tables `AdCampaigns`, `AdCampaignSlots`, colonne `LogLists.TargetMs`) ; contrat compatible (`ClockSlotKind.AdBreak = 5`,
  `LogListDto.TargetMs` optionnel, DTO `AdCampaignDto` / `AdCampaignReportDto`).
- `LogGenerator.GenerateHour(hour, clock, gridTemplate, logListId, targetMs)` ; `GenerationContext.Campaigns` ; `HourTiming.Apply(…, targetMs)`.
- API `GET/PUT /campaigns`, `DELETE /campaigns/{id}`, `GET /campaigns/{id}/report?from&to`. CLI `program campaigns`, `campaign add|book|unbook|remove|report|import`.
- Client : `ILogStore` campagnes, `CampaignEditorViewModel` + `CampaignEditorPanel`, lancement `--campaigns`.

## Complément 2026-11-11 : retirer un écran d'une heure

« Retirer l'écran de cette heure » (contrat 1.29, `DELETE S/log/hours/{hour}/screens/{listId}`, droit `programmation.log`, audit
`log.screen.remove` qui nomme les spots retirés), pour toute heure planifiée, libre ou non (le besoin vient de l'heure libre, ADR-0011 du même
jour : une émission longue qui ne doit pas être coupée par l'écran de :15).
- **Ce qui se passe** : l'heure de l'écran est vidée dans sa liste (édition « modifiée à la main ») ; ses copies quittent l'heure principale,
  son heure n'est plus intégrée, son événement `InsertList` n'insère plus rien (heure sans ligne) et le temps réservé pour lui dans l'heure
  principale est rendu. Les autres heures de l'écran ne bougent pas.
- **Campagnes** : rien ne change dans la campagne. La réservation reste (le relevé compte « réservé » d'après `AdCampaignSlots`) ; le spot retiré
  ne passe pas, le relevé compte donc un passage de moins (« diffusé » d'après l'as-run). Pas de report automatique sur une autre heure.
- **Refus** (409) : heure principale chargée dans la playlist d'antenne (on retire alors les lignes dans la playlist) ou passée, écran déjà inséré
  par son événement.
- **Limite** : une génération qui écrase la liste de l'écran sans « garder les heures modifiées à la main » fait revenir l'écran (tranche 2).

## Complément 2026-11-17 : les écrans se retouchent depuis l'heure (contrat 1.34)

L'opérateur travaille dans l'heure principale du LOG ; les écrans pub intégrés y sont des blocs (lignes consécutives du même écran, habillage
d'entrée et de sortie compris, `ScreenBlocks` dans le contrat, partagé avec le poste). Trois gestes s'y ajoutent, tous au droit
`programmation.log`, la liste de l'écran faisant toujours foi.
- **Retirer un spot de l'écran** (`DELETE S/log/hours/{hour}/screens/{listId}/entries/{entryId}`, audit `log.screen.line.remove`) : la ligne retirée
  dans l'heure de l'écran est celle du **même rang** que la copie désignée, jamais une recherche par élément (un spot peut figurer deux fois), et
  seulement si les copies sont à jour (`ScreenIntegration.SameContent`, sinon 409 « l'écran a changé »). L'ordre de l'heure d'écran et des copies
  reste le même : le chargeur relie toujours la copie k à la ligne k (`MarkScreensLoadedAsync`), la facturation reste juste. Campagne : la
  réservation reste, le relevé compte un passage de moins (Q3 : pas de mention « retiré à la main » dans le relevé) ; l'audit nomme le spot et la
  campagne (libellé `PUB · <campagne>`), et une note d'information est posée dans l'heure de l'écran, gardée aux éditions suivantes.
- **Retirer l'écran de cette heure** : inchangé (complément du 2026-11-11), mais d'un seul tenant (voir plus bas). Après ce retrait voulu (heure
  d'écran vide, modifiée à la main), le conflit `ScreenMissing` de l'heure principale est une information (Q6), plus un avertissement.
- **Déplacer l'écran entier** (`POST S/log/hours/{hour}/screens/{listId}/move`, audit `log.screen.move`) : l'heure de l'écran ne change pas. Son
  heure fixe ou souple reste **au même instant** (Q1) : la ligne ordinaire qui prend sa place en hérite, comme pour une ligne déplacée ; sans elle,
  l'écran la perd (jamais un repère au mauvais endroit). Jamais au milieu d'un autre écran. Une retouche ultérieure de l'écran garde sa nouvelle
  place (`ScreenIntegration.Refresh` réinsère à l'indice de la première copie). Pas de réordonnancement des spots depuis l'heure (Q4), pas de
  déplacement vers une autre heure (Q5 : « Retirer » puis « Insérer »).

**Écriture face au chargeur.** Jusqu'ici, une édition lisait l'état de l'heure dans un contexte, puis écrivait ; le retrait d'un écran écrivait
l'écran, puis l'heure principale, en deux commits. Le chargeur pouvait charger l'heure entre les deux : copies périmées à l'antenne et
rapprochement faux. Désormais toute édition d'heure (`EditAsync`) se fait dans **une transaction** qui commence par prendre l'heure :
`UPDATE LogHours SET Version = Version + 1 WHERE Id = @id AND State IN (0, 2) [AND Version = @attendue]` (`ClaimHourAsync`). Zéro ligne :
409 (« vient d'être chargée », ou « modifiée entre-temps »), rien n'est écrit. Une heure d'écran intégrée (état 2), ou un geste depuis l'heure,
prend d'abord l'heure principale (même condition ; ordre fixe principale puis écran, celui du chargeur), et les copies suivent dans le même commit.
Le chargeur, qui écrit la même ligne pour la marquer chargée, attend la fin de la transaction (SQLite : `BEGIN IMMEDIATE` ; MariaDB : verrou de
ligne). Si le chargeur a lu l'heure **avant** la transaction et écrit après : les copies d'un écran retouché sont recréées, son écriture sur une
ligne disparue échoue (exception de concurrence d'EF), l'heure n'est pas chargée et le sera au tour suivant ; seul un déplacement pur (lignes
gardées) passerait dans l'ancien ordre, sans effet sur le rapprochement. Le chargeur lui-même n'est pas modifié.

**« Monter » la ligne qui suit un écran** : `MoveEntryAsync` ramenait toute position tombée au milieu d'un écran après lui, la ligne restait sur
place. Une ligne qui remonte passe désormais avant l'écran ; une ligne qui descend et une insertion passent après (inchangé).

### Relecture du 2026-11-17

- **Un écran remonté ne coupe plus en silence.** Son heure fixe reste au même instant sur la ligne qui prend sa place ; si ce repère couperait la
  ligne d'avant (constaté sur le moteur : un titre coupé à 2:16 au lieu de 3:45), le serveur le calcule avant d'agir (`PlanScreenMove`, à blanc
  sur une copie des lignes) : sans choix (`ScreenMoveTiming.Ask`), 409 `screen_move_cut`, rien n'est écrit ; `KeepFixed` garde la coupure,
  `MakeSoft` rend l'heure souple. L'aperçu `…/move/preview` dit la coupure ; le poste propose les deux, l'heure souple par défaut. Limite : le
  calcul ne compte pas les écrans insérés par leur événement.
- **Le chargeur aussi est conditionnel.** Il passe une heure à l'état 1 par `UPDATE LogHours SET State = 1 WHERE Id = @id AND State = @lu AND
  Version = @lue` (`LogLoader.TakeHourAsync`), dans les trois chemins (chargement automatique, heure qui suit une heure libre, « Charger une
  heure »). Une édition passée entre sa lecture et son écriture a augmenté la version : l'heure n'est pas chargée, rien n'entre dans la playlist,
  elle est relue au tour suivant ; « Charger une heure » prend l'heure avant de retirer quoi que ce soit de la playlist. Le paragraphe précédent
  (« le chargeur lui-même n'est pas modifié ») ne vaut plus.
- **Information réservée aux gestes de retrait.** « Retirer l'écran de cette heure » et le retrait du dernier spot posent une note dédiée dans
  l'heure de l'écran ; seul un écran vide portant cette note devient une information dans l'heure principale. Vidé autrement (lignes retirées dans
  la liste de l'écran, suppression de médias), l'avertissement reste. La note disparaît dès que l'écran a de nouveau des lignes.
- **Heure principale modifiée à la main** : la retouche d'un écran intégré marque aussi l'heure principale (auteur, poste, date), comme le plan
  le prévoyait ; une génération qui garde les heures modifiées à la main la garde donc aussi.
- **Prise paramétrable** (`HourClaim`) : `Planned` = `State IN (0, 2)` ; `Loaded` (point d'accroche, non utilisé ici) =
  `State = 1 AND LogListId = 0 AND NOT IsFree AND Version = @lue`, version obligatoire. `EditAsync` lit la version avant la prise dans la
  transaction et l'exige dans la prise (`versionBeforeClaim`), pour qu'une évolution pose `LoadedVersion ??= versionBeforeClaim`.
- **Les voix ne passent pas par cette prise** : enregistrer, poser ou vider une voix (`VoiceTrackService`) écrit l'heure par son propre chemin.
  Elle augmente la version (le chargeur la voit), mais n'est pas refusée par une mise à jour conditionnelle.
- Une relance de la transaction (MariaDB) rejoue la mutation : les compteurs de `ReplaceDeletedItemsAsync` repartent de zéro dans la mutation.

### Passe 2 de relecture du 2026-11-17

- **Prise et lignes d'un seul tenant** : `LogLoader.SaveTakenHourAsync` fait la mise à jour conditionnelle de l'heure et l'écriture de ses lignes
  dans une seule transaction (sous la stratégie de reprise). Si l'écriture des lignes échoue, rien n'est écrit : l'heure reste à son état d'avant
  et se charge au tour suivant (jamais « chargée » sans rien dans la playlist). « Charger une heure » n'enlève rien de la playlist avant ce
  commit : en cas d'échec, la playlist reste telle quelle.
- **L'heure principale n'est marquée « modifiée à la main » que par les gestes faits depuis l'heure** (retirer un spot, retirer l'écran ; le
  déplacement édite l'heure principale elle-même). Une retouche dans la liste de l'écran (trafic, suppression d'un média) met la copie à jour
  sans figer l'heure principale : elle reste régénérable et rechargeable.

## Complément 2026-11-17 : les écrans se retouchent depuis l'heure du LOG (contrat 1.34) — côté poste

Côté poste (le serveur est décrit dans le complément du même jour). Un écran intégré est un bloc de l'heure principale
(`ScreenBlocks`, partagé avec le serveur), choisi par son en-tête ou par une de ses lignes ; le code vit dans `LogEditorViewModel.Screens.cs`
pour rester à l'écart des autres chantiers de l'éditeur.
- **L'en-tête d'écran est une sélection à part entière** (`LogEditorViewModel.SelectedScreen`, rangée gardée par `LogPageViewModel`) :
  Suppr y retire l'écran de l'heure (geste de 1.29), Ctrl+↑ / ↓ le déplace. Sur une ligne d'écran : Suppr la retire de l'écran pour cette
  heure, Ctrl+↑ / ↓ déplace l'écran entier ; « Remplacer » reste dans la liste de l'écran. Les mêmes commandes (Suppr, Monter, Descendre)
  portent sur la sélection : libellés et infobulles du menu et de la barre suivent (« Monter l'écran », raison du gris).
- **Dernier spot (Q2)** : deux confirmations, l'écran entier d'abord (choix par défaut), puis « Retirer le spot seul ».
- **Heure fixe (Q1)** : le statut dit où elle passe (« reste au même instant : elle passe à … ») ou qu'elle est retirée, lu dans la réponse.
- **Une ligne ordinaire saute un écran entier** : la position envoyée est déjà au bord de l'écran (`ScreenBlocks.Snap`), ce qui corrige
  « Monter » la ligne qui suit un écran face à un serveur 1.30 aussi ; le statut dit la position réelle lue dans la réponse.
- **Glisser-déposer** : un écran visé compte comme un bloc (moitié haute, en-tête compris = avant lui ; moitié basse = après) et le trait se
  pose à son bord (`ListRowDrag` reçoit où poser le trait) ; un en-tête ou une ligne d'écran emmène l'écran entier. Un dépôt refusé le dit sur
  la ligne visée puis dans le statut (autre heure : « Retirer » puis « Insérer » depuis la Médiathèque ; heure chargée ; heure passée ;
  serveur trop ancien).
- **Compatibilité** : `ILogStore.SupportsScreenEditsInHour` (contrat ≥ 1.34) ; en dessous, gestes grisés avec `ScreenInHourRules.TooOld`, un
  404 sans corps se lit « serveur trop ancien ». Sans réponse (coupure, 502/503/504), `LogEditOutcomeUnknownException` : le poste dit
  « peut-être » et relit l'heure, retrait d'écran entier compris.

### Relecture du 2026-11-17

- **Écran à heure fixe déplacé** : avant d'envoyer, le poste demande l'aperçu (`ILogStore.PreviewScreenMoveAsync`) ; si l'heure fixe héritée
  couperait le titre d'avant, il demande « Garder l'heure fixe 13:45 (coupe « X » de 1:29) » ou « Rendre l'heure souple (pas de coupure) »,
  ce dernier par défaut (choix sûr, Échap), puis envoie `ScreenMoveTiming`. Sans coupure, rien n'est demandé. Le statut dit où l'heure est passée.
- **Dernier spot (Q2)** : compte la dernière ligne qui n'est pas de l'habillage (jingle, ID, virgule, tapis, commande), quelle que soit sa nature.
