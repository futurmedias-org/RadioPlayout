# Supervision, journaux et incidents

[English](supervision.md) · **Français**

Le serveur surveille sa propre santé, écrit ses incidents au poste et répond aux sondes de son conteneur. Il expose aussi `/api/health`, un export Prometheus et des alertes Discord en option.

## La santé

Contrôles nommés : **audio qui avance**, **base**, **silence**, **encodeurs**, **piges**. Sondes sur le port 8081 :

- `/healthz/live` répond 503 seulement si l'audio n'avance plus : `restart: always` et le `HEALTHCHECK` de l'image sous Compose, la sonde de vivacité sous Kubernetes relancent le serveur, qui reprend le titre à sa position ;
- `/healthz/ready` répond 503 pendant l'arrêt : le Service n'envoie plus de postes vers ce pod.

```bash
curl -sk https://<serveur>/api/health | jq     # status, uptimeSeconds, station, airState, tls
```

Détail par station (droit `antenne.voir`) : `GET /api/stations/<STATION>/health`, `/encoders/status`, `/silence`, `/logger`.

## Les journaux

| Où | Quoi |
|---|---|
| `kubectl logs`, `docker compose logs` | sortie standard du serveur : démarrage, chargements d'heures, bouche-trous, secours, incidents, générations, Stereo Tool ; une ligne JSON par événement avec `RADIO_LOG_FORMAT=json` |
| `RADIO_Logging__Directory` | copie fichier quotidienne, facultative |
| `ui-errors.log` du dossier du poste | erreurs du poste, exécutions des règles de console, échecs de mise à jour |

Recherches utiles (`LOGS` : `kubectl -n radio logs deploy/radio-server -c radio-server`, ou `docker compose logs radio-server`) :

```bash
$LOGS | grep -E "Bouche-trou|Secours"
$LOGS | grep InsertList
$LOGS | grep -E "Génération automatique|À CORRIGER|Incident programmation"
$LOGS | grep empreinte
```

## Les incidents

Les incidents d'antenne sont écrits en base et poussés aux postes par le WebSocket (bande d'alertes ambre) :

| Incident | Origine |
|---|---|
| Silence, reprise de secours | détecteur de silence (10 s sous −50 dBFS), paliers toutes les 15 s |
| Fichier manquant ou illisible | l'élément est sauté |
| Flux coupé / rétabli | encodeur |
| Client perdu, reprise par le serveur | verrou d'antenne |
| Événement raté de plus de 60 s | moteur d'actions (jamais rejoué) |
| Extraits à venir non montés | sauté |
| Programmation : horizon sous 7 jours, génération en échec | génération automatique |
| Disque des piges sous 2 Go | enregistrement suspendu |
| Trou avant une heure fixe | bouche-trou inséré |

## Les alertes

- **Discord** : webhooks dans l'administration web, écran Alertes ([Alertes Discord](../../administration-web.fr.md#alertes-discord)).
- **Prometheus et Grafana** : `metrics.enabled` du chart, avec ses règles d'alerte et son tableau de bord (ADR-0052). Liste des alertes et des métriques : [Supervision](../../kubernetes.fr.md#supervision--prometheus-et-grafana).

## Mémoire

`run --gc-minutes N` écrit un rapport mémoire périodique (tas retenu après collecte complète, working set). Il sert aux essais d'endurance (`tools/endurance.sh`).

Décision : [ADR-0015](../../adr/0015-securite-antenne-logger-reporting.fr.md).
