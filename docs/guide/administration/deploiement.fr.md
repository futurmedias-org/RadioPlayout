# Déployer une nouvelle version du serveur

[English](deploiement.md) · **Français**

Une nouvelle version du serveur est une nouvelle image du conteneur. Le serveur s'arrête proprement (position du titre notée, verrou rendu), le schéma est migré avant le démarrage suivant, et l'antenne **reprend le titre à sa position** après quelques secondes.

## Numéro de version

- Le serveur, le poste, l'image et le chart partagent la version de `Directory.Build.props`. Un tag `vX.Y.Z` publie l'image `ghcr.io/futurmedias-org/radio-server` et le chart du même numéro.
- Le contrat d'API dit quel poste parle avec quel serveur (voir [Règles communes](../../api.fr.md#règles-communes)). Le serveur reprend lui-même la version du poste qui va avec lui : voir [Proposer une version du poste](publication-poste.fr.md).

## Déployer

1. **Sauvegarder la base.** Les migrations ne se défont pas. Voir [Sauvegardes et retour arrière](sauvegardes.fr.md).
2. **Lire les notes de version**, et éviter les minutes qui précèdent une heure fixe.
3. **Passer à la nouvelle image :**

   ```bash
   # Kubernetes : image.tag dans le fichier de valeurs, toujours entre guillemets (un commit tout en chiffres serait lu comme un nombre)
   helm upgrade radio-server deploy/helm/radio-server -n radio -f ma-radio.yaml

   # Docker Compose
   docker compose pull && docker compose up -d     # ou --build pour une image construite depuis les sources
   ```

> [!NOTE]
> **Quelques secondes hors antenne** : arrêt, tirage de l'image si elle n'est pas en cache, démarrage. Pré-tirer l'image sur le nœud réduit la coupure. Sous Kubernetes, la stratégie `Recreate` arrête l'ancien pod avant de savoir si le nouveau démarre : vérifier que l'image se lance avant
> un upgrade sensible. Avec le flux de secours, les auditeurs n'entendent qu'un silence de moins d'une seconde.

Une modification de la configuration relance aussi le pod. Icecast, MariaDB et le flux de secours ne suivent pas la version du serveur. Ne jamais changer `image.tag` et `secours.image.tag` dans le même `helm upgrade`.

## Après le déploiement

- Le journal (`kubectl -n radio logs -f deploy/radio-server -c radio-server`, ou `docker compose logs -f radio-server`) : pas d'avertissement répété.
- `helm test radio-server -n radio`, ou `/api/health` qui répond `"status":"Ok"`.
- Si la version change la programmation, passer la procédure de régénération décrite dans ses notes : les heures déjà générées ne changent pas d'elles-mêmes.

## Retour arrière

`helm rollback` remet l'image et les valeurs précédentes, mais pas le schéma. Si la nouvelle version a migré la base, restaurer la sauvegarde prise à l'étape 1, serveur arrêté. Sous Compose : l'image précédente, puis la même restauration.


