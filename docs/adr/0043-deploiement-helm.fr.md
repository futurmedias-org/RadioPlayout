# ADR-0043 — Déploiement Helm, Kustomize retiré

[English](0043-deploiement-helm.md) · **Français**

**Statut** : accepté (2026-10-30). **Remplace en partie** ADR-0042 (manifestes Kustomize `deploy/k8s`) et ADR-0017 (paquet `.deb`, unité
systemd). Restent valables les décisions côté serveur d'ADR-0042 : une seule instance à l'antenne, sondes `/healthz/live` et
`/healthz/ready` sur `RADIO_PROBE_PORT`, `RADIO_TRUSTED_PROXIES`, `RADIO_INSTANCE_ID`, `RADIO_DB_WAIT`, `RADIO_ADMIN_PASSWORD`, journaux
JSON sur la sortie standard, TLS terminé à l'ingress, pas de limite CPU.

**Contexte** : Radio Playout est un produit générique, destiné à être loué à de nombreuses stations ; les premières stations déployées ne
sont que des exploitations parmi d'autres. Or le dépôt portait :

- des **overlays Kustomize par station** (`deploy/k8s/overlays/<station>`) : noms, domaines, registre, nœuds, tailles de volumes et
  particularités d'un cluster donné, versionnés avec le produit ;
- une **base Kustomize** peu paramétrable : chaque variante (base externe, médiathèque NFS ou SMB, Traefik, Stereo Tool, Icecast) demandait
  un patch JSON écrit à la main par l'exploitant ;
- **trois façons d'installer** le serveur (`.deb` + systemd, Docker Compose, Kubernetes), chacune avec sa documentation et ses scripts, plus
  les fichiers de la chaîne Stereo Tool externe d'ADR-0040 (installateur, unité, règle nftables), remplacée depuis par le traitement
  intégré d'ADR-0041.

Une première tentative de chart Helm (branche locale `archive/helm-chart`, antérieure au travail Kubernetes de la forge) avait de bons
choix (Recreate, secrets générés et conservés, modes de médiathèque, ingress d'administration préparé), mais reposait sur une variable
`RADIO_API_FORWARDED_HEADERS` depuis remplacée par `RADIO_TRUSTED_PROXIES`, sur `/api/health` comme sonde et sur un script d'attente de la base.

## Décision

### Deux méthodes d'installation, une seule image

- **Kubernetes : chart Helm `deploy/helm/radio-server`**, méthode de production. Générique (station `RADIO`, « Ma radio », `/srv/audio`,
  `radio.example.org`), sûr par défaut, vérifié par `helm lint --strict` et `helm template` sur six jeux de valeurs (`ci/`), publié dans le
  registre Helm de la forge sur chaque tag `vX.Y.Z`.
- **Docker Compose `deploy/docker`**, pour essayer sur une machine ou équiper une petite station : MariaDB, service `init`, serveur, Icecast
  de contrôle en profil.
- **Retirés** : `deploy/k8s` (Kustomize), `deploy/deb`, `tools/deb-check.sh`, `deploy/radio-server.service`, `deploy/stereotool`, et les jobs
  de CI correspondants. Le code ne connaît plus l'arborescence du `.deb` ; la configuration passe par les seules variables `RADIO_*`
  (`docs/configuration.md`).
- **Les valeurs des stations vivent hors du dépôt** (dépôt ou dossier d'infrastructure de l'exploitant) ; les deux overlays existants ont été
  convertis en fichiers de valeurs Helm hors dépôt, avec leur correspondance et la procédure de bascule.

### Choix du chart

- **Deployment à une réplique, stratégie `Recreate`** (et non StatefulSet) : Kubernetes arrête l'ancien pod (arrêt propre : position notée,
  verrou rendu) avant de créer le nouveau ; un StatefulSet n'offre pas `Recreate` et n'apporte rien à une seule réplique dont le volume de
  données est une PVC du chart. Aucune valeur ne permet plus d'une réplique.
