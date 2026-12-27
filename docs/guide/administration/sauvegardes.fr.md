# Sauvegardes et retour arrière

[English](sauvegardes.md) · **Français**

Le serveur ne livre aucune sauvegarde automatique : c'est à l'exploitation de l'organiser. Cette page dit quoi sauvegarder, comment
restaurer, et comment revenir à l'ancien système le jour de la bascule.

> [!WARNING]
> **Rien n'est livré pour les sauvegardes.** Un dump MariaDB quotidien et une copie du volume de données hors de la machine, avec une
> restauration testée une fois, restent à organiser.

## Quoi sauvegarder

| Donnée | Où | Pourquoi |
|---|---|---|
| La base | MariaDB, base `radio` | médiathèque, marqueurs, programmation, playlist, historique de diffusion, comptes, réglages |
| Voice tracks | `/var/lib/radio-server/voicetracks/` | les prises des animateurs |
| Piges | `/var/lib/radio-server/logger/` | conservation légale (30 jours minimum) |
| Certificat TLS | `/var/lib/radio-server/tls/` | le perdre change l'empreinte : tous les postes refuseraient la connexion |
| Licence et presets Stereo Tool | `/var/lib/radio-server/stereotool/` | la chaîne de traitement |
| Clé de chiffrement | `RADIO_SECRETS_KEY`, ou `secrets.key` dans `RADIO_TLS_DIR` | à garder **à part de la base** : sans elle, tous les comptes relient de nouveau leur téléphone |
| Configuration | le `.env` de Compose, ou les valeurs du chart et leurs Secrets | contient des mots de passe : la protéger |
| Médiathèque | les racines de scan (`/srv/audio/…`) | les fichiers audio eux-mêmes |

## Exemple

```bash
# Kubernetes, base intégrée
kubectl -n radio exec radio-server-mariadb-0 -- sh -c 'mariadb-dump --single-transaction --routines -uroot -p"$MARIADB_ROOT_PASSWORD" radio' > radio-$(date +%F).sql
```

Le volume de données : un instantané CSI, Velero ou restic sous Kubernetes, une copie du volume Docker sous Compose. Prendre un dump avant chaque déploiement qui touche le schéma ou la programmation.

## Restaurer

1. Arrêter le serveur : `kubectl -n radio scale deploy/radio-server --replicas=0`, ou `docker compose stop radio-server`.
2. Recharger le dump dans la base : `mariadb … radio < radio-AAAA-MM-JJ.sql`.
3. Restaurer `tls/` du volume de données (sinon : `radio-server tls renew` et « Oublier l'empreinte » sur chaque poste).
4. Redémarrer : `--replicas=1`, ou `docker compose up -d`. Le schéma est migré au démarrage si l'image est plus récente que le dump.

## Retour arrière le jour de la bascule

1. Rebasculer l'entrée du processeur ou de l'émetteur sur l'ancien système (opération manuelle, moins d'une minute).
2. Arrêter le serveur ; les données restent en place (base, volume de données).
3. Noter l'heure et exporter les journaux **avant toute correction** : `kubectl -n radio logs deploy/radio-server -c radio-server --since=2h > incident.log`, ou `docker compose logs --since 2h radio-server > incident.log`.

Voir aussi [Checklist de mise en antenne](mise-en-antenne.fr.md).
