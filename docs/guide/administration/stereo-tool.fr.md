# Stereo Tool

[English](stereo-tool.md) · **Français**

Le traitement de son est intégré au serveur ([ADR-0041](../../adr/0041-stereo-tool-integre.fr.md)) : `stereo_tool_cmd` tourne sous sa supervision, chaque sortie de diffusion prend le signal « traité » ou « brut », et le serveur **repasse seul au brut** si Stereo Tool s'arrête ou se bloque. 

`stereo_tool_cmd` est un **logiciel propriétaire de Thimeo, jamais livré avec Radio Playout** : l'exploitant fournit le binaire et achète sa licence.

## Activer

- **Binaire** : dans l'image (`--build-arg STEREOTOOL_CMD_URL=…` et `STEREOTOOL_CMD_SHA256`, ou `deploy/docker/Dockerfile.stereotool` depuis un fichier local ; une telle image ne se publie que dans un registre privé), ou monté par un volume (chart : `stereoTool.binary`).
- **Activation** : `RADIO_STEREOTOOL_CMD`, posée par le chart avec `stereoTool.enabled: true`.
- **Licence et preset** (`.sts`) : envoyés depuis l'administration web, écran Stereo Tool, ou `radio-server stereotool licence` / `sts`. Ils vivent sur le volume de données, sous `stereotool/`. La licence est en écriture seule.
- **Port de l'interface** : `stereoTool.uiPort` (8091) doit valoir le réglage en base : `radio-server stereotool enable RADIO --port 8091`.
- **Ressources** : Stereo Tool consomme à lui seul environ deux cœurs. Compter 3 à 4 cœurs réservés.

## Exploiter

Depuis l'administration web, écran Stereo Tool : état du traitement, activation, bypass (son brut à l'antenne, Stereo Tool continue de tourner), licence, preset, presets précédents, **Ouvrir l'interface** dans un nouvel onglet.

L'interface web de Stereo Tool n'a pas de mot de passe : elle n'est jamais publiée telle quelle. Elle passe par le mandataire authentifié de l'API, et la NetworkPolicy du chart la ferme au reste du cluster.

Une sortie en « traité » continue pendant une panne de Stereo Tool, avec le signal brut. L'alerte « Stereo Tool hors traitement » le signale.
