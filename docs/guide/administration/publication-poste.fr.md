# Proposer une version du poste

[English](publication-poste.md) · **Français**

Chaque serveur d'antenne propose à ses postes la version qui va avec lui. Les postes la téléchargent depuis lui, en silence, et l'appliquent à leur sortie.

## Suivre les versions du projet

Chaque version publiée sur GitHub porte ces paquets. Pour que le serveur les reprenne de lui-même :

```bash
RADIO_UPDATES_SOURCE=https://github.com/futurmedias-org/RadioPlayout/releases/latest/download
```

La suite de cette page sert à qui fabrique ses propres paquets, pour les signer ou les modifier.

## Fabriquer les paquets

Les scripts de `tools/` publient le poste puis l'empaquettent avec [Velopack](https://velopack.io) :

```bash
sh tools/ffmpeg/fetch-windows.sh   # FFmpeg LGPL pour Windows
sh tools/package-windows.sh        # publication Windows x64, depuis Linux ou macOS
sh tools/package-macos.sh          # application macOS Apple Silicon, sur un Mac
sh tools/pack-installer.sh windows <dossier publié> <dossier de sortie>
```

L'en-tête de chaque script donne ses arguments et ses variables. Le résultat : un installateur, un paquet complet, les manifestes du canal (`win` ou `osx`) et
`poste.<canal>.json`, qui porte la version, le contrat d'API du poste et la somme SHA-256 de chaque fichier. La version ne doit jamais redescendre : c'est elle que
compare la mise à jour automatique.

## Côté serveur

- **Source** : `RADIO_UPDATES_SOURCE` (chart : `updates.source.url`) désigne le dossier web où ces fichiers sont publiés. Le serveur le lit peu après le démarrage,
  puis à intervalle régulier.
- **Une version ne passe que si elle va avec ce serveur** : même majeur du contrat d'API, mineur pas plus récent que le sien. Un poste n'arrive donc jamais avant son
  serveur, et mettre à jour un serveur amène le poste qui l'attendait.
- **Page Postes** de l'administration web : version servie par système, lien de l'installateur, état de la source, « Vérifier maintenant ». **Télécharger le poste** :
  l'installateur, pour tout compte connecté.
- **Sans source** : `RADIO_UPDATES_ROOT` (défaut `/var/lib/radio-server/updates`, sur le volume de données) se remplit à la main. Il est servi tel quel sous
  `/updates/`, sans jeton.
- **Contrôle** : `curl -kI https://<serveur>/updates/releases.win.json` répond 200.

Tout échec s'arrête au journal et à la page Postes : le flux reste tel quel, l'antenne n'est jamais touchée.

## Ce que voit le poste

Vérification au lancement, à la connexion, puis toutes les 6 heures ; téléchargement silencieux ; « Redémarrer pour mettre à jour » sur l'écran de connexion, ou
application à la fermeture ; **jamais de redémarrage pendant l'antenne**. Un serveur qui refuse un poste trop ancien rend la mise à jour obligatoire. Voir
[Installer le poste](../antenne/installation-poste.fr.md).

## Signature

- **macOS** : `tools/pack-installer.sh` signe et fait notariser l'application quand les identités Developer ID sont fournies par variables. Sinon la signature est
  ad hoc, et Gatekeeper bloque le premier lancement (Réglages Système › Confidentialité et sécurité › « Ouvrir quand même »).
- **Windows** : sans certificat de signature de code, SmartScreen avertit une fois au premier `Setup.exe`. Les mises à jour suivantes ne redemandent rien.

Décisions : [ADR-0037](../../adr/0037-installateur-windows-velopack.fr.md), [ADR-0039](../../adr/0039-tls-api.fr.md),
[ADR-0055](../../adr/0055-le-serveur-reprend-les-versions-du-poste.fr.md).
