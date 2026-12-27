# ADR-0052 — Export Prometheus : un port dédié, une exposition écrite à la main, un tableau de bord Grafana

[English](0052-export-prometheus.md) · **Français**

**Date** : 2026-11-05 · **Statut** : accepté · **Origine** : pouvoir brancher le serveur d'antenne sur Grafana depuis le chart Helm. Avant cet ADR, le serveur n'exposait
aucune métrique : seulement `/api/health`, les sondes (ADR-0042) et son journal.

## Contexte
- Le chart est déployé en production sur un pod unique en stratégie `Recreate` : tout changement du pod coupe l'antenne quelques secondes. L'export doit donc être coupé par
  défaut et ne rien changer au rendu tant qu'on ne l'active pas.
- Le serveur peut tenir plusieurs stations dans un processus (ADR-0049) ; une station en erreur n'a plus de moteur, donc plus rien à lire.
- Prometheus lit en HTTP, le plus souvent sans authentification, depuis le réseau du cluster ou d'ailleurs. Le serveur manipule des titres, des chemins, des mots de passe de
  sorties, des messages d'erreur qui contiennent tout cela.
- Rien ne doit pouvoir ralentir l'antenne, ni empêcher le serveur de démarrer à cause d'un réglage de supervision.

## Décisions

### Un port dédié qui ne sert que `GET /metrics`
`RADIO_METRICS_PORT` (0 par défaut : aucun écouteur, comme avant) ouvre un écouteur HTTP en clair sur `RADIO_API_BIND`, comme le port des sondes (ADR-0042). Ce port répond 404 à tout
le reste, et `/metrics` n'existe sur aucun autre port : l'API reste en jeton et en TLS, ce port n'y donne aucun accès. Le traitement passe avant le reste du pipeline (ni contrat, ni
authentification, ni compression). `/metrics` n'est pas l'API du poste : aucun changement de `Radio.Contracts`.

**Un port mal réglé n'arrête pas le serveur** : même port que l'API ou les sondes, port déjà pris, port hors bornes : erreur au journal, l'API démarre sans export. Sans cela, une
erreur de supervision couchait le processus d'antenne au démarrage, en boucle.

### Aucune donnée dans les étiquettes
Pas d'authentification sur ce port, donc rien de sensible : ni secret, ni chemin, ni identifiant, ni titre, ni adresse de serveur de flux, ni message d'erreur. Les valeurs d'étiquettes sont le code
de station, le nom de la sortie choisi par l'exploitant, et des constantes du code (`mode`, `state`, `check`, `kind`, `channel`, `generation`, `version`, `contract`). Un test relit la sortie réelle
d'un serveur rempli de données reconnaissables et y cherche chacune d'elles.

La nature d'un incident (`kind`) est une constante du code, mais passe quand même par une garde : forme limitée, 40 natures au plus par station, le reste dans `autre`. Une cardinalité qui dérape
coûte cher à un Prometheus et se répare mal.

### Sans dépendance : une petite classe plutôt qu'une bibliothèque
`PrometheusExposition` écrit le format texte 0.0.4 : `# HELP`, `# TYPE`, regroupement par famille, échappement. Environ 70 lignes. Les bibliothèques (`prometheus-net`, OpenTelemetry) apportent des
registres et des collecteurs de fond dont on n'a pas besoin : ici chaque relevé lit l'état au moment où il est demandé, il n'y a rien à enregistrer entre deux. Le jour où il faudra des
histogrammes, la question se reposera.

### L'antenne n'attend jamais l'export
- Les valeurs en mémoire sont lues directement, les mêmes lectures que le WebSocket (4 fois par seconde) et les sondes : verrou de playlist qui ne touche jamais le fil audio, vumètre et détecteur de
  silence déjà hors du fil audio.
- Les lectures en base (heures générées d'avance, éléments manquants, stations actives) partent en tâche de fond : une seule à la fois, limitée à 10 s, valeurs gardées ~60 s. Un relevé les attend au
  plus 2 s, puis répond avec les dernières connues. Base en panne : 15 s entre deux essais, `radio_station_database_up` à 0, et les heures d'avance continuent de baisser depuis le dernier horizon lu.
- Un relevé est calculé au plus une fois par seconde, quel que soit le nombre de requêtes : ce port n'a pas d'authentification.
- Une section en erreur n'empêche pas les autres de sortir ; `radio_metrics_collect_errors_total` le compte, et le journal le dit, au plus toutes les 5 minutes.

### Les incidents sont comptés en mémoire
`radio_incidents_total` s'abonne à `IncidentRaised` plutôt que de compter la table `Incidents` : ni requête sur une table qui grandit, ni dépendance à la base justement quand elle tombe. Compteurs
remis à zéro au redémarrage, ce que `rate()` et `increase()` gèrent. Limite assumée : un incident levé avant le démarrage de l'API (reprise après redémarrage) n'est pas compté. Les natures connues
partent à 0 : un compteur qui n'existe qu'après son premier incident cache cet incident à `increase()`.

### « Hors antenne » doit survivre à la panne qu'il annonce
Une station en erreur ou en attente (ADR-0049) n'a plus de moteur : ses séries disparaîtraient, et son alerte s'éteindrait d'elle-même. Elle sort donc à 0 (`radio_station_hosted`, `radio_station_on_air`,
`radio_station_studio_on_air`). En mode une station, les autres stations de la base sont tenues ailleurs : elles n'apparaissent pas.

