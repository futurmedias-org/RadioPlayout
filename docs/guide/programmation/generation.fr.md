# Générer et régénérer, génération nocturne

[English](generation.md) · **Français**

Le serveur génère tout seul, chaque nuit à 03:30, toutes les listes jusqu'à J+14, sans toucher aux heures existantes. Le programmateur
régénère une période quand il a changé une horloge, une séquence ou une règle, avec un aperçu obligatoire.

## Générer = toutes les listes

« Générer une période » produit **toutes les listes, les écrans d'abord**, puis la liste principale :

- la principale recopie les écrans intégrés par un créneau « Écran (liste séparée) », ou réserve la place des écrans que leur événement
  insérera ;
- l'heure fait 60:00 au total, écrans compris, à −5 s / +10 s ([Durée d'antenne et heure complète](heure-complete.fr.md)) ;
- un écran généré seul (`--list PUB15`) recalcule la durée des heures principales de la période ;
- une seule génération à la fois par station (manuelle ou automatique) : une seconde attend puis répond « génération en cours ».

Les heures **déjà chargées** dans la playlist ne sont jamais régénérées (« Heure déjà à l'antenne »).

## Régénérer… (au poste)

Bouton **Régénérer…** de l'onglet LOG (Ctrl+Maj+G) :

1. **Période** et **plage horaire** (listes d'heures « 06:00 ») ; la liste (« Toutes les listes (écrans puis principale) » par défaut).
2. **Écraser les heures planifiées** : décoché par défaut ; **Conserver les heures modifiées à la main** ; numéro de tirage sous « Avancé ».
3. **Aperçu** calculé à l'ouverture, groupé par effet : à générer, à régénérer, conservées, déjà dans la playlist (intouchables, en gris).
4. Le bouton vert dit son effet : « Régénérer 13 heures » (ou « Rien à générer », neutre).
5. Le **rapport** s'affiche à droite après l'écriture : résumé en une phrase, conflits regroupés par libellé, détail par liste
   (« 72 heures générées (Liste principale 24 · Écran pub H15 24 · Écran pub H45 24) »).

Une journée vide du LOG propose « Générer la journée ».

### Longues générations (serveur 1.27)

Trois semaines de toutes les listes, c'est plusieurs minutes sur une grande médiathèque. Le serveur génère **en tâche de fond** et le poste suit :

- la barre avance **heure par heure** : « Liste principale (3/3) : 412 heures sur 1545 · jeu. 19/11 14:00 » ;
- la fenêtre peut se **fermer** : la génération continue, le LOG le dit et se relit à la fin ; **rouvrir Régénérer…** la retrouve (même
  après avoir fermé le poste ou perdu le réseau), sinon rappelle la dernière génération ;
- une plage d'heures sur plusieurs jours (« de 06:00 à 10:00 pendant 7 jours ») est **une seule génération** ; **62 jours au plus** par
  génération (au-delà, l'aperçu et le bouton restent grisés) ;
- une **seconde génération** est refusée tout de suite, avec qui l'a lancée et où elle en est ; si c'est celle d'un autre poste, le
  poste la suit jusqu'au bout puis dit que **votre génération n'a pas été lancée** et recalcule l'aperçu : relancez-la si besoin ;
- le poste n'écrit **« Génération refusée »** que si le serveur a refusé (rien n'a été lancé). S'il ne sait pas ce qui s'est passé (pas
  de réponse, liaison perdue, serveur redémarré), il l'écrit en orange (« il continue peut-être la génération… ») et relit les heures :
  **vérifiez avant de relancer**.

Avec un serveur plus ancien (1.26), la génération reste d'un seul tenant, sans avancement mesuré, mais le poste attend jusqu'à 30 minutes
au lieu de 15 secondes et ne dit jamais « refusée » quand la réponse ne vient pas.

## La génération automatique

| Réglage | Défaut | Commande |
|---|---|---|
| Activée | oui | `station set RADIO --auto-generate on` (ou `off`) |
| Heure | 03:30 (heure de la station) | `--auto-generate-at 03:30` |
| Horizon | 14 jours | `--auto-generate-days 14` |
| Alerte | sous 7 jours planifiés | `--auto-generate-alert 7` |

- Chaque nuit : toutes les listes, de l'heure suivante à la fin de J+14, **sans toucher aux heures existantes**.
- Au démarrage du serveur : rattrapage immédiat si l'horizon est sous 14 jours.
- **Incident au poste** si l'horizon passe sous 7 jours (une fois par jour) ou si une génération échoue (nouvel essai toutes les 15 min,
  8 au plus par jour). L'horizon compte jusqu'au premier trou : un trou au milieu compte.
- Réglages lus à chaque tour (pas de redémarrage) ; `default` rend la valeur par défaut ; `run --no-autogenerate` pour un lancement.

## En ligne de commande

```bash
radio-server program preview RADIO 2026-10-05 24                      # aperçu
radio-server program generate RADIO 2026-10-05 24 --keep-manual        # toutes les listes, garde les heures retouchées
radio-server program generate RADIO 2026-10-05 24 --keep               # garde toutes les heures existantes
radio-server program generate RADIO 2026-10-05 24 --list PUB15         # un seul écran
radio-server program generate RADIO 2026-10-05 24 --list MAIN          # la principale seule
radio-server program log RADIO 2026-10-05 18                           # lire une heure
radio-server program log RADIO 2026-10-05 18 --list PUB15
radio-server station show RADIO                                        # relire les réglages
docker compose logs radio-server | grep -E "Génération automatique|À CORRIGER|Incident programmation"
```

Nombre d'heures : jours × 24, plus 1 la nuit du passage à l'heure d'hiver. La sélection musicale des heures régénérées change (nouveau
tirage) : les heures préparées à la main sont à retoucher, puis seront gardées par `--keep-manual`.

## Mesure

20 300 titres, 24 heures générées et persistées en **1,2 s** sur SQLite (objectif : moins de 10 s), avant le calcul du temps d'antenne
effectif ; environ 10 s ensuite avec la recherche de la fenêtre −5 / +10 s.

Décisions : [ADR-0011](../../adr/0011-programmation-musicale.fr.md) (compléments « heure complète »), [ADR-0020](../../adr/0020-grille-rotations-listes.fr.md).
