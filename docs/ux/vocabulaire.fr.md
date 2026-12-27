# Vocabulaire de l'interface — glossaire

[English](vocabulaire.md) · **Français**

Un mot par notion, le même sur tous les écrans, en français : c'est la règle **T1** des [principes d'interface](PRINCIPES.fr.md). Ce glossaire fait foi ; une
exception se décide ici, pas dans un écran. Côté code (`src/Client/Radio.Client.Presentation`) : `Services/Wording.cs` (noms des natures, pilotes audio,
termes interdits avec leur remplaçant) et `ViewModels/TimeText.cs` (formats de temps et nom d'un élément).

## Règles

- **Français partout**, accents compris sur les capitales (« PRÊT », « ÉCRAN »). Les termes de métier que les animateurs disent tels
  quels restent : *playlist*, *cartoucheur* (l'écran et l'ensemble des carts du poste ; *cartwall* reste le nom dans le code), *cart*, *jingle*, *voice track*, *LOG*, et les boutons et états d'antenne **ON AIR, PLAY NEXT,
  PLAY, FADE, STOP, ON, PFL, AUTO, ASSIST, LIVE** (capitales : ce sont des états, des modes ou des boutons d'antenne, règle T12).
- **Casse de phrase** pour tout le reste, boutons compris (« Enregistrer », « Supprimer définitivement », « Régénérer… »).
- **Jamais à l'écran** : une valeur d'énumération, un nom de fichier, un numéro de document, une version de contrat, un nom de touche
  du code, un nom de station codé en dur (liste « À bannir » ci-dessous).
- **Un élément se nomme toujours « Artiste — Titre »** (tiret cadratin), et « Titre » seul sans artiste — jamais « – Titre » :
  `TimeText.ItemLabel(artiste, titre)`, entre guillemets `TimeText.ItemQuoted(...)`.
- **Les temps** suivent la règle T2 (`TimeText`) : heure du jour « 13:21:00 », durée « 3:14 » / « 1:02:50 » (jamais « 03:14 »),
  écart « +0:12 » / « −1:30 », reste « −3:03 » puis « −7.9 » sous 10 s, précision « 3:01.0 » réservée au cue et au mix, unités écrites
  (« 2,8 s », « 120 ms », « 34 min »).

## Marqueurs d'un fichier (cue, mix, voice track, decks)

| Notion | À l'écran | Écarté | Lettre (cue) |
|---|---|---|---|
| Premier instant audible | **début** | cue-in, CUE-IN, IN | I |
| Dernier instant utile | **fin** | cue-out, CUE-OUT, OUT | O |
| Point où le suivant démarre | **enchaînement** | segue, SEGUE, mix point | S |
| Fin de l'intro (on peut parler jusque-là) | **fin d'intro** (bouton « Intro ») ; décompte « INTRO 0:07 » sur le deck | ramp, intro end | N |
| Début de la partie finale | **outro** (bouton « Outro ») | — | R |
| Passage teaser d'un titre | **extrait** (« début d'extrait », « fin d'extrait ») | hook, HOOK | H / J |
| Boucle, ancre | **boucle**, **ancre** | loop, anchor | L / A |
| Baisse progressive | **fondu** (« fondu de sortie », « fondu d'entrée ») ; le bouton d'antenne garde **FADE** | fade-out | F |
| Niveau perçu (EBU R128) | **sonie** (« sonie −14 LUFS », écart « 6,7 LU ») | loudness, LOUDNESS | — |

## Natures d'éléments (`Wording.TypeName` / `TypeCode`)

| Code (pastille) | Nom | Pluriel (filtres) | Écarté |
|---|---|---|---|
| MUS | Musique | Musique | Music |
| JIN | Jingle | Jingles | — |
| PUB | Pub | Pubs | Ad, Publicité (comme nature) |
| INFO | Info | Infos | News |
| VT | Voice track | Voice tracks | Voicetrack, Voix (comme nature) |
| TAPIS | Tapis | Tapis | Bed, BED, Beds |
| EXTR | Extraits à venir | Extraits à venir | Hook, HOOKS, AutoHook |
| FLUX | Flux | Flux | Stream |
| CMD | Commande | Commandes | Command |
| — | Identifiant (médiathèque) | Identifiants | ID, IDs |
| — | Virgule sonore (médiathèque) | Virgules sonores | Sweeper, Sweepers |

La couleur d'une nature va dans une **pastille libellée** et un **filet de 3 px** (règle T11), jamais seule.

## Programmation

| Notion | À l'écran | Écarté |
|---|---|---|
| Programme d'une journée, heure par heure | **LOG** (onglet), « l'heure de 16:00 du log » | journal, conduite (dans l'interface) |
| Liste de diffusion (principale, écrans) | **liste** (« Liste principale », « liste de l'écran ») | liste de log, log list |
| Liste séparée recopiée dans l'heure (PUB15, PUB45) | **écran** (« Écran pub H15 ») ; nature d'horloge « **Écran (liste séparée)** » | écran publicitaire (pour cette nature) |
| Gestes sur un écran depuis l'heure du LOG (contrat 1.34) | « **Retirer l'écran de cette heure…** » (l'écran entier), « **Retirer de l'écran (cette heure)…** » (une ligne), « **Monter l'écran** » · « **Descendre l'écran** » ; l'heure fixe « **reste au même instant** » | bloc, groupe, sous-playlist, déplacer le groupe |
| Spots réservés par les campagnes, posés dans l'horloge | **spots** ; nature d'horloge « **Spots (bloc pub)** » | écran, + PUB |
| Modèle d'une heure | **horloge** | modèle d'heure, clock |
| Créneau d'une horloge | **créneau** ; natures : titre tiré, élément fixe, bloc de séquence, repère horaire, remplissage, spots (bloc pub), extraits à venir, écran (liste séparée), voice track, condition (`Wording.SlotKindName`) | slot |
| Créneau dont le contenu dépend du jour et de l'heure (contrat 1.30) | nature « **Condition** » ; ses **cas**, « Cas 1 », « Cas 2 »… et **Sinon** (le dernier, toujours vrai) ; « de 06:30 à 09:15 », « **Toute la journée** », « jusqu'au lendemain » ; contenu **Élément fixe** · **Titre tiré** · **Rien** ; « **jugé à +30:00** » (position prévue du créneau) ; « s'applique à 15 heures sur 168 », « **jamais atteint** à +30:00 » (puce ambre) ; « **Aperçu pour** samedi à 08:00 » (puce APERÇU sur le cas retenu) ; « donnez-lui une heure souple » ; « Selon l'heure » (ligne sans libellé) ; nature inconnue : « **Créneau d'un type plus récent** » | branche, condition imbriquée, masque, règle, if / else, fallback, défaut (pour « Sinon ») |
| Place d'une voix prévue par un créneau Voice track (contrat 1.13) | **emplacement** ; vide : « **VOICE TRACK À ENREGISTRER** » (puce ambre), rempli : une voix ; états « À ENREGISTRER » / « ENREGISTRÉE » ; « réenregistrer », « vider » ; « la suite » (les voix à faire, l'une après l'autre) | slot, placeholder, VoiceSlot |
| Classement d'un élément de la médiathèque (contrat 1.19) | **catégorie** (une par élément, « Déplacer vers… » la remplace) ; **dossier** (une sélection, un élément peut être dans plusieurs : « ajouter au dossier », « retirer du dossier ») ; le fichier ne bouge jamais | folder pour une catégorie, copier, tag |
| Un titre dans plusieurs catégories (contrat 1.33) | **catégorie principale** (celle qui le range, colonne Catégorie) ; **catégorie secondaire** (« **Ajouter aussi à…** », « **Retirer de « … »** ») ; marque « **AUSSI ICI** » sur la ligne, « +1 » après le nom, « 15 + 1 » au compteur de l'arbre ; dans la fiche, « **Aussi dans (catégories secondaires)** », une **étiquette** par catégorie (✕ : « Retirer de « … » ») et le champ « **+ Ajouter une catégorie** » | copie, doublon, lien, tag, chip, puce (pour une étiquette), multi-catégorie |
| Second facteur à la connexion (contrat 1.20) | **code** (les 6 chiffres de l'**appli** du téléphone), **relier** son téléphone à un compte, **codes de secours** | TOTP, 2FA, MFA, OTP, jeton, enrôlement (à l'écran) |
| Poser des titres de la médiathèque dans une heure | **Ajouter des éléments** (fenêtre, Inser), **glisser** ; refus : « Dépôt refusé : heure passée / chargée / autre heure » ; « placé avant l'écran …, pour ne pas le couper » | drop, insérer dans le log, couper l'écran |
| Enchaînement de catégories | **séquence musicale**, « bloc » d'une séquence | template, modèle musical |
| Affectation des horloges aux 168 heures | **grille**, « rotation » pour une semaine alternée | planning |
| Contraintes du tirage | **règles** : « séparations » (en min) et « assouplissement » (préréglages Strict · Équilibré · Souple) | pénalités (comme titre) |
| Produire les heures | **générer** ; refaire une période : **régénérer** (orthographe : « Régénérer… ») | « Regénérer », « GÉNÉRER LA JOURNÉE » en primaire |
| Valeur qui rend un tirage reproductible | **numéro de tirage**, sous « Avancé » | graine, seed, GRAINE |
| Heure imposée / attendue | **heure fixe** (H, coupe ce qui précède) / **heure souple** (S, attend la fin) | hard / soft |
| Début d'heure | **top** (« top 16:00:00 ») | top horaire (accepté en phrase) |
| Fin trop tôt / trop tard | **trou** / **débordement** ; **écart** pour la valeur signée | gap / overflow |
| Gravité d'un conflit | **à corriger** · **à vérifier** · **info** (« 2 à corriger · 5 à vérifier », « rien à corriger ») | erreur(s), avertissement(s) |
| Version d'une heure | « **modifiée par** julie **le** 01/10 à 13:21 » | v1, v2 |
| Heure en cours de diffusion | **chargée** (dans la playlist) ; son LOG se modifie (serveur 1.35), la playlist ne change pas avant **Recharger l'heure** | VERROUILLÉE (en rouge), « intouchable » |
| LOG d'une heure chargée changé depuis son chargement | **LOG MODIFIÉ** (puce ambre de l'en-tête d'heure) ; le geste qui l'applique : **Recharger l'heure** (« RECHARGER… » dans l'en-tête) | désynchronisé, resynchroniser, rafraîchir |
| Heures futures sans pige | **à venir** | absente |
| Plusieurs lignes du LOG choisies ensemble | **lignes choisies** (« 5 lignes choisies · 14:00 et 15:00 »), bouton **Retirer 5 lignes** ; une ligne qui ne part pas **ne sera pas retirée**, avec sa raison (« déjà passée », « voix enregistrée (elle se retire seule) », « ligne d'un écran pub (elle se retire avec l'écran ou dans sa liste) ») | sélection multiple, lot, batch, « refusée » sans réponse du serveur |

## Antenne, poste et exploitation

| Notion | À l'écran | Écarté |
|---|---|---|
| Écoute au casque | **pré-écoute** ; bouton **PFL** | preview, cue (au sens casque) |
| Niveau de cette écoute | **volume d'écoute** (« Volume d'écoute du cue : 70 % ») ; jamais confondu avec le **gain** d'un élément | monitor, gain d'écoute |
| Enregistrement de l'antenne par heure | **piges** | aircheck, logger |
| Ce qui est réellement passé | **historique de diffusion** | as-run |
| Apparence | **thème** | skin |
| Réglages enregistrés sur ce poste | **les réglages de ce poste** | client.json |
| Version | « version 0.2.12 » | « contrat 1.5 », « contrat 1.6 » |
| Pilote audio (`Wording.AudioApiName`) | **WASAPI partagé**, **WASAPI exclusif**, **ASIO**, **Core Audio** | WasapiShared, WasapiExclusive, CoreAudio |
| Console de mixage | **console**, **fader**, **touche**, « voie ON », « à l'antenne », **suivi** / **impulsion** | frame, tally, pulse, GPIO |
| Comptes | **compte**, **identifiant**, **nom affiché**, **droit** (« votre compte n'a pas le droit « Piloter » sur cette station »), **super administrateur**, **désactivé**, « réinitialiser le mot de passe » | rôle, animateur · programmateur · observateur pour parler d'un compte (ces mots restent ceux du métier, jamais ceux d'un droit), permission, bloqué, banni, reset |
| Enregistrement d'un voice track | **prise** ; « B part à 2,9 s de voix » | take |
| Voix par-dessus un élément (complément ADR-0014 du 2026-10-01) | **voix posée** ; menus « Voice track avant… », « Voice track après… », « Voice track pendant… » ; badge « 🎙 voix 0:12 à 1:30 · −12 dB » ; « Retirer la voix… » | overlay, voice-over |
| Édition en direct de la playlist | « **Ajouter un élément…** » (Inser, bouton « + ») ; « Inséré après « Titre » » ; « **Repères de cette ligne** (éditeur de cue) », case « **Enregistrer aussi dans la médiathèque** » ; « **Enchaînement avec la suivante** (éditeur de mix) » ; puces d'état d'antenne **PART**, **PRÊT**, **SUIVANT** (capitales) ; refus : « « Titre » part dans moins de 20 secondes : il ne peut plus être retiré. », « … est calé à heure fixe : c'est son heure qui décide de sa place… », « **Dépôt refusé :** … » | mode édition, verrouillé, locked, armé (à l'écran), cue de la ligne |
| Ce qui joue sous la voix | **baisse** (« Baisse sous la voix », « −12 dB », « sans baisse ») ; **descente** avant la voix, **remontée** après ; **gain de la voix** ; puce « dessous −12 dB » | duck, ducking |
| Traitement Stereo Tool (ADR-0041) | états **TRAITÉ**, **BYPASS**, **SECOURS BRUT**, **DÉMARRAGE**, **DÉSACTIVÉ** (capitales : états d'antenne) ; puce « TRAITEMENT : SECOURS BRUT » ; **preset** (fichier .sts), **licence**, **interface de Stereo Tool** ; « son brut aligné » | processing, failsafe, dry, wet |
| Flux vers les serveurs de streaming | **sortie** (réglée dans l'administration du serveur), **signal traité / brut**, **point de montage**, **mot de passe source** (« •••• enregistré »), « Tester la connexion », états **CONNECTÉE**, **CONNEXION…**, **RECONNEXION**, **EN ERREUR**, **DÉSACTIVÉE** ; puce de la bande d'état « icecast BLOQUÉ » | encoder, output, mount, mountpoint |
| Réglages de la station dans le navigateur | **administration du serveur** ; entrée « **Administration du serveur…** » (barre du haut), section **Administration** (Paramètres › La station), bouton « Ouvrir l'administration du serveur… » | admin, back-office, console web, site |

## Touches (`ShortcutCatalog.Display`)

**Espace**, **Entrée**, **Échap**, **Suppr**, **Inser**, **Retour arrière**, **Tab**, **Origine**, **Fin**, **Page préc.**,
**Page suiv.**, **↑ ↓ ← →**, **Ctrl**, **Maj**, **Alt**, **F1** à **F12**, chiffres **1** à **9** et **0** (« Ctrl+1 », jamais
« Ctrl+D1 »), **Pavé 1**… Une combinaison s'écrit « Ctrl+Maj+G ». Le sens de chaque touche est unique dans le poste (règle T6) :
table `ShortcutCatalog.Meanings`, inventaire par fenêtre `ShortcutCatalog.Uses`.

## À bannir de l'écran (`Wording.BannedOnScreen`, recherche `Wording.FindBanned`)

| Terme du code | À écrire à la place |
|---|---|
| Music, Bed / BED / Beds, Hook / HOOKS, Voicetrack, Sweepers | Musique, Tapis / TAPIS, Extrait / Extraits à venir, Voice track, Virgules sonores |
| WasapiShared, WasapiExclusive, CoreAudio | WASAPI partagé, WASAPI exclusif, Core Audio |
| Ctrl+D1, Ctrl+Return, Return, Space, Delete, Escape, Ctrl+Up / Down, OemComma | Ctrl+1, Ctrl+Entrée, Entrée, Espace, Suppr, Échap, Ctrl+↑ / ↓, « , » |
| ADR-nnnn | rien : jamais de référence de document à l'écran |
| client.json | les réglages de ce poste |
| contrat 1.5, contrat 1.6, contrat 1.7 | rien : la version du poste suffit |
| overlay, ducking | voix posée, baisse sous la voix |
| graine, GRAINE | numéro de tirage (sous « Avancé ») |
| liste de log | liste |
| v1, v2… | « modifiée par … le … » |
| Skin, skin | Thème, thème |
| aircheck, logger | pige, piges |
| LOUDNESS, loudness | Sonie, sonie |