Hors antenne s'écrit `radio_station_on_air == 0 and radio_station_studio_on_air == 0` : un poste studio qui tient l'antenne, le serveur en veille chaude, n'est pas une panne. Pour la même raison,
`radio_station_silence_active` ne vaut 1 que si le serveur tient l'antenne, comme le contrôle de santé : en veille chaude, son bus est muet par construction.

### Unités de base
`radio_station_scheduled_ahead_seconds` plutôt que des heures, conformément aux conventions de Prometheus ; le tableau de bord et l'alerte convertissent. Exception assumée : les niveaux audio restent en
`_dbfs` et `_db`, l'unité du métier, sans équivalent de base utile. Les métriques de processus prennent les noms standard (`process_*`), pour que les tableaux de bord génériques les comprennent.

### Chart
- `metrics.enabled` à faux : rendu identique, octet pour octet, somme de contrôle de la ConfigMap comprise ; vérifié contre le rendu d'avant sur tous les jeux de `ci/`.
- **Un Service à part, toujours ClusterIP** (`<release>-metrics`), plutôt qu'un port de plus sur le Service principal : celui-ci peut être un LoadBalancer ou un NodePort vers un réseau de studios, et
  ce port n'a pas d'authentification.
- NetworkPolicy : le port ne s'ouvre qu'aux sources de `metrics.networkPolicy.from`. Liste vide : aucune règle, car une règle sans `from` ouvrirait le port à tout le monde.
- `serviceMonitor`, `prometheusRule` et `grafanaDashboard` sont facultatifs et **ne touchent pas au pod** : seul `metrics.enabled` le relance, une fois.
- Le tableau de bord vit en deux exemplaires (`deploy/grafana/` pour l'importer, `deploy/helm/radio-server/dashboards/` pour le chart, qui ne lit que ses propres fichiers) ; un test les garde identiques.

### Tableau de bord
Une variable de source de données et une variable `station`, aucun nom de station en dur, pas de `__inputs` (le sidecar de Grafana ne sait pas les remplir). Formes choisies selon ce que l'exploitant doit
lire : des tuiles pour un état (toujours un libellé en plus de la couleur), un tableau pour comparer les stations et les sorties, une frise pour voir ce qui s'est passé et quand, des barres classées pour les incidents
par nature, jamais deux échelles sur un même graphique. La paire bleu et orange passe le contrôle de daltonisme sur les fonds clair et sombre de Grafana.

### Complément du 2026-11-05 : le flux de secours
`radio_station_secours_ready{station}` (ADR-0051) : 1 si le flux de secours d'une station couverte a une source, 0 sinon. La série n'existe pas sans `secours.enabled` : un serveur sans secours n'a rien à alerter. Lue en base avec le reste (~60 s) ; base muette : la dernière valeur connue. Alerte facultative `RadioSecoursWithoutSource`, rendue seulement avec le secours. Le tableau de bord Grafana n'a pas changé.

## Conséquences
- Activer l'export relance le pod une fois : quelques secondes hors antenne. Le reste se branche ensuite sans coupure.
- Les niveaux audio sont un échantillon de 50 ms à chaque relevé, pas une mesure continue : ils montrent une antenne vivante ou morte, pas un loudness.
- `--no-api` coupe aussi l'export.
- Deux serveurs avec le même code de station dans un même Prometheus se mélangent dans le tableau de bord : il filtre sur `station` seul.

## Alternatives écartées
- **Sur le port de l'API, avec un jeton** : l'API est publique derrière l'ingress, et distribuer un jeton à Prometheus n'apporte rien tant que la sortie ne contient rien de sensible.
- **Sur le port des sondes** : le kubelet n'a pas besoin des métriques, et les ouvrir à Prometheus ouvrirait aussi les sondes.
- **OpenTelemetry en poussée** : une dépendance et un collecteur de plus, pour un serveur qu'un simple `GET` suffit à lire.
- **Compter les incidents en base** : voir plus haut.
