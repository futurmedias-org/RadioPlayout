# Décisions d'architecture (ADR)

[English](README.md) · **Français**

Une décision par fichier : contexte, décision, conséquences, solutions écartées. Plusieurs ADR (notamment 0008, 0011, 0014, 0015, 0016, 0020, 0035, 0038,
0041, 0051) ont reçu des compléments datés quand la décision a évolué en exploitation : lire le fichier jusqu'au bout. Les ADR sont un **historique** :
une décision remplacée reste lisible, avec son statut, et les noms de classes ou de fichiers cités sont ceux de sa date.

- Pour comprendre le code d'aujourd'hui, commencer par [l'architecture](../architecture.fr.md).
- Pour installer et exploiter le serveur, partir de [l'index de la documentation](../README.fr.md).

Les numéros absents du tableau (0046, 0047, 0060) correspondent à des décisions retirées ; ils ne sont pas réutilisés.

## Ajouter une décision

Prendre le numéro qui suit le plus grand du tableau, créer `NNNN-titre-court.md` avec la date, le statut (proposé, accepté, remplacé par…), le contexte, la
décision et ce qui a été écarté, puis ajouter la ligne au tableau. Une décision qui évolue reçoit un « Complément du AAAA-MM-JJ » à la fin de son fichier ;
une décision remplacée garde son fichier et cite celle qui la remplace.

## Liste

| N° | Décision | Date |
|---|---|---|
| 0001 | [Client Windows / serveur Linux, un seul moteur audio partagé](0001-client-serveur-moteur-partage.fr.md) | 2026-09-20 |
| 0002 | [NAudio pour WASAPI/ASIO, isolé derrière `IAudioBackend`](0002-naudio-derriere-iaudiobackend.fr.md) | 2026-09-20 |
| 0003 | [Décodage par sous-processus FFmpeg](0003-decodage-ffmpeg-sous-processus.fr.md) | 2026-09-20 |
| 0004 | [Rings SPSC lock-free, événements RT republiés vers `Channel<T>`](0004-rings-spsc-et-pump-evenements.fr.md) | 2026-09-20 |
| 0005 | [La sortie logicielle est une sortie de production, pas un bouchon de test](0005-sortie-logicielle-horloge-serveur.fr.md) | 2026-09-20 |
| 0006 | [Schéma de médiathèque : par station, marqueurs en base, chemins hachés](0006-schema-mediatheque-multi-stations.fr.md) | 2026-09-20 |
| 0007 | [Tests d'intégration MariaDB : Testcontainers, sinon MariaDB portable, sinon ignorés](0007-mariadb-tests-portable-ou-conteneur.fr.md) | 2026-09-20 |
| 0008 | [Automation partagée, verrou d'antenne à bail, reprise par le serveur](0008-automation-partagee-et-verrou-antenne.fr.md) | 2026-09-21 |
| 0009 | [Éditeur de cue : formes d'onde compactes en base, marqueurs validés côté serveur, pré-écoute PFL](0009-editeur-de-cue-formes-d-onde-en-base.fr.md) | 2026-09-21 |
| 0010 | [Cartwall : un player préchargé par cellule, disposition versionnée par station](0010-cartwall-players-precharges.fr.md) | 2026-09-21 |
| 0011 | [Programmation musicale : horloges, grille, rotation, log par heure](0011-programmation-musicale.fr.md) | 2026-09-21 |
| 0012 | [Événements horodatés et moteur d'Actions](0012-evenements-et-actions.fr.md) | 2026-09-21 |
| 0013 | [Encodeurs de flux, chaîne DSP, métadonnées](0013-encodeurs-dsp-metadonnees.fr.md) | 2026-09-21 |
| 0014 | [Voice tracking : un élément normal, une session côté studio, un service côté serveur](0014-voice-tracking.fr.md) | 2026-09-21 |
| 0015 | [Sécurité d'antenne, logger d'antenne, santé et reporting](0015-securite-antenne-logger-reporting.fr.md) | 2026-09-21 |
| 0016 | [API REST + WebSocket, comptes, contrat de version, GPIO](0016-api-rest-websocket-securite.fr.md) | 2026-09-21 |
| 0017 | [Packaging : .deb auto-contenu, image Docker, installateur Windows](0017-packaging.fr.md) (remplacé en partie par 0043 : `.deb` et systemd retirés) | 2026-09-21 |
| 0018 | [Configuration du poste v2 : un périphérique par bus, fenêtre Paramètres, raccourcis remappables](0018-configuration-poste-v2.fr.md) | 2026-09-21 |
| 0019 | [Marqueurs étendus : intro 2/3, hook, boucle, ancre (contrat 1.1)](0019-marqueurs-etendus.fr.md) | 2026-09-21 |
| 0020 | [Grille jour × heure éditable, rotations, listes séparées, dialogue Générer](0020-grille-rotations-listes.fr.md) | 2026-09-21 |
| 0021 | [Éditeur de mix : la transition se règle sur la ligne, à chaud si besoin](0021-editeur-de-mix.fr.md) | 2026-09-21 |
| 0022 | [Refonte UI : système de design, fenêtre d'antenne en trois bandes, squelette commun](0022-refonte-ui.fr.md) | 2026-09-21 |
| 0023 | [Deux players exclusifs, une carte son par player, barre de navigation](0023-carte-son-par-player.fr.md) | 2026-09-22 |
| 0024 | [Densité de régie : une heure de playlist à l'écran](0024-densite-regie.fr.md) | 2026-09-22 |
| 0025 | [Séquences musicales séparées des horloges](0025-sequences-musicales.fr.md) | 2026-09-22 |
| 0026 | [Campagnes publicitaires : réservations jour × heure × écran, remplissage des écrans, preuve de passage](0026-campagnes-publicitaires.fr.md) | 2026-09-22 |
| 0027 | [Tirage par pénalités graduées et séparation « piste »](0027-tirage-par-penalites.fr.md) | 2026-09-22 |
| 0028 | [Masque de diffusion hebdomadaire de 168 heures par élément](0028-masque-diffusion-168h.fr.md) | 2026-09-22 |
| 0029 | [« Extraits à venir » : hooks des prochains titres montés à la volée](0029-extraits-a-venir.fr.md) | 2026-09-22 |
| 0030 | [Éléments « Flux » et « Commande » dans la playlist](0030-flux-et-commande.fr.md) | 2026-09-22 |
| 0031 | [Audit des heures de log et auditeurs dans l'as-run](0031-audit-heures-auditeurs.fr.md) | 2026-09-22 |
| 0032 | [Migration de la base mAirList vers le schéma Radio](0032-migration-mairlist.fr.md) | 2026-09-22 |
| 0033 | [Éditeur d'horloges dans le client et ergonomie mAirList de la grille](0033-editeur-horloges-grille-ergonomie.fr.md) | 2026-09-22 |
| 0034 | [Passe UX : éditeur de cue et médiathèque à la mAirList](0034-passe-ux-cue-mediatheque.fr.md) | 2026-09-22 |
| 0035 | [Médiathèque « vraie base » : ajout de fichiers depuis le poste ; plus de corbeille, suppression définitive (complément du 2026-11-07)](0035-mediatheque-ajout-depuis-le-poste.fr.md) | 2026-09-23 |
| 0036 | [Éditeur de cue « opérateur d'abord » : une colonne, un transport, cinq boutons, le reste sous « Avancé »](0036-editeur-de-cue-operateur-d-abord.fr.md) | 2026-09-23 |
| 0037 | [Installateur Windows et mise à jour automatique du poste : Velopack, flux servi par le serveur d'antenne](0037-installateur-windows-velopack.fr.md) | 2026-09-24 |
| 0038 | [Intégration de la console DHD RM2200D : écoute à sens unique, déclencheurs appris par l'exemple, règles côté poste](0038-integration-console-dhd-rm2200d.fr.md) | 2026-09-24 |
| 0039 | [API chiffrée : HTTPS auto-signé côté serveur, confiance au premier contact côté poste](0039-tls-api.fr.md) | 2026-09-25 |
| 0040 | [Chaîne Stereo Tool externe : FLAC vers un mount Icecast d'entrée, Stereo Tool pousse le flux public](0040-chaine-stereo-tool-externe.fr.md) (remplacé par 0041 ; fichiers retirés le 2026-10-30) | 2026-09-25 |
| 0041 | [Stereo Tool intégré au serveur d'antenne, secours brut automatique, sorties de diffusion réglées depuis le poste](0041-stereo-tool-integre.fr.md) | 2026-10-03 |
| 0042 | [Serveur d'antenne sur Kubernetes : un pod par station, sondes dédiées, TLS à l'Ingress](0042-kubernetes.fr.md) (remplacé en partie par 0043 : Kustomize retiré) | 2026-10-21 |
| 0043 | [Déploiement Helm, Kustomize retiré](0043-deploiement-helm.fr.md) | 2026-10-30 |
| 0044 | [Administration web servie par le serveur sous /admin](0044-administration-web.fr.md) | 2026-10-31 |
| 0045 | [Audio natif du poste par miniaudio : WASAPI et Core Audio par une bibliothèque C maison, ASIO reste à NAudio](0045-audio-natif-miniaudio.fr.md) | 2026-10-31 |
| 0048 | [Synchronisation des postes : versions par domaine en base, poussées par le WebSocket](0048-synchronisation-des-postes.fr.md) | 2026-11-03 |
| 0049 | [Un serveur héberge toutes les stations actives de sa base : démarrage et arrêt à chaud, fichiers par station, Icecast automatique (contrat 1.15)](0049-hebergement-multi-stations.fr.md) | 2026-11-04 |
| 0050 | [Thème sur mesure du poste : un manifeste, une palette composée sur le poste, un garde-fou](0050-theme-sur-mesure.fr.md) | 2026-11-05 |
| 0051 | [Flux de secours : repli Icecast, processus qui n'écrit jamais en base, relais des sorties externes ; au retour, le serveur reprend la suite là où le secours l'a menée (complément du 2026-11-08)](0051-flux-de-secours.fr.md) | 2026-11-05 |
| 0052 | [Export Prometheus : un port dédié, une exposition écrite à la main, un tableau de bord Grafana](0052-export-prometheus.fr.md) | 2026-11-05 |
| 0053 | [Alertes Discord par webhook, réglées depuis l'administration web](0053-alertes-discord.fr.md) | 2026-11-05 |
| 0054 | [Sobriété du serveur d'antenne : pas d'attente active, pas de GC forcé, une station vide ne tourne plus en boucle](0054-sobriete-du-serveur-d-antenne.fr.md) | 2026-11-05 |
| 0055 | [Le serveur reprend lui-même les versions du poste, si elles vont avec lui](0055-le-serveur-reprend-les-versions-du-poste.fr.md) | 2026-11-06 |
| 0056 | [Double authentification : un code par téléphone aux connexions par mot de passe, jamais sur une session ouverte](0056-double-authentification.fr.md) | 2026-11-06 |
| 0057 | [Stockage S3 des piges : envoi à côté de l'antenne, copie vérifiée avant toute suppression, écoute relayée par le serveur](0057-stockage-s3-des-piges.fr.md) | 2026-11-06 |
| 0058 | [Connexion d'applications déclarées par la session de l'administration web (OpenID Connect)](0058-connexion-des-applications-par-la-session-d-administration.fr.md) | 2026-11-06 |
| 0059 | [Droits par compte : plus de rôle fixe, des règles par catégorie et par station](0059-droits-par-compte.fr.md) | 2026-11-06 |
