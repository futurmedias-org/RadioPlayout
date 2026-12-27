# Paramètres du poste

[English](parametres.md) · **Français**

Les Paramètres (Ctrl+,) règlent **ce poste** : tout est enregistré sur l'ordinateur, rien ne change pour les autres. Un seul **Enregistrer** (Ctrl+S) vaut pour toutes les
pages ; un point signale ce qui attend. Les réglages de la station (sorties de diffusion, Stereo Tool, comptes) sont dans l'administration web du serveur, qui s'ouvre
depuis **Administration du serveur…**.

## Les pages

| Page | Réglages |
|---|---|
| **Connexion au serveur** | Adresse, nom de ce poste (sous lequel il s'annonce au journal et à l'antenne), mode proposé à la connexion, empreinte du certificat et **Oublier l'empreinte**. **Ordre des stations** du compte sur ce poste : voir [Changer de station](ecran-antenne.fr.md#changer-de-station). |
| **Mises à jour** | Version du poste, adresse des mises à jour (vide = celle du serveur), « Vérifier maintenant ». |
| **Sorties audio** | Un périphérique, un pilote et une latence par sortie : antenne, pré-écoute (PFL), cartoucheur. **Tester** envoie un bip sur la sortie choisie. |
| **Micro et voice tracking** | Entrée et canal du micro, niveau à l'antenne, traitement de la voix (coupe-bas, gate, compresseur, limiteur), dossier des prises. |
| **Raccourcis** | Une ligne par commande de l'antenne, touche capturée à l'appui, conflits signalés, « Tout remettre par défaut » ; import et export pour équiper un autre poste. Voir [Raccourcis clavier](raccourcis.fr.md). |
| **Console de studio** | La console DHD RM2200D et ses règles. Voir [La console DHD](console-dhd.fr.md). |
| **Apparence et accessibilité** | Thème sur mesure, animations réduites, lisibilité. |
| **Fichiers et diagnostic** | Cache local, correspondance de chemins si la médiathèque est aussi montée sur ce poste, journal, dossier du poste. |

## Un thème sur mesure

Dans **Apparence et accessibilité**, décrire les couleurs voulues, par exemple « bleu nuit avec des accents orange ». Le poste compose la palette lui-même, sans serveur, et
l'applique en aperçu à tout l'écran ; **Garder** l'enregistre sous un nom, **Annuler** revient à l'état d'avant.

- Il comprend les couleurs nommées : bleu, nuit, marine, cyan, turquoise, émeraude, sapin, vert, jaune, doré, orange, rouge, bordeaux, rose, mauve, violet, gris, noir. La
  première donne les fonds, celle qui suit « accent » donne l'accent.
- Le poste reste sombre et lisible : une palette qui manque de contraste est corrigée, et le rouge reste réservé à ON AIR et aux erreurs.
- Le thème d'origine revient d'un bouton, par la palette de commandes (Ctrl+K), ou en lançant le poste avec `--theme-origine`.

## Appliquer un réglage audio

- Les sorties de pré-écoute et de cartoucheur changent **à chaud** (la sortie est fermée puis rouverte).
- **La sortie antenne ne change jamais pendant que le poste tient l'antenne.**
- Ce qui ne peut pas s'appliquer à chaud est annoncé « au prochain lancement ».

## Où sont les réglages

Dans `%LocalAppData%\RadioPlayout\` sous Windows, `~/.local/share/RadioPlayout` sous macOS, ou le dossier donné par `--settings-dir` ou `RADIO_SETTINGS_DIR`. L'installateur et
les mises à jour n'y touchent jamais.

Décisions : [ADR-0018](../../adr/0018-configuration-poste-v2.fr.md), [ADR-0045](../../adr/0045-audio-natif-miniaudio.fr.md),
[ADR-0050](../../adr/0050-theme-sur-mesure.fr.md).
