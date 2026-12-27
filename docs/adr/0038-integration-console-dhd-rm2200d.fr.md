# ADR-0038 — Intégration de la console DHD RM2200D : écoute à sens unique, déclencheurs appris par l'exemple, règles côté poste

[English](0038-integration-console-dhd-rm2200d.md) · **Français**

**Date** : 2026-09-24 · **Statut** : accepté · **Origine** : demande de l'exploitant (« il faut attaquer une intégration DHD RM2200D ») : la
console de studio est un DHD RM2200D (châssis DSP + modules de faders, génération 2010) ; l'antenne doit démarrer à l'ouverture du fader
comme avec mAirList.

## Contexte
- **Le RM2200D n'est pas une console ECP.** Le protocole ECP de DHD (Series 52 / RM4200D, TCP 2008, blocs de 16 octets
  `[len 0..8][0][identifiant de commande 28 bits, 4 octets, poids fort d'abord][8 octets de données][0][0]`, ordre Motorola, commande « logic set »
  `0x110E0000`, identifiants logiques 0–65535) est documenté sur <https://developer.dhd.audio/docs/API/ECP/communication/> mais ne s'applique
  pas à cette génération.
- **Ce qui est public sur le RM2200D** (<https://dhd.audio/dhd-downloads/archive/rm2200d/doc/1_opserv/html_eng/ch05s08.html>) : le châssis se
  pilote depuis le logiciel Windows `RM2200D.exe` en **TCP sur le port 2200** (« ne pas changer »), avec une **découverte par diffusion UDP sur le
  port 2201** (adresse de diffusion = sous-réseau en .255) ; la liaison série RS232 est l'alternative du logiciel de configuration. La fenêtre
  « Protocol » du logiciel « surveille les commandes transmises sur le bus CAN » et peut « envoyer des commandes directement sur le bus CAN » : le
  flux TCP transporte donc les messages du bus CAN entre le PC et le châssis ; ses journaux sont écrits sous `Rm2200d\Logfiles`. Côté console, les
  sources logiques « Fader Starts » (entrée affectée et fader ouvert), « Cue Status », « On-Air Logic 1/2 », les entrées GPI et les touches du
  module Master existent, et des GPO peuvent en être commandés (chemin de repli par boîtier GPIO si nécessaire).
- **Ce que font les autres** : mAirList prend en charge le RM2200D en TCP 2200 **dans un seul sens** (console → logiciel : fader start et touches
  cart / GP), l'adresse IP étant lue dans `RM2200D.exe` ; aucun retour vers la console, pas de GPIO ni de RS232
  (<https://community.mairlist.com/t/dhd-rm2200d-support-added/11735>). BroadcastThings Connect expose pour cette console `fader/<1..16>/source`
  (entier, lecture / écriture), `fader/<n>/on` et `fader/<n>/cue` (booléens lecture / écriture), `fader/<n>/button/<b>`, `fader/<n>/led/<l>`,
  `fader/<n>/status/{inputstate,timer,faderstart,loadsetup}` (booléens, lecture seule), `main/button/<b>` et `main/lcd/1|2` (lecture seule)
  (<https://btconnect.docs.broadcastthings.com/protocols/dhd/rm2200d/>). Le flux porte donc des changements d'état par fader (fader start, ON,
  CUE, touches, LED) et les touches du module Master ; **la disposition exacte des octets n'est pas publique** : elle sera relevée sur la console de
  l'exploitant par une capture.
- Le produit possède déjà un moteur d'actions à déclencheurs (`ActionEngine`, ADR-0012), un périphérique de télécommande série (`SerialGpioDevice`
  derrière `IRemoteControlDevice`, ADR-0016) et des commandes de fenêtre d'antenne qui fonctionnent en télécommande comme en studio local.

## Décision
- **Un pilote partagé `DhdRm2200dDevice`** (`Radio.Automation.Remote`, implémente `IRemoteControlDevice` et `IConsoleLink`) : client TCP vers
  `<ip>:2200`, **à sens unique comme mAirList** (rien n'est jamais écrit vers la console), reconnexion à recul exponentiel 1 s → 30 s, état
  (déconnectée / connexion / connectée, octets, trames, dernière trame en hexadécimal, dernière erreur, prochain essai), arrêt propre. Deux découpages
  du flux : **`Blocks16`** par défaut (blocs de 16 octets à la manière du tunnel CAN de DHD, un bloc est plausible quand l'octet 1 et les octets 14–15
  sont nuls ; recalage d'un octet à la fois sur deux blocs plausibles consécutifs, un bloc sans marqueurs isolé est livré après 100 ms de silence) et
  **`Raw`** (chaque lecture est une trame, les signatures se cherchent dans une fenêtre glissante). **Capture brute** horodatée dans
  `%LocalAppData%\RadioPlayout\console\capture-<date>.log` (lectures TCP, connexions, recalages, diffusions UDP ; fichier par jour, suite au-delà de
  20 Mo), activable depuis l'interface : c'est le fichier que l'exploitant envoie pour décoder le protocole. **Écoute passive de l'UDP 2201** pour lister
  les adresses qui s'annoncent (au mieux : port peut-être tenu par `RM2200D.exe` ; l'adresse saisie à la main reste le chemin normal). Comme
  périphérique de télécommande, chaque trame est aussi un déclenchement `Gpio` `dhd:frame:<hex>` : `radio-server run --console dhd:<ip>[:port]`
  branche la console sur les liaisons existantes ; `--console-mapping console.json` charge des règles apprises sur un poste et émet `dhd:<règle>:up|down`.
- **Apprentissage par l'exemple** (`ConsoleLearning.cs`, pur et testé) plutôt qu'un décodage a priori d'un protocole non public :
  une `ConsoleSignature` = octets + masque ; une `LearnSession` prend le bruit de fond pendant 2 s d'inactivité (trames identiques, familles de trames à
  charge variable : mesureurs, battements ; complété par les trames de la dernière minute qui se répètent), puis retient les trames **nouvelles** vues
  pendant le geste ; une bascule s'apprend en deux étapes (ouverture puis fermeture, les candidates de la première devenant du bruit pour la seconde).
  **Numérotation des faders** : les trames des faders 1 et 2 ne doivent différer que d'un octet ; le même pas propose les faders 3 à 16 (règles ajoutées
  désactivées, l'opérateur active et oriente). **Reconnaissance à l'antenne** (`ConsoleMatcher`) : correspondance exacte sur les octets masqués (ou
  motif dans le flux brut), **fronts** (une transition signalée une fois, état initial inconnu), **anti-rebond 50 ms** par déclencheur.
- **Règles côté poste** (`ConsoleMapping`, `%LocalAppData%\RadioPlayout\console.json`, importable / exportable tel quel ; `ConsoleService` dans le
  client) : la console est dans le studio où tourne le poste, et les commandes de la fenêtre d'antenne marchent déjà en télécommande comme en studio
  local. Une règle = déclencheur appris + action : Deck A / B PLAY (mode **Suivi** : STOP ou FADE à la fermeture, ou **Impulsion**), Deck A / B PFL,
  case du cartwall (Impulsion = un appui, Suivi = démarre / arrête), PLAY NEXT, FADE, STOP, mode AUTO / ASSIST / LIVE, ou **déclencheur serveur**
  (`POST /stations/S/triggers/Rest/<clé>`, `:off` ajouté au relâchement : les listes d'actions nommées se branchent par les liaisons du serveur). Gardes :
  rien ne s'exécute tant qu'aucune antenne n'est ouverte sur le poste ; les refus des commandes (poste sans la main, deck bloqué par l'exclusivité A / B)
  sont écrits ; chaque exécution va dans `ui-errors.log`, la puce **CONSOLE** de la bande d'état suit la liaison (ambre quand elle est perdue).
- **Interface** : Paramètres › **CONSOLE**, visible pour tous les rôles ; l'animateur voit et teste, le programmateur modifie. Connexion immédiate
  (comme TESTER pour l'audio), « Rechercher sur le réseau », capture, tableau des règles (libellé, déclencheur ✓ / –, action, active), fiche de la
  règle choisie, « Apprendre… » en trois étapes écrites (« 1. Ne touchez à rien pendant 2 secondes… », « 2. … ouvrez le fader 1 », « 3. … refermez le
  fader 1 »), « Tester », « Dupliquer pour les faders 3–16 », import / export JSON. Vocabulaire : trame, déclencheur, fader, touche, suivi / impulsion.

## Protocole décodé (complément du 2026-09-24, capture `tests/Radio.Tests/Fixtures/console-capture-20260924.log`)

- **Format du fil** : flux d'octets ; chaque message = `FD` (début) + `LEN` (longueur de la charge utile **après** déséchappement) + `LEN` octets de
  charge utile. **Échappement** : un octet de charge utile 0xF8..0xFF est transmis `F8 n` avec n = son quartet bas (`F8 0D` → `FD`, `F8 0C` → `FC`,
  `F8 08` → `F8`) ; 0xF0..0xF7 passent tels quels ; `FD` n'apparaît jamais dans une charge utile, donc tout `FD` est un début de message et le
  recalage est trivial. Une lecture TCP porte en général un message entier, mais le lecteur (`ConsoleFrameReader`, découpage **`Dhd`**, défaut) gère la
  concaténation de plusieurs messages dans une lecture et la coupure d'un message entre deux lectures, échappement en attente compris ; une
  longueur nulle ou supérieure à 64 est du bruit, un message coupé par un nouveau `FD` est abandonné, jamais de message partiel livré. La trame
  livrée est `FD LEN charge-utile-déséchappée`, telle qu'on la lit ici. Les « Blocs de 16 » étaient une hypothèse fausse : le découpage reste
  (`Blocks16`, « ancien ») pour les réglages existants et un `console.json` de version 1 passe en `Dhd` à la lecture (version 2 du fichier).
- **Messages** (`ConsoleMessage.Parse`, premier octet de la charge utile) :
  - `0x50`, LEN 14 — **mesureurs** : `50 00` puis trois groupes `80 LLL RRR` (0x80 puis deux valeurs de 12 bits : gauche = 12 bits hauts des trois
    octets suivants, droite = 12 bits bas), ~25 messages par seconde en continu ; repos 0xBA6 (2982), jusqu'à ~0xD2A vu avec du signal ; **échelle
    inconnue** (la valeur brute est affichée, `ConsoleMeters.Percent` donne une proportion bornée entre 0xBA6 et 0xE00). Exemple :
    `FD 0E 50 00 80 BD DB DD 80 BA 6B A6 80 BA 6B A6` → (BDD,BDD) (BA6,BA6) (BA6,BA6) ; avec échappement sur le fil :
    `FD 0E 50 00 80 D1 F8 0D 1F …` → charge utile `50 00 80 D1 FD 1F …` → (D1F,D1F).
  - `0x47`, LEN 4 — **touche** : `47 ID_hi ID_lo ETAT` (01 appuyée, 00 relâchée). Touche ON de la tranche de fader n (1..16) :
    id = 5 + 296·((n−1) div 4) + 10·((n−1) mod 4) — quatre modules de quatre tranches, dix identifiants par tranche, 296 par module :
    n=1→0x0005, 2→0x000F, 3→0x0019, 4→0x0023, 5→0x012D, 6→0x0137, 7→0x0141, 8→0x014B, 9→0x0255, 10→0x025F, 11→0x0269, 12→0x0273, 13→0x037D,
    14→0x0387, 15→0x0391, 16→0x039B. Inverse (`ConsoleKey.StripOf`) : s'il existe g, i ∈ 0..3 tels que k = id − 296g − 10i ∈ 0..9, la touche est la
    k-ième de la tranche 4g+i+1 (k = 5 : ON ; les autres k sont d'autres touches de la tranche, **non identifiées**) ; sinon c'est une touche de la
    section centrale (« Touche 0x…. »). Exemple : `FD 04 47 00 0F 01` = ON du fader 2 appuyée, `… 00` relâchée.
  - `0xC9`, LEN 6 — **état d'une tranche** : `C9 N S_hi S_lo F_hi F_lo`, N = fader 1..16 ; S sur 16 bits : bit **0x2000** = voie ON (touche ON
    allumée), bit **0x4000** = fader ouvert, signal à l'antenne (toujours vu avec 0x2000 : 0x6000 = ON et ouvert = à l'antenne, 0x2000 = ON mais
    fader fermé, 0x0000 = OFF même fader physiquement ouvert) ; les 12 bits bas de S sont une configuration constante par fader (0x028 faders 1–5,
    0x068 fader 6, 0x000 fader 7, 0x060 fader 8, 0x020 faders 9, 10 et 16, 0x008 fader 11, 0x048 fader 12, 0x1A0 fader 13, 0x0A8 fader 14, 0x02A
    fader 15) ; F = 0x000C (0x000F pour le fader 16), constant. Envoyé à chaque changement : ~10–30 ms après l'appui ON, et quand le fader franchit
    le seuil d'ouverture pendant que la voie est ON (0x2000 ↔ 0x6000 sans touche). Exemples : `FD 06 C9 02 60 28 00 0C` = fader 2 à l'antenne ;
    `FD 06 C9 02 20 28 00 0C` = fader 2 ON, fermé ; `FD 06 C9 02 00 28 00 0C` = fader 2 OFF ; `FD 06 C9 10 60 20 00 0F` = fader 16 à l'antenne.
  - `0xC8`, LEN 6 — **valeur d'un fader** : `C8 N V_hi V_lo X_hi X_lo`, vu `C8 02 03 44 00 12` répété ~25 fois par seconde dans une seconde session
    (fader 2, valeur 0x344, X = 0x12), jamais dans la première ; **sens inconnu** (niveau du fader sélectionné ? PFL ?). Décodé en « Fader 2 : valeur
    0x344 (message C8) », informatif seulement : aucun déclencheur, affiché au changement de valeur par fader.
  - Tout autre type : « Message 0x?? (n octets) : hex », conservé brut.
  - **Balise UDP 2201** toutes les 5 s : `DEADBEEF 00000326 24010898 C0A80A02 FFFFFF00 00000000 00000000 C0A80A02` — l'adresse IP de la console aux
    octets 12..15 (répétée à la fin) et son masque aux octets 16..19 (`DhdBeacon`) ; « Rechercher sur le réseau » écrit « s'annonce comme 192.0.2.10 ».
- **Capture du 24/09** (première session, 10 835 lectures TCP, une par message) : 229 touches (toutes des touches ON, les 16 faders), 134 états de
  tranche, 10 472 mesureurs, 0 message inconnu, 0 octet jeté ; rejouée entièrement par `ConsoleFramingTests` (fichier ajouté au projet de test), avec
  les blocs de 16 mal alignés de la seconde session (recollés, seuls des messages 0x50 et C8 en sortent, 4 octets jetés).
- **Décision** : une règle porte désormais un **déclencheur typé** (`ConsoleTriggerKind`) : **Fader à l'antenne** (bit 0x4000 du fader choisi : front
  montant = actif, front descendant = relâché ; **défaut des nouvelles règles**), **Touche ON du fader** (bit 0x2000), **Touche** (par identifiant).
  L'apprentissage par l'exemple reste (**Trame apprise**, et pour une touche que l'on n'a pas identifiée) : un fichier de version 1 garde ses règles
  apprises. Le `ConsoleMatcher` décode chaque trame et suit l'état par déclencheur : état inconnu → un message « à l'antenne » déclenche l'activation,
  un message « fermé » déclenche le relâchement (un STOP inoffensif, le choix de cet ADR), puis seuls les changements comptent — le même message ne
  déclenche jamais deux fois ; l'anti-rebond de 50 ms reste ; une règle en impulsion ne reçoit pas de relâchement. Dans la fiche, le bouton
  **« Écouter »** remplit le numéro de fader depuis le premier état de tranche (ou touche d'une tranche) reçu, **« Écouter la touche »** l'identifiant
  depuis la prochaine touche appuyée (mesureurs et C8 ignorés, 20 s au plus, « Connectez la console d'abord » sans liaison). « Dupliquer pour les
  faders 3–16 » clone simplement une règle typée pour chaque fader sans règle (plus d'inférence d'octet). Le **moniteur en clair** de Paramètres › Console
  écrit les douze derniers événements décodés (sans les mesureurs, dont la ligne se rafraîchit au plus quatre fois par seconde), la dernière trame avec
  sa description, et « Copier les dernières trames » donne les 300 derniers événements décodés (heure, hexadécimal, description) plus le nombre de
  mesureurs omis — le service garde un anneau d'événements séparé de l'anneau des 500 trames. Côté serveur, `DhdRm2200dDevice` lève des déclencheurs
  typés `dhd:fader:<n>:open|close` (bit à l'antenne), `dhd:fader:<n>:on|off` (bit ON), `dhd:key:<id hex 4>:down|up` et `dhd:onkey:<n>:down|up`
  (suivi d'état par fader, oublié à chaque connexion), en plus de `dhd:frame:<hex>` ; rien pour les mesureurs ni C8. Client 0.2.6.

## Écarté
- **ECP** : ce n'est pas cette console (RM4200D / Series 52) ; le port 2008 et la commande `0x110E0000` n'ont aucune raison d'exister sur le RM2200D.
- **Le GPIO comme premier chemin** (GPO de la console → boîtier série → `--gpio`) : câblage, boîtier et un GPO par fader à configurer sur la console ;
  reste le repli si le flux TCP ne portait pas les fader starts.
- **Rétro-ingénierie de `RM2200D.exe`** : long, fragile juridiquement et inutile tant qu'une capture du flux suffit à apprendre les trames.
- **Décoder d'abord, livrer ensuite** : sans la console sous la main, rien ne serait sorti ; l'apprentissage par l'exemple marche dès aujourd'hui et le
  décodage complet viendra de la capture.

## Conséquences et limites
- ~~Tant qu'aucune capture de la vraie console n'existe : le découpage `Blocks16` est une hypothèse, les trames apprises sont opaques, la
  numérotation des faders 3–16 est une déduction~~ — **résolu le 2026-09-24** (section « Protocole décodé ») : découpage `Dhd`, faders et touches ON
  nommés, plus d'inférence. **Reste inconnu** : le sens du message C8 (informatif seulement), l'échelle des mesureurs (valeur brute), les touches des
  tranches autres que ON et celles de la section centrale (identifiants à écouter, ou trame apprise), et le sens console ← poste (LED, CUE) qui
  n'existe toujours pas. Le format des lignes de capture est stable (lectures TCP brutes, échappements compris) : c'est la vérité terrain.
- **Complément 2026-09-24 (capture visible)** : première capture de l'exploitant « non sauvegardée » et « Ouvrir le dossier » sans effet. Le fichier
  n'existait qu'à la première trame, la case cochée sans liaison ouverte n'écrivait rien, et le dossier était passé en argument à `explorer.exe`.
  Désormais cocher la case crée le fichier à l'instant (ligne `INFO capture activee`), la section écrit où va la capture (fichier en cours, « démarre
  à la connexion », dossier), « Ouvrir le dossier » ouvre le dossier lui-même par le shell avec un état écrit, et **« Copier les dernières trames »**
  met les 200 dernières trames (heure locale + hexadécimal) dans le presse-papiers pour les coller directement dans la conversation. Client 0.2.5.
- Un fader déjà ouvert au lancement du poste ne relance rien ; sa fermeture est un front (état inconnu → fermé) et arrête le deck si la règle le dit.
- Les tests couvrent le découpage (alignement, recalage, brut), la liaison sur `TcpListener` local (trames, compteurs, capture, reconnexion, arrêt,
  UDP), l'apprentissage (bruit, bascule, amorce, numérotation), la reconnaissance (fronts, anti-rebond), le service (Pulse / Tally, PFL, cartwall,
  gardes, application à chaud), la section Paramètres (apprentissage guidé, import / export, lecture seule) et son rendu à 1280 × 720 et 1024 × 640
  dans chaque skin.

## Complément du 2026-10-01 — Paramètres › Console : les règles d'abord (refonte 2026-10, lot E)
- L'opérateur vient régler des **règles**, pas lire des trames : la liaison tient en une ligne (« Liaison · Connectée depuis 15:21:45 · DHD
  RM2200D 192.0.2.10:2200 · … », Connecter, Déconnecter, qui agissent toujours tout de suite) et « Réglages et diagnostic ▸ » déplie le
  pilote, l'adresse, le port, le découpage, la recherche UDP 2201, la capture, « Copier les dernières trames » et le moniteur en clair. Le volet
  est déplié d'office tant que ni pilote ni adresse ne sont saisis (`ConsoleSettingsViewModel.ShowLinkDetails`).
- Liste des règles en lecture (cellules repliées plutôt que coupées) et **fiche de la règle choisie en volet à droite** (sous la liste en
  Compact) : elle n'est plus sous la ligne de flottaison. Plus aucun vert dans la section (Connecter, Ajouter une règle, Apprendre… sont
  secondaires) : le vert de la fenêtre est Enregistrer. Importer / Exporter passent dans l'en-tête de la section.
- Suppression d'une règle : `Confirm("Supprimer la règle « … » ?", …, "Supprimer la règle", Destructive)`. Messages « … puis Enregistrer »
  en casse de phrase. Comportement, protocole et fichier `console.json` inchangés.
