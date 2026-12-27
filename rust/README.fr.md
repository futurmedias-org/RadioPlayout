# Radio Playout en Rust

[English](README.md) · **Français**

Réécriture du serveur et du poste en Rust. La version C# de `src/` sert de référence : le portage reprend son comportement, sauf ses bugs, corrigés ici seulement et listés plus bas.

## Règles

- **Même contrat.** Mêmes routes, même JSON, même base de données, mêmes variables d'environnement, mêmes commandes. Un poste C# parle au serveur Rust, et inversement.
- **Même poste, au pixel près.** Le client Rust lit les fichiers `.axaml` de `src/Client/Radio.Client.Desktop` et les dessine avec Skia, comme Avalonia. Un écran ne se
  réécrit pas : il se charge. Les captures du client C# servent de référence.
- **Mêmes tests.** Chaque test C# est porté avec le même nom, en `snake_case`. Une brique est finie quand tous les siens passent. Un test écarté est noté ici avec sa raison.
- **Une crate par projet C#**, et un module par fichier : on retrouve le code d'origine sans chercher.
- Noms en anglais, commentaires et messages en français, comme dans le C#. Les commentaires qui expliquent une règle sont repris.
- Pas d'`unsafe` hors des appels au système et du chemin temps réel, et toujours avec un commentaire `SAFETY`.
- Le chemin temps réel de `radio-audio` n'alloue pas, ne verrouille pas et ne fait pas d'entrée-sortie.

## Avancement

| Crate | Projet C# | État |
|---|---|---|
| `radio-contracts` | `Radio.Contracts` | fait |
| `radio-audio` | `Radio.Audio` | fait |
| `radio-ui` | Avalonia (la partie utilisée par le poste) | fait ([architecture](crates/radio-ui/ARCHITECTURE.fr.md)) ; la fenêtre n'a été essayée que sous Linux |
| `radio-automation` | `Radio.Automation` | fait |
| `radio-server-data` | `Radio.Server.Data` | fait |
| `radio-server-encoders` | `Radio.Server.Encoders` | fait |
| `radio-server-core` | `Radio.Server.Core` | fait |
| `radio-server-api` | `Radio.Server.Api` | fait |
| `radio-server-host` | `Radio.Server.Host` | fait : programme `radio-server` |
| `radio-client-native-audio`, `radio-client-audio` | `Radio.Client.NativeAudio`, `Radio.Client.Audio` | fait ; sortie Windows essayée sur un vrai Windows, par la sortie son du bureau à distance ; jamais essayé avec une carte son physique, ni ASIO, ni micro |
| `radio-client-core` | `Radio.Client.Core` | fait, essayé avec le serveur C# et le serveur Rust |
| `radio-client-presentation` | `Radio.Client.Presentation` | fait |
| `radio-client-desktop` (programme `radio-post`) | `Radio.Client.Desktop` | fait ; écrans comparés au C# dans une vraie fenêtre, en démonstration et avec le serveur C#, sous Linux seulement ; sous Windows, installateur et mise à jour depuis le poste C# essayés par la CI ; jamais avec une vraie carte son |

## Références produites par le C#

