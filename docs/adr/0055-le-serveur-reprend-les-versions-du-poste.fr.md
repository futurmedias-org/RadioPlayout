# ADR-0055 — Le serveur reprend lui-même les versions du poste, si elles vont avec lui

[English](0055-le-serveur-reprend-les-versions-du-poste.md) · **Français**

**Date** : 2026-11-06 · **Statut** : accepté · **Origine** : « passer à l'installateur pour les applications, et le serveur effectue la mise à jour du client si besoin ». Le poste s'installe et se met à jour avec Velopack depuis le
flux de son serveur (ADR-0037), mais rien ne remplissait ce flux : sous Kubernetes il restait vide, et le dépôt à la main (`scp`) ne s'y prête pas.

## Contexte
- Le serveur sert déjà `RADIO_UPDATES_ROOT` sous `/updates/`, sans jeton, sur le volume de données. Les postes n'ont besoin de parler qu'à leur serveur.
- Le poste et le serveur se publient à des rythmes différents : une version du poste peut attendre une nouveauté du serveur qui n'est pas encore déployée.
- Le produit est loué à plusieurs radios : aucune adresse propre à un déploiement dans le code, le chart ou la documentation.
- Rien de tout cela ne doit pouvoir gêner l'antenne, ni un démarrage.

## Décisions

### Le serveur va chercher, la CI ne pousse pas
`RADIO_UPDATES_SOURCE` donne un dossier HTTP où la CI publie `poste.<canal>.json` et ses fichiers. Le serveur le lit peu après le démarrage puis toutes les 15 min (`RADIO_UPDATES_SOURCE_MINUTES`), canaux `win` et `osx`.
**Écarté** : donner à la CI un accès à chaque serveur. Il faudrait autant de secrets que de radios, et une CI capable d'écrire sur un serveur d'antenne. **Écarté aussi** : embarquer le poste dans l'image du serveur, 200 Mo de plus à chaque image, et chaque
nouvelle version du poste imposerait de redémarrer l'antenne.

### Une version ne passe que si elle va avec ce serveur
`poste.<canal>.json` porte le contrat d'API avec lequel le poste a été construit. Même majeur (sinon ce serveur refuserait le poste), mineur pas plus récent que le sien (sinon le poste chercherait des fonctions absentes). Sinon la version reste de côté et
l'administration dit pourquoi. **Conséquence voulue : un poste n'arrive jamais avant son serveur, et déployer un serveur amène le poste qui l'attendait**, à la reprise suivante. C'est ce qui décide « si besoin » : personne n'a à accorder les deux versions à la main.

Jamais de retour en arrière : une version plus ancienne que celle servie est ignorée. Une mauvaise version se corrige par une version suivante, puisque le correctif du numéro est le numéro de construction de la CI.

### Rien n'est visible tant que tout n'est pas vérifié
Téléchargement dans `.incoming/<canal>/` (un dossier à point, que le serveur de fichiers ne sert pas), taille et SHA-256 contrôlées, puis mise en place du plus inerte au plus visible : paquets, manifestes de Velopack, `poste.<canal>.json` en dernier. Un poste qui lit le
flux pendant la copie voit l'ancienne version ou la nouvelle, jamais un paquet absent. Les fichiers de la version d'avant restent jusqu'à la suivante, pour un poste qui venait de lire l'ancien manifeste. Il faut garder 2 Go libres en plus du téléchargement : les piges passent avant.

### Tout échec s'arrête au journal
Source injoignable, empreinte fausse, disque plein : avertissement une seule fois par cause, le flux reste tel quel, la page Postes le montre. Une adresse invalide est ignorée au démarrage, comme les autres réglages de supervision.
Le manifeste de la source est traité comme une entrée non fiable : un nom de fichier finit dans un chemin, donc une liste blanche de caractères, ni `..`, ni dossier, ni nom réservé. Des identifiants dans l'adresse sont refusés, ils finiraient au journal : ils ont leurs variables, qui viennent d'un Secret.

### Une page Télécharger, pour le premier poste
`/admin/telecharger`, ouverte à tout compte connecté : installateur de chaque système, étapes, adresse du serveur à saisir. Un animateur s'y connecte pour installer son poste, sans rien voir d'autre. Page en lecture seule, sans action.

### Une page Postes, pour l'administrateur
`/admin/postes` (administrateur de tout le serveur) : version servie par système, lien de l'installateur, état de la source, bouton « Vérifier maintenant ». L'installateur ne sert qu'à la première installation : `/updates/` est public, pour que `Setup.exe` et `Update.exe` y accèdent sans jeton (ADR-0037).

## Ce qu'on n'a pas fait
- **Signature des versions par la CI** : le serveur fait confiance au TLS de la source et à son compte de lecture, le poste à l'empreinte de son serveur. Quiconque peut écrire sur la source peut faire exécuter un programme par tous les postes des serveurs qui la suivent. Le compte d'envoi est le seul à pouvoir y
  écrire ; une signature (clé privée dans la CI, clé publique dans le serveur) fermerait ce risque à la prochaine étape, en même temps que la signature de code.
- **Choisir à la main quelle version publier** : le contrat suffit pour la compatibilité. Une radio qui veut figer ses postes retire `RADIO_UPDATES_SOURCE` : le flux reste sur la dernière version reprise.
- **Mise à jour immédiate des postes** : la relecture du flux reste au lancement, à la connexion et toutes les six heures. Rien ne presse : un poste ne s'applique de toute façon la mise à jour qu'à sa sortie.

## Conséquences
- Une reprise, c'est au plus 106 Mo pour Windows et l'équivalent pour macOS sur le volume de données, deux générations gardées, quelques minutes de téléchargement en tâche de fond.
- Un serveur sans source se comporte comme avant : le dossier se remplit à la main, la page Postes le montre.
