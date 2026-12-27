# La console DHD RM2200D

[English](console-dhd.md) · **Français**

Le poste écoute la console de studio DHD RM2200D sur le réseau et réagit à ce qu'elle envoie : un fader qui s'ouvre lance un deck, un
fader qui se ferme l'arrête, une touche déclenche un cart ou une action du serveur. Comme dans mAirList, la liaison est à sens unique :
rien n'est renvoyé vers la console.

## Connecter la console

1. Trouver l'adresse IP : dans `RM2200D.exe` (poste de configuration DHD), la connexion TCP au châssis l'affiche. Le port est **2200**
   (ne pas le changer). **Rechercher sur le réseau** écoute aussi les annonces UDP 2201 et propose les adresses vues.
2. **Paramètres › Console de studio** : pilote « DHD RM2200D », adresse IP, port 2200, découpage **« DHD (FD + longueur, recommandé) »**.
3. **Connecter** : la ligne de liaison écrit « Connectée depuis … », le nombre de trames et la dernière trame décrite (« Fader 2 : à
   l'antenne (ON, ouvert) »).
4. **Enregistrer**. Le poste se reconnecte tout seul au lancement (essais de 1 s à 30 s si la console est éteinte) ; la puce **CONSOLE** de
   la bande d'état passe en ambre quand la liaison est perdue.

Si le poste n'obtient pas de connexion, fermer `RM2200D.exe` pendant l'essai : le châssis pourrait ne servir qu'un client TCP à la fois.

## Régler les faders

La section affiche **les règles d'abord** ; « Réglages et diagnostic ▸ » déplie pilote, adresse, découpage, recherche, capture et
moniteur.

1. **Ajouter une règle** : « Fader 1 ouvert », déclencheur **Fader à l'antenne (ouvert et ON)**, action **Deck A : PLAY**, mode **Suivi**
   (STOP à la fermeture).
2. Pas sûr du numéro ? **Écouter** à côté du numéro de fader, puis ouvrir ou fermer le fader voulu (ou appuyer sur sa touche ON) : « Fader
   5 détecté (à l'antenne) » et le numéro se remplit (20 s au plus).
3. **Tester** exécute la règle comme si la console venait de l'envoyer.
4. Recommencer pour le fader 2 (Deck B), puis **Enregistrer**. **Dupliquer pour les faders 3–16** ajoute une règle désactivée par fader.

| Déclencheur | Quand |
|---|---|
| **Fader à l'antenne** (défaut) | le fader s'ouvre avec sa voie ON / se ferme ou la voie passe OFF |
| **Touche ON du fader** | la voie passe ON / OFF, fader ouvert ou non |
| **Touche** | n'importe quelle touche, par son identifiant (**Écouter la touche** le remplit) |
| **Trame apprise** (ancien) | apprentissage par l'exemple, pour les touches non identifiées |

| Action | Effet |
|---|---|
| Deck A / B : PLAY | Suivi (STOP ou FADE à la fermeture) ou Impulsion |
| Deck A / B : PFL | pré-écoute |
| Case du cartwall | Impulsion = un appui, Suivi = démarre / arrête |
| PLAY NEXT, FADE, STOP | transport de l'antenne |
| Mode AUTO / ASSIST / LIVE | changement de mode |
| Déclencheur serveur | une liste d'actions du serveur, branchée par `binding add RADIO Rest <clé> --actions "…"` |

Les règles ne s'exécutent que quand une antenne est ouverte sur le poste, avec les mêmes gardes que l'écran (poste qui tient l'antenne,
exclusivité A / B). **En AUTO, les règles de transport sont ignorées** (et journalisées) ; PFL, cartwall, modes et déclencheurs serveur
restent actifs. Un fader trouvé fermé à la connexion produit un STOP inoffensif.  Chaque exécution est écrite dans `ui-errors.log`.

## Diagnostic

- **Moniteur en clair** : la dernière trame décrite, les mesureurs (valeurs brutes, quatre fois par seconde), les douze derniers
  événements (« 16:34:16.770 Fader 2 : à l'antenne (ON, ouvert) »).
- **Capturer les trames dans un fichier** : `%LocalAppData%\RadioPlayout\console\capture-<date>.log`, créé dès la case cochée ;
  **Copier les dernières trames** met les 300 derniers événements décodés dans le presse-papiers.

## Côté serveur

`radio-server run RADIO --console dhd:<ip-console>` écoute la même console et lève des déclencheurs `Gpio` typés :
`dhd:fader:<n>:open|close` (à l'antenne), `dhd:fader:<n>:on|off` (voie ON), `dhd:key:<id>:down|up`, `dhd:onkey:<n>:down|up`, plus
`dhd:frame:<hex>` pour chaque trame brute. `--console-mapping console.json` (exporté depuis Paramètres › Console de studio) ajoute
`dhd:<règle>:up|down`. Exemple : `binding add RADIO Gpio dhd:fader:3:open --actions "…"`.

## Ce qui reste inconnu

Le sens du message C8 (affiché à titre d'information), l'échelle des mesureurs, les touches des tranches autres que ON et celles de la
section centrale (à écouter par identifiant), et aucun retour du poste vers la console (LED, CUE).

Décision et format du protocole : [ADR-0038](../../adr/0038-integration-console-dhd-rm2200d.fr.md).
