# ADR-0039 — API chiffrée : HTTPS auto-signé côté serveur, confiance au premier contact côté poste

[English](0039-tls-api.md) · **Français**

**Date** : 2026-09-25 · **Statut** : accepté (mise à jour du 2026-10-30 : paquet `.deb` retiré, ADR-0043 ; sous Kubernetes, TLS terminé
à l'Ingress avec un certificat public, ADR-0042) · **Origine** : l'API du serveur d'antenne (REST, WebSocket, flux de mise à jour Velopack) circulait en
HTTP clair sur 8080 ; mots de passe, jetons et paquets passaient en clair sur le LAN des studios et sur l'IP nue du serveur d'essai (adresse publique sans nom).

## Contexte
- Les studios sont sur des LAN sans nom DNS ni autorité de certification interne ; le serveur d'essai est une IP publique nue. Un certificat « Let's Encrypt »
  suppose un nom résolu depuis Internet (ou un défi DNS) : impossible pour `192.168.x.y`, lourd pour une radio locale.
- L'ADR-0016 laissait le TLS à un reverse proxy « dès que le port sort du LAN » ; l'ADR-0037 (installateur du poste, désormais dans l'installateur du poste) notait que le flux de mise à jour n'authentifiait pas son
  manifeste. Personne n'a mis de proxy, et il n'y en aura pas sur un mini-PC de studio.
- Les postes existants (client ≤ 0.2.6) ont `http://serveur:8080` dans `client.json` ; une bascule ne doit ni casser un studio en antenne ni demander
  de repasser sur chaque poste.
- Le client est en .NET 8 : `HttpClientHandler.ServerCertificateCustomValidationCallback`, `ClientWebSocket.Options.RemoteCertificateValidationCallback`
  et, pour Velopack 1.2.158, `SimpleWebSource(url, IFileDownloader)` permettent de brancher une seule politique de certificat partout.

## Décision
- **Serveur : deux écouteurs Kestrel** (`ApiServer.StartAsync`). HTTPS sur `RADIO_API_TLS_PORT` (8443, adresse `RADIO_API_BIND`) et HTTP clair sur
  `RADIO_API_PORT` (8080) dont l'exposition est pilotée par **`RADIO_API_HTTP=public|local|off`**. Les mêmes routes (REST, `/ws/`, `/updates/`) sont
  servies par les deux. **Défaut dans le code : `public`** (un serveur mis à jour continue de servir ses anciens postes) ; **défaut dans le conffile livré
  `deploy/deb/radio-server.env` : `local`** (127.0.0.1 : santé, watchdog, `curl` local), avec le commentaire qui dit de passer en `public` le temps de
  migrer d'anciens postes. Options CLI équivalentes `--api-tls`, `--api-tls-port`, `--api-http`. HTTP `off` + TLS `off` est refusé au démarrage (rien à écouter).
- **Certificat auto-signé généré au premier démarrage** (`RADIO_API_TLS=auto`, défaut ; `ServerCertificates`) : ECDSA P-256, dix ans, CN = nom d'hôte,
  SAN = nom d'hôte + toutes les adresses IP unicast de la machine au moment de la génération (IPv4 et IPv6 hors lien local) + `localhost` + `127.0.0.1` +
  `::1` ; fichiers `server.crt` / `server.key` (PEM, PKCS#8, 0600, dossier 0700) dans `RADIO_TLS_DIR` (défaut `<racine de données>/tls`, soit
  `/var/lib/radio-server/tls` sur le `.deb`, créé par le `postinst` ; l'unité systemd a déjà `ReadWritePaths=/var/lib/radio-server`, elle ne change pas).
  Régénéré seulement s'il manque : l'empreinte est stable. Certificat fourni : `RADIO_API_TLS=/chemin/cert.pem` + `RADIO_API_TLS_KEY`, ou `.pfx` +
  `RADIO_API_TLS_PFX_PASSWORD`. Tout certificat lu depuis un PEM est **réimporté en PKCS#12** (`new X509Certificate2(cert.Export(Pkcs12))`) : sous Windows
  (tests, dev), SChannel refuse une clé éphémère. `ApiOptions.Tls` vaut `off` par défaut pour l'objet (tests, hôtes embarqués) ; `radio-server run` part sur `auto`.
- **Empreinte SHA-256** (`AB:CD:…`) écrite dans le journal au démarrage, affichée par **`radio-server tls fingerprint`** (génère le certificat s'il manque) ;
  **`radio-server tls renew`** remplace le certificat, affiche la nouvelle empreinte et prévient que les postes devront oublier l'ancienne.
- **`GET /api/health`** (public, sans contrat) porte en plus `tls: { port, fingerprintSha256, selfSigned }` (`null` quand TLS est `off`) : c'est ce qui
  permet à un poste en http de basculer tout seul. Réponse typée `ServerHealthDto` (même JSON qu'avant, un champ de plus).
- **Poste : une politique de certificat** (`ServerCertificatePolicy`, `Radio.Client.Core`, sans interface) partagée par `ApiClient` (gestionnaire HTTP avec rappel de
  validation), le WebSocket (`HttpStationLink.CreateSocket`, rappel sur `wss://` ; `ApiClient.WebSocketUri` donnait déjà `wss` en https) et Velopack
  (`PinnedFileDownloader : IFileDownloader` derrière `SimpleWebSource`). Règle **TOFU** (confiance au premier contact, comme SSH) : chaîne valide (autorité
  publique) → accepté sans épingler ; sinon empreinte égale à celle épinglée pour `hôte:port` → accepté ; sinon aucune empreinte connue → **accepté et enregistré**
  (« Nouveau serveur : empreinte … enregistrée ») ; sinon **refus** : « Le certificat du serveur a changé (empreinte SHA-256 reçue …, attendue …). Si le serveur a été
  réinstallé ou son certificat renouvelé, oubliez l'empreinte dans Paramètres › Serveur. » Le refus sort de `HttpClient` en `CertificateRejectedException`
  (sous-classe de `HttpRequestException`) avec ce message, pas le texte générique de .NET. Les empreintes vivent dans `client.json`
  (`ClientConfig.TrustedServers` : hôte, port, empreinte, date du premier contact ; validées, aller-retour JSON).
- **Bascule automatique http → https** (`ConnectViewModel.OpenAsync`) : adresse enregistrée en `http://` → le poste lit `/api/health` ; si `tls.port` est là,
  il retente en `https://hôte:port` en **exigeant que l'empreinte présentée soit celle annoncée** (`ServerCertificatePolicy.Expect`, sinon refus écrit),
  enregistre la nouvelle adresse dans `ClientConfig.ServerUrl` (le flux de mise à jour dérivé la suit) et écrit « Connexion chiffrée activée (`https://<serveur>:8443`) » ;
  port https injoignable → reste en http et affiche « Connexion NON chiffrée : le serveur annonce TLS sur le port 8443 mais il est injoignable (pare-feu ?) ».
  Serveur ancien (pas de bloc `tls`) ou injoignable : rien ne change, la suite dit l'erreur réelle.
- **Écrit à l'écran** (règle « jamais une couleur seule ») : écran de connexion, badge **« Chiffré » / « Non chiffré »** sous l'adresse avec le détail (date du
  premier contact) ; bande d'état de l'antenne, puce **SERVEUR OK · CHIFFRÉ / NON CHIFFRÉ** ; Paramètres › SERVEUR, ligne « Certificat du serveur : empreinte
  SHA-256 …, auto-signé, enregistré le … » et bouton **« Oublier l'empreinte »** (agit tout de suite, sans ENREGISTRER : c'est ce qui débloque un poste devant
  un serveur réinstallé). Le texte « Flux utilisé : … » montre l'adresse https une fois basculée.
- **Velopack** : `UpdateManager(new SimpleWebSource(feedUrl, new PinnedFileDownloader(handler)))` — la version 1.2.158 accepte bien un `IFileDownloader`
  (`DownloadFile`, `DownloadBytes`, `DownloadString`) ; aucun changement de paquet. Manifeste et paquets suivent donc la même confiance que l'API.

## Écarté
- **Reverse proxy TLS (nginx / Caddy) devant 8080** : un second service à installer et à maintenir sur chaque serveur, et toujours pas de certificat pour une IP
  de LAN ; ne résout rien côté poste (il faudrait de toute façon accepter un certificat non reconnu).
- **Let's Encrypt / ACME** : exige un nom DNS public (ou un défi DNS avec un compte chez le registrar) ; hors de portée d'un studio sur `192.168.1.0/24`.
- **Autorité interne (CA de la radio) à installer dans le magasin Windows de chaque poste** : une action administrateur par poste et une CA à protéger ; le
  TOFU donne la même sécurité en pratique (le premier contact se fait sur le LAN, l'empreinte est vérifiable auprès du serveur) sans cette intendance.
  La politique accepte quand même une chaîne valide : une CA interne ou publique reste possible plus tard sans changer le client.
- **Accepter n'importe quel certificat** (`DangerousAcceptAnyServerCertificateValidator`) : chiffre mais n'authentifie pas ; un poste ne verrait jamais un
  serveur usurpé. Écarté.
- **Couper le HTTP clair d'un coup** : casserait les postes ≤ 0.2.6 au redémarrage du serveur ; d'où `public` par défaut dans le code et la période de transition.

## Conséquences
- **Le premier contact reste un acte de confiance** : l'annonce de `/api/health` en http peut être falsifiée sur le chemin. L'empreinte est donc écrite dans le
  journal serveur et affichée par `tls fingerprint` : le responsable la compare à celle de Paramètres › Serveur au moins une fois par poste. Un poste
  configuré directement en `https://` n'a pas cette fenêtre.
- **Renouvellement ou réinstallation du serveur** : tous les postes refusent jusqu'à « Oublier l'empreinte » (message explicite). `tls renew` le rappelle.
- **Adresse IP ajoutée après la génération** : elle n'est pas dans le SAN ; sans incidence pour le TOFU (l'épinglage est par empreinte), incidence seulement pour
  un client qui exigerait une chaîne valide. `tls renew` régénère avec les adresses du moment.
- **Publication du client** (`tools/release-client.ps1`) : `vpk download http` ne lit pas un flux https auto-signé ni un HTTP fermé ; le script reprend alors les
  paquets publiés par `scp` (même accès que le dépôt) pour construire le delta. Le lien d'installation `Setup.exe` en https provoque un avertissement de
  certificat dans le navigateur : donner l'empreinte, ou servir le `Setup.exe` en http pendant la transition.
- **Docker** : le port 8443 est publié en plus de 8080 ; le certificat vit dans le volume `radio-data`. Le healthcheck interne reste en http (`RADIO_API_HTTP=public`
  par défaut dans Compose ; `local` suffit aussi puisqu'il tourne dans le conteneur).
- **Pare-feu** : ouvrir 8443/tcp vers le LAN des studios ; 8080 ne sert plus qu'en local une fois les postes migrés.
- Client 0.2.7 ; serveur inchangé de version (le déploiement `.deb` est en continu sur le serveur d'essai).

## Complément du 2026-10-01 — Écran de connexion et Paramètres › Serveur (refonte 2026-10, lot E)
- L'état de la liaison reste écrit sous l'adresse (« Chiffré » / « Non chiffré » et le détail) ; les **erreurs de connexion s'écrivent sous
  le champ qu'elles concernent** : refus de certificat, serveur injoignable et version incompatible sous l'adresse du serveur, identifiants
  refusés sous le mot de passe. Le refus d'un certificat garde mot pour mot la phrase de `ServerCertificatePolicy` (« … oubliez l'empreinte
  dans Paramètres › Serveur ») : la section des Paramètres garde donc le nom « Serveur ». La version incompatible ne cite plus de numéro de
  contrat : « Ce poste (version …) n'est pas compatible avec ce serveur. Mettez à jour le poste : Paramètres › Serveur › Vérifier
  maintenant. »
- Paramètres › Serveur : la ligne d'empreinte et « Oublier l'empreinte » (qui agit tout de suite, sans Enregistrer) sont inchangées ; le champ
  d'adresse a son libellé en casse de phrase et l'exemple dessous. Un poste http qui bascule en https continue de l'écrire (« Connexion chiffrée
  activée (…) ») sous l'action de l'écran de connexion.