| Outil | Ce qu'il écrit |
|---|---|
| `tools/reference-contracts` | le JSON et les résultats de fonctions de `Radio.Contracts` (`crates/radio-contracts/tests/golden`), comparés octet par octet |
| `tools/reference-audio` | le mixage, les fondus et les mesures de `Radio.Audio` (`crates/radio-audio/tests/golden`), comparés échantillon par échantillon |
| `tools/reference-data` | la base (SQLite et MariaDB) remplie puis relue par le C#, et les étiquettes des fichiers audio (`crates/radio-server-data/tests/golden`) |
| `tools/reference-encoders` | requêtes Icecast / SHOUTcast, arguments FFmpeg, now-playing, piges, chaîne Stereo Tool simulée (`crates/radio-server-encoders/tests/golden`) |
| `tools/reference-client-audio` | rééchantillonnage, lecture WAV / AIFF et conversions de NAudio (`crates/radio-client-audio/tests/golden`), comparés échantillon par échantillon |
| `tools/reference-automation` | JSON, planificateurs, horaires, consoles et décisions du moteur sur 170 scénarios (`crates/radio-automation/tests/golden`) |
| `tools/reference-scheduling` | génération, retouches et chargement de journées sur des bases tirées au hasard : 10 scénarios, 2 100 opérations (`crates/radio-server-core/tests/golden/scheduling`) |
| `tools/reference-server-core` | requêtes S3, alertes Discord, comptes rendus, secrets, reprise mAirList, playlist et secours (`crates/radio-server-core/tests/golden`) |
| `tools/reference-server-api` | une installation entière (comptes, sessions, clés), plus de 850 échanges HTTP et WebSocket du serveur C# et sa table des routes (`crates/radio-server-api/tests/golden`) ; `verify` fait reprendre par le C# une installation écrite en Rust |
| `tools/reference-server-api`, `PageServer.cs` | 23 visites de l'administration web : pages, redirections, cookies et journal (`crates/radio-server-api/tests/golden/admin`), rejouées par `admin_pages` en UTC |
| `tools/admin-captures.py` | les captures des pages d'administration des deux serveurs, comparées au pixel (Chromium) |
| `tools/reference-server-host` | les commandes du programme C# : textes, code de sortie et base laissée (`crates/radio-server-host/tests/golden`) |
| `tools/reference-client-core` | plus de 280 requêtes du client C#, `client.json`, thèmes, cartoucheur et journaux (`crates/radio-client-core/tests/golden`) |
| `tools/reference-presentation` | ce que rendent les magasins de démonstration après les mêmes gestes (`crates/radio-client-presentation/tests/golden`) |
| `tools/reference-clocks` | le plan d'une horloge et ses textes, sur 465 cas, dont des horloges tirées au hasard (`crates/radio-client-presentation/tests/golden/clock_*.jsonl`) |
| `tools/reference-ui` | la capture et la mise en page d'un écran rendu par le vrai poste |

## Règles entre crates