- **Migrations dans un conteneur d'initialisation** (`radio-server migrate`, puis `station add --if-missing`), plutôt qu'un hook
  `pre-upgrade` :
  - elles passent **après l'arrêt de l'ancienne version et avant le démarrage de la nouvelle**, avec la même image : jamais un ancien serveur
    à l'antenne sur un schéma déjà migré (ce qu'un hook `pre-upgrade` provoquerait, l'ancien pod tournant encore pendant le hook) ;
  - elles fonctionnent **à la première installation** : un hook `pre-install` passerait avant que la base intégrée n'existe ;
  - elles fonctionnent avec un **rendu côté client** (Argo CD, Flux), qui traduit mal les hooks Helm, et sans Job ni nettoyage à gérer ;
  - `migrate` est idempotent et rapide sur un schéma à jour : le relancer à chaque démarrage du pod ne coûte rien ; il attend la base
    (`RADIO_DB_WAIT`) au lieu de boucler en CrashLoopBackOff.
  Contrepartie : une migration en échec laisse la station hors antenne jusqu'au retour arrière (restauration de la sauvegarde prise avant la
  montée de version) ; le guide l'impose avant chaque `helm upgrade`.
- **Sécurité par défaut** : non root (UID / GID 999 de l'image), `fsGroup`, racine en lecture seule, aucune capacité (`SYS_NICE` n'a pas
  d'effet pour un processus non root sous Kubernetes, faute de capacités ambiantes), seccomp `RuntimeDefault`, jeton de compte de service
  non monté, `enableServiceLinks: false`. Compatible avec le profil Pod Security « restricted », sauf médiathèque ou Stereo Tool en `hostPath`.
- **NetworkPolicy activée par défaut** : l'API et l'interface web de `stereo_tool_cmd` (sans mot de passe) ne sont ouvertes qu'au contrôleur
  d'ingress ; la base intégrée qu'au serveur. Quand c'est le cas, `RADIO_TRUSTED_PROXIES` prend par défaut les réseaux privés (seul l'ingress
  peut alors parler au pod) ; sinon il faut le renseigner.
- **Secrets** : mots de passe de la base intégrée et mot de passe initial d'`admin` (`RADIO_ADMIN_PASSWORD`) fournis par un secret existant
  ou générés une fois et conservés (`lookup`, `helm.sh/resource-policy: keep`) ; la chaîne `RADIO_DB` est composée dans le pod par
  l'expansion `$(DB_PASSWORD)`, jamais écrite en clair dans un objet.
- **Pas de limite CPU** par défaut (quota CFS : trous dans le flux), requête d'un cœur, limite mémoire ; le guide explique comment dimensionner
  avec Stereo Tool.
- **Médiathèque** : PVC existante, NFS, SMB (pilote CSI, PV + PVC créés par le chart, uid / gid de l'image dans les options de montage) ou
  dossier du nœud, toujours montée au chemin des racines de scan en base.
- **Identité dans le verrou d'antenne** : nom de la release par défaut (reprise immédiate après un arrêt brutal, décision d'ADR-0042) ;
  `instanceId: pod` pour le nom du pod quand le risque d'un pod fantôme sur un nœud isolé prime.
- **Préparé, désactivé** : hôte d'administration (`/admin`) et interface Stereo Tool sous `/stereotool/` derrière l'authentification externe
  d'ingress-nginx, pour l'interface d'administration web à venir. *Complément du 2026-10-31* (ADR-0044) : l'administration web est
  livrée et passe déjà par l'ingress des postes (`https://<hôte>/admin`) ; `adminIngress` (qui route aussi le mandataire Stereo Tool) et
  `stereoToolIngress` (auth-url `/api/admin/auth-check`, auth-signin `/admin/login`) fonctionnent et restent facultatifs.

### CI

Un seul job sur le runner de la forge : build, trois suites de tests, `helm lint` / `helm template` de chaque jeu `ci/`,
`docker-compose config`, image amd64 (BuildKit) chargée dans le cluster et poussée dans le registre sur `main` et les tags, chart publié sur
les tags.

## Conséquences

- Une station s'installe par `helm install … -f valeurs.yaml` ; ses particularités tiennent dans son fichier de valeurs, hors du produit.
- La bascule des stations déjà déployées par Kustomize demande une intervention (objets Kustomize retirés un par un, PVC reprises par
  `existingClaim`, base transférée ou gardée en externe), décrite avec leurs valeurs hors dépôt.
- Il n'y a plus de paquet `.deb` : une installation sans conteneur reste possible (publication .NET, variables `RADIO_*`, unité de service
  écrite par l'exploitant ; `run` sait parler à systemd par `NOTIFY_SOCKET`), mais n'est plus livrée ni documentée pas à pas.
- L'image Icecast (`libretime/icecast`) et le comportement de l'image officielle MariaDB en lecture seule restent à valider sur un cluster
  réel ; le chart laisse la racine de MariaDB en écriture.
- Guide : `docs/kubernetes.md` ; démarrage Compose : `README.md`.