- **JSON** : toujours par `radio_contracts::json`, jamais `serde_json::to_string` seul, dont les octets diffèrent (`1.0`, accents). Options : `WEB` (WebSocket, requêtes du poste), `HTTP` (réponses REST), `FILE` (fichiers de réglages), `STORED` (colonnes JSON de la base), `DEFAULT` (détails d'audit).
- **Types échangés** : déclarés avec `record!` et `wire_enum!`.
- **Dates** : `radio_contracts::DateTime`, qui garde la distinction UTC / non précisé du C# (elle décide du `Z` final).
- **Audio** : un `Arc<AudioEngine>` partagé ; chaque consommateur appelle `subscribe_events()` pour lui-même. Rendre un player par `release_player`. Durées en `radio_audio::TimeSpan` (troncature de .NET). Pas de `panic = "abort"` : le moteur isole un player fautif avec `catch_unwind`.
- **Base** : voir l'exemple et la table « EF Core → ici » en tête de `radio-server-data`. Une opération, un `db.context()`. Le bloc de `transaction!` peut être rejoué : il relit ses données. `update` et `delete` en masse n'incrémentent pas les versions de synchronisation : appeler `mark_changed`.
- **Encodeurs** : règles en tête de `radio-server-encoders`. Objets à créer dans un runtime tokio multi-thread ; `spawn_blocking` pour `AudioLogger::rotate`, `StereoToolEngine::dispose` et `SignalRouter::dispose`.
- **Son du poste** : `radio-client-native-audio` charge à l'exécution la même bibliothèque `radioaudio` que le C# (`native/radioaudio`, binaires dans `src/Client/Radio.Client.NativeAudio/runtimes`). À livrer à côté de l'exécutable, avec sa licence, et à garder quand `src/` disparaîtra.
- **Interface** : Skia est figé à la version m88, celle de SkiaSharp 2.88.9 (`vendor/skia-bindings`) ; une version plus récente change les bords arrondis. Pas de Skia m88 précompilé pour les Mac à puce Apple ni pour Linux ARM. Dans le test d'un écran, `ui.take_binding_failures()` doit être vide.
- **Automation** : règles en tête de `radio-automation`. Le verrou de la playlist n'est pas réentrant ; un abonné n'arrête pas le moteur depuis un événement ; `ActionEngine` se crée dans un runtime tokio.
- **Cœur du serveur** : règles en tête de `radio-server-core`, avec l'ordre de création et d'arrêt d'une station. Après avoir écrit les réglages S3 ou un webhook, appeler `refresh`.
- **API** : règles en tête de `radio-server-api`. Aucune route sans décision d'accès ; un droit se lit toujours par `AccessService`, jamais dans un jeton.
- **Nombres** : `text::fixed` est le format `0.0` de .NET ; `F1` est `{:.1}` de Rust. Les deux n'arrondissent pas pareil.
- **HTTP** : cargo réunit les options de reqwest de toutes les crates. Un client du serveur appelle `no_gzip`, `no_brotli` et `no_deflate`.
- **Écrans du poste** : règles et exemple en tête de `radio-client-presentation`. Un écran s'ajoute par `ScreenModules`, sans toucher à la coquille.
- **Client de studio** : règles en tête de `radio-client-core`. Un `async fn` ne fait rien avant `spawn` ; les événements arrivent sur le fil du réseau ou de l'automation. Fermer une session ne rend pas l'antenne : `can_close`, puis `release_air`. La reprise de session TLS reste coupée, sinon l'empreinte du certificat n'est plus vérifiée.

## Tests C# pas encore portés

À reprendre avec la crate dont ils dépendent.

| Test | Attend |
|---|---|
| `VoiceTrackMacTests`, curseurs, contrastes, menus contextuels de la médiathèque | `radio-client-desktop` |

## Écarts admis avec le C#

- Un texte, une liste ou un objet obligatoire absent ou nul se lit vide, et non nul.
- Une date avec décalage (`+02:00`) est convertie en UTC, et non à l'heure de la machine.
- `1e999` est refusé au lieu d'être lu comme l'infini.
- Les fuseaux sont des noms IANA, pas des identifiants Windows.
- Un texte coupé au milieu d'un emoji perd l'emoji entier.
- Étiquettes audio : quelques durées et débits plus justes que TagLibSharp (liste dans `crates/radio-server-data/tests/tag_reader.rs`).
- Un `trustedServers` illisible dans `client.json` devient une entrée vide ; le C# s'arrête. Un texte nul y est relu et réécrit `""`.
- Un serveur HTTPS dont la clé est P-521 est refusé.
- Alertes : le nom technique d'une erreur de base diffère. Textes des lecteurs XML et JSON aussi.
- Relevés : à égalité de diffusions, l'ordre peut changer.
- S3 : en-têtes techniques différents (`User-Agent`, `Expect`). Un nom d'hôte accentué reste en punycode.
- Une prise de voix est une seule transaction : le numéro de synchronisation avance d'un au lieu de deux.
- Un événement ou une liste d'actions illisible est sauté, comme à l'antenne.
- API : pas d'en-tête `Server: Kestrel`, `Content-Length` au lieu d'un corps en morceaux, 401 au lieu de 403 pour un corps du mauvais type sans jeton, 415 pour un JSON qui n'est pas en UTF-8. Le QR code a le même contenu, dessiné autrement.
- API : 404 là où le C# donnait une erreur 500 vide ; 400 ou 413 pour un envoi abîmé ou trop gros. WebSocket sans compression.
- Métriques : pas de séries `dotnet_*` (les panneaux Grafana du ramasse-miettes restent vides) ; `process_*` sous Linux seulement.
- Journaux du serveur : pas de pile d'appels ni de couleurs.
- Administration web : un formulaire trop gros donne 413 ; le jeton anti-falsification n'est lu que dans le formulaire ; un message très long est raccourci.
- API : 64 Ko au plus pour un corps de connexion, 4 096 connexions par port. Les dates du journal d'audit s'écrivent `AAAA-MM-JJ` ou `MM/JJ/AAAA`.
- Poste : un menu ou une liste déroulante ne sort pas de sa fenêtre. Pas de barre de menus macOS.
- Poste : une commande grisée ne s'exécute jamais. Quelques détails techniques d'erreurs de réseau, de disque et de JSON diffèrent.
- Poste : l'ancienne prise de voix est rendue avant l'ouverture de la nouvelle. Les fichiers et les cartes son se lisent hors du fil de l'interface ; les touches tapées pendant ce temps sont gardées.
- Poste : la mention « lecture seule » suit les droits en direct. Si une heure mal tapée empêche de fermer une horloge, la raison s'affiche.

## Bugs du C# corrigés ici

| Bug du C# | Ici |
|---|---|
| Interblocage MariaDB pendant l'incrément des versions : l'erreur est avalée, l'enregistrement est annoncé mais perdu | la transaction est rejouée |
| `load()` pendant le bloc où un élément commence ou se termine : le player peut rester bloqué | le nouvel élément est gardé et partira |
| Manque de données audio : jamais signalé (`Underrun`), donc aucun incident « sous-alimentation du player » | signalé, une fois par seconde de lecture au plus |
| Résumé des rapports : titres et artistes les plus diffusés vides (`{}`) dans l'API | `{"artist","title","plays"}` et `{"artist","plays"}` |
| Titres rapprochés : exports now-playing écrits en même temps, un ancien titre peut rester affiché | exports dans l'ordre, les périmés sont sautés |
| Pige : si le fichier de l'heure ne s'ouvre pas, plus rien n'est enregistré jusqu'à l'heure suivante, sans aucun message | nouvel essai toutes les 10 s, avec un avertissement puis une ligne de reprise |
| Webhook now-playing trop lent : échec jamais journalisé | journalisé |
| Test de connexion SHOUTcast, point de montage 0 ou négatif : mauvais port essayé | même port que la diffusion |
| Titre envoyé à un encodeur arrêté : exception | ignoré |
| Processeur externe impossible à démarrer : FFmpeg reste lancé | il est arrêté |
| ASIO : après un démarrage refusé, les suivants ne font rien, sans message | nouvel essai possible |
| WASAPI : micro débranché pendant une prise, le poste se ferme ; après un premier démarrage raté, plus aucune prise | erreur rendue, nouvel essai possible |
| WASAPI : sortie débranchée, le redémarrage ne fait rien | elle redémarre |
| Fichiers AIFF : 8 bits lus à l'envers, clic à la fin, certains fichiers refusés | lus correctement |
| Fichier rééchantillonné : reste de l'ancienne position après un déplacement | reparti à neuf |
| Un fichier illisible peut faire sauter le titre chargé juste après lui, pourtant bon | l'erreur est rattachée à son propre fichier |
| Reprise sur « extraits à venir » : l'élément est perdu | rendu d'abord |
| Tapis en boucle : il s'arrête à la fin du fichier après une reprise ou un redémarrage | il continue de boucler |
| Un événement à l'horaire illisible fait disparaître tous les suivants | ils sont gardés, le mauvais est signalé |
| Cartouche en boucle dont le fichier disparaît : un incident toutes les 10 ms | un seul incident |
| Cartoucheur fermé : ses players ne sont jamais rendus | rendus |
| Prise d'antenne interrompue après l'accord du serveur : le verrou reste pris et personne ne diffuse | le verrou est rendu |
| Prise d'antenne : pendant la copie des premiers titres, le bail n'est pas renouvelé et l'antenne peut être perdue | renouvelé |
| Réponse à un battement envoyé avant la prise : lue comme « antenne reprise » par le serveur | ignorée |
| Antenne reprise par le serveur : le moteur du poste baisse le son sans jamais s'arrêter ; un arrêt différé peut couper un moteur plus récent | il s'arrête, et n'arrête que lui |
| Nouvelle connexion : l'ancienne liaison peut marquer la nouvelle déconnectée | ignorée |
| `client.json` : deux raccourcis qui ne diffèrent que par la casse, ou `detachedScreens` nul, font perdre les réglages | réglages gardés |
| Journal de diffusion ou de voix coupé par une panne de courant : la ligne suivante est perdue aussi | gardée |
| Session : ancien jeton effacé avant que le coffre soit écrit ; fichier temporaire lisible par d'autres ; jeton laissé actif après une reprise ratée | corrigé |
| Linux : si le dossier de données n'existe pas, les réglages vont dans un dossier relatif | chemin complet |
| Téléchargement partagé : celui qui l'a demandé le premier annule, et les autres échouent | il continue tant que quelqu'un attend |
| Cache audio : un fichier plus gros que la limite est effacé juste après sa copie | gardé |
| WAV au bloc `fmt ` abîmé : pas de forme d'onde | lue quand même |
| Prise de voix sur un bus plein : micro et premier player gardés | rendus |
| Cartoucheur : si la copie locale ne s'écrit pas, une lecture ou un envoi pourtant réussi échoue | simple avertissement |
| Génération : un titre de durée nulle la fait tourner sans fin | elle s'arrête et le signale |
| Code de liste comparé tel que tapé : `" main "` crée une seconde liste MAIN | comparé dans sa forme rangée |
| Poser, remplir ou effacer une voix écrase une heure changée entre-temps | refusé |
| Deux prises de voix simultanées du même nom s'écrasent | deux fichiers |
| Heure recalculée ou rechargée en plusieurs écritures : une panne au milieu laisse un écran publicitaire marqué « intégré » que personne ne diffuse | une transaction |
| MariaDB : une génération rejouée donne un autre tirage pour la même graine | même tirage |
| Playlist : gain, intro, outro et titre modifiés jamais enregistrés | enregistrés |
| Le serveur et un studio peuvent prendre l'antenne au même moment | un seul |
| Silence : le bouche-trou d'urgence passe au titre suivant même si le son est revenu | il vérifie |
| Secours : une sortie reste ouverte après un démarrage raté ; une station retirée peut continuer à diffuser | fermées |
| Journal : une opération qui échoue bloque toutes les suivantes ; un enregistrement refusé peut être annoncé réussi | écartée ; dit |
| Suppression d'un titre : annoncée comme échouée alors qu'elle est faite, si la programmation échoue ensuite | réussie, avec une note |
| Piges S3 : le dossier illisible d'une station arrête la copie de toutes ; une liste vide ou en HTML est prise pour « aucun fichier » | les autres continuent ; erreur |
| Alertes : une date de démarrage dans le futur les rend muettes ; le refus d'une ancienne adresse bloque la nouvelle 10 minutes | corrigé |
| Compte rendu XML : un caractère de contrôle fait échouer l'export | retiré |
| Icecast de la maison : il écrase une sortie manuelle nommée `web-auto` | `web-auto-2` |
| Auditeurs : `/live` est confondu avec `/jazz/live` | point de montage exact |
| Import mAirList : la pénalité est multipliée par 10 à chaque import ; des clés en double le font échouer | gardée ; la première compte |
| Envoi d'un fichier au nom trop long : erreur 500 et reste sur le disque | refusé proprement |
| `secrets.key` reste vide si le disque est plein à sa création | effacé |
| Connexion : le temps de réponse révèle si un compte existe | même durée |
| Connexion : des essais envoyés ensemble passent la limite de tentatives | comptés dès le départ |
| Un mot de passe rangé vide accepte n'importe quel mot de passe | refusé |
| MariaDB : « jose » modifie ses propres droits en écrivant « josé » | refusé |
| Une session peut reprendre après une déconnexion simultanée | refusé |
| Une durée trop grande dans les réglages arrête le serveur | erreur claire |
| Audit : ligne perdue si le nom tapé est trop long (MariaDB) ; un client peut écrire de fausses lignes au journal | gardée ; impossible |
| Deux premiers démarrages simultanés créent deux secrets de connexion | un seul |
| Génération au démarrage (SQLite) : elle garde la base pour elle pendant tout le calcul, et les battements d'un studio à l'antenne sont refusés jusqu'à deux minutes | le calcul se fait sans bloquer la base |
| Une heure de plus peut être générée après l'ordre d'arrêt | arrêt immédiat |
| `PUT /rules/categories` accepte la catégorie d'une autre station | refusé |
| Stereo Tool : les cookies de session sont transmis à son interface, et sa liaison reste ouverte quand le droit est retiré | ni l'un ni l'autre |
| Import d'événements au XML abîmé, ou `/log/generate` avec un corps vide : erreur 500 | 400 ; aucune heure générée |
| Port de l'API déjà pris : le serveur garde l'antenne sans API | antenne rendue, le programme s'arrête |
| Commandes : valeur ignorée pour `station set --auto-generate*` et `encoder listen --source-timeout` ; ordre d'arguments documenté de `program` refusé | lue ; les deux ordres acceptés |
| Administration web : un message identique au précédent, pas encore lu, disparaît | affiché |
| Bouton MIC : mauvaise touche affichée au lancement si elle a été changée | la bonne |
| Démonstration : durées de plus d'une heure tronquées, « LOG MODIFIÉ » affiché à tort, heure fixe perdue en retirant des titres | corrigé |
| LOG : la réponse tardive d'un ancien jour ou d'une autre liste remplace ce qui est affiché ; listes en double ; sélection et blocs dépliés perdus pendant une relecture | ignorée ; une seule fois ; gardés |
| Horloges : une heure énorme devient négative ; copier une condition perd les titres de ses cas ; titres jamais relus après un échec | refusée ; gardés ; relus |
| Grille : après avoir choisi une autre liste et gardé ses modifications, « Enregistrer » écrit dans la mauvaise liste | dans la bonne |
| Grille et règles : ce qui est modifié pendant un enregistrement est marqué enregistré sans être envoyé | reste à enregistrer |
| Séquences : confirmer un retrait après avoir changé de séquence marque la mauvaise comme modifiée | la bonne |
| Campagnes : cocher « terminées » ou ouvrir une autre campagne pendant un enregistrement perd les modifications ; bilan affiché sous la mauvaise campagne ; une période jusqu'à l'an 9999 fige l'écran | corrigé |
| Réglages : une carte son absente du Lecteur B est effacée à l'enregistrement ; « non enregistré » affiché à tort | gardée, « (absent) » ; corrigé |
| Éditeurs de points et de mix : une écoute impossible ne dit pas pourquoi ; « Marqueurs indisponibles » aussitôt effacé | dit ; gardé |
| Piges : durée de conservation illisible et lecture impossible sans message | affichées |
| Fenêtres détachées : leur place est effacée par un enregistrement suivant | gardée |
| Médiathèque face à un vrai serveur : les colonnes fixes sont écrasées à 20 pixels, car les titres arrivent après l'écran | leur largeur normale |
| LOG : l'heure choisie ne se place pas en haut | en haut |
| Éditeur de mix : « Appliquer et fermer » grisé alors que l'enchaînement est chargé | actif dès le chargement |
| Voix : passer, arrêter ou abandonner pendant l'envoi perd la prise ; un import par-dessus une prise laisse l'ancien fichier | gardée ; effacé |

## Changements décidés

Ici, le poste ou le serveur C# faisait ce qui était prévu ; la version Rust fait autrement, à dessein.

| C# | Ici |
|---|---|
| Passage à l'heure d'hiver : `01.mp3` contient deux heures d'antenne | Un fichier par heure réelle : `02.mp3`, puis `02b.mp3` pour la seconde 02 h, case « 02h bis » dans les piges. Un poste C# ne montre pas cette case. Dans l'API, c'est l'heure `24` |
| `{duration}` perd les heures dans les titres diffusés : `1:05` pour 1 h 01 min 05 s | `1:01:05` |
| Carte son débranchée ou bloquée : rien ne prévient l'opérateur | Au bout de 2 secondes sans son : bandeau, « SORTIE SON COUPÉE » dans la bande d'état, ligne au journal. Le retour du son l'efface |
| Pilote ASIO qui demande un redémarrage (taille de tampon changée dans son panneau) : accepté, puis ignoré | La sortie est rouverte avec les nouveaux réglages, avec une très courte coupure |
| Médiathèque : un clic sur un en-tête de colonne ne trie jamais | Il trie, un second clic inverse |
| « Dupliquer » une campagne ou une séquence modifiée perd les modifications | Le poste demande avant |
| Fermer le poste perd sans question des repères, un mix ou une voix non validés, ou une voix posée puis modifiée | Le poste demande avant, et ramène à l'écran concerné. Pareil au changement d'antenne |
| Après une reprise, la playlist reste où elle était | Elle va au titre à l'antenne : à la connexion, au retour du serveur, et quand l'antenne passe du poste au serveur ou l'inverse |

## Comportements gardés, à trancher

Les changer modifierait des fichiers, ou ce que voient les auditeurs ou l'opérateur.

- **Modèles de titre** : un `{title}` écrit dans un nom d'artiste est remplacé aussi.
- **Événement manqué** : le retard toléré se compte depuis l'heure prévue, pas depuis l'heure de déclenchement.
- **« Lancer une liste »** : compté comme exécuté même si la liste n'existe pas ou est refusée.
- **Ligne « Commande » en tête de file** : après une reprise, elle est marquée « dépassé » et ne s'exécute jamais.
- **Tapis en boucle** : après un redémarrage, il n'est pas repris s'il a déjà joué plus longtemps que son fichier.
- **Webhooks rapprochés** : ils peuvent arriver dans le désordre.
- **Cache audio du poste** : deux fichiers du serveur qui ne diffèrent que par la casse partagent une copie ; un téléchargement repris ne vérifie pas que le fichier n'a pas changé.
- **Antenne rendue** : le titre en train de baisser n'est pas écrit au journal de diffusion.
- **Lot du journal de diffusion refusé par le serveur** : il bloque la file, la liaison reste « dégradée ».
- **`client.json` abîmé** : remplacé par les réglages par défaut, sans message.
- **Fichier de voix dont le nom contient `"`** : l'envoi échoue (macOS, Linux).
- **Programmation** : un genre et une ambiance de même texte partagent une taille de réserve ; l'historique ignore la séparation des titres ; une voix libre insérée recalcule l'heure sans les écrans des événements ; un import refusé laisse une heure vide.
- **Suppression** : une station supprimée laisse ses piges archivées et son nom dans les webhooks ; supprimer un original promeut toutes ses copies.
- **Durées** : « Retour du son après mm:ss » perd les heures ; les alertes disent « 60 s » et non « 1 min ».
- **Prise d'antenne par un studio** : le titre coupé n'a pas de ligne au journal de diffusion.
- **mAirList** : une pénalité négative arrête l'import en cours de route ; les noms de script se coupent sur `/`.
- **Limite de tentatives** : en IPv6, comptée par adresse exacte et non par réseau `/64`.
- **Tableau de bord Grafana et `docs/kubernetes.md`** : ils citent encore les métriques `dotnet_*`.
- **Fichiers de l'administration web** : compilés depuis `src/Server/Radio.Server.Api/Admin/Assets`, à déplacer quand `src/` disparaîtra.
- **Éditeur de repères** : la ligne pointillée qui suit la souris est invisible.
- **Cartoucheur** : après l'ajout d'une page, une touche peut encore jouer une cartouche de l'ancienne page.
- **Choix d'une cartouche** : Entrée avant la fin de la recherche pose l'ancienne ligne.
- **Médiathèque, recherche** : la première page est demandée deux fois à l'ouverture ; une recherche dépassée peut encore afficher son erreur ; une ligne relue perd ses catégories secondaires et ses dates.
- **Médiathèque, dossiers** : un sous-dossier illisible fait ignorer tout le dossier déposé ; « vide » ne tient compte des catégories secondaires que pour masquer un dossier, pas pour le griser.
- **Campagne dupliquée** : elle ne s'enregistre pas tant qu'aucun champ n'a changé.
- **Saisie pendant un enregistrement** (horloge, séquence, campagne) : remplacée par la version enregistrée.
- **Droits de programmation** : lus une fois, à l'ouverture de l'écran.
- **Import d'une heure** : « Les 1 élément de l'heure ».
- **« Enregistrer dans les deux titres »** : annoncé fait même si des lignes sont refusées.
- **Décaler une voix placée pendant sa réécoute** : la réécoute continue, alors que l'éditeur de voix l'arrête.
- **« Vider le cache »** : seulement les fichiers du premier niveau.
- **Playlist d'antenne** : après une reprise, la ligne que le serveur jouait reste « ON AIR ».
- **Colonnes déjà enregistrées trop étroites par le poste C#** : pas réparées.
- **Console** : le texte d'apprentissage parle d'une liste qui n'existe pas.
- **Aide** : la liste des licences tierces est celle du C#.

## Vérifier

```bash
cd rust
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace   # un test ouvre une vraie fenêtre ; sans écran : xvfb-run -a cargo test --workspace
```

Le client de studio contre un vrai serveur C# (`dotnet publish src/Server/Radio.Server.Host`), avec .NET et FFmpeg :

```bash
RADIO_CSHARP_SERVER=…/radio-server.dll cargo test -p radio-client-core --test live_server -- --ignored --test-threads=3
```

Le même essai contre le serveur Rust, sans .NET :

```bash
cargo build -p radio-server-host
RADIO_RUST_SERVER=$PWD/target/debug/radio-server cargo test -p radio-client-core --test live_server -- --ignored --test-threads=3
```

Après un changement de dépendance, réécrire la liste des bibliothèques livrées ([THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.fr.md)) :

```bash
python3 tools/notices.py
```

L'image Docker du serveur Rust, à la place de l'image C#, avec les mêmes réglages et la même base (depuis la racine du dépôt). Sauvegarder la base avant de l'essayer sur une vraie installation :

```bash
docker build -f rust/Dockerfile -t radio-server-rust:local .
cd deploy/docker && SERVER_IMAGE=radio-server-rust:local docker compose up -d --no-build
```

Le poste entier contre le serveur C# (connexion, prise d'antenne, coupure, second facteur, changements de station) :

```bash
RADIO_CSHARP_SERVER=…/radio-server.dll cargo test -p radio-client-desktop --test live -- --ignored
```

Ouvrir le poste, sans serveur ou avec un dossier de réglages à part :

```bash
cargo run --release -p radio-client-desktop -- --demo
cargo run --release -p radio-client-desktop -- --settings-dir /tmp/essai
```

Les tests du serveur avec MariaDB, et ceux où le vrai serveur C# reprend une installation écrite en Rust. Sans ces variables, ils ne vérifient rien et comptent comme réussis :

```bash
dotnet build tools/reference-server-api -c Release
RADIO_TEST_MARIADB="Server=127.0.0.1;Port=3306;User=root;Password=" RADIO_REFERENCE_API=…/Radio.Server.Tests.dll cargo test -p radio-server-api
```
