# ADR-0018 — Configuration du poste v2 : un périphérique par bus, fenêtre Paramètres, raccourcis remappables

[English](0018-configuration-poste-v2.md) · **Français**

> [!NOTE]
> Décision écrite pour le premier poste studio, remplacé depuis par le poste Avalonia (`src/Client/Radio.Client.Desktop`). Les choix d'ergonomie valent toujours ;
> les fichiers, contrôles et classes cités ici peuvent avoir changé de nom ou disparu.

**Statut** : accepté (2026-09-21)

**Décisions** :
- **Fichier `client.json` versionné** (`configVersion: 2`) et migré à la lecture : l'ancien périphérique unique (v1) devient celui du
  PFL et du cartwall, l'antenne reste sur le périphérique par défaut. Les champs v1 ne sont jamais réécrits. Tout ce qui est
  éditable dans la fenêtre Paramètres a une **règle de validation** en français (`ClientConfig.Validate`) ; rien n'est écrit tant
  qu'une règle échoue.
- **Un périphérique par bus** (ANTENNE, PFL / casque, CARTWALL) avec API (WASAPI partagé, exclusif, ASIO) et latence, plus le micro.
  Un pilote ASIO impose son API. La fréquence du moteur reste fixée au lancement (celle de l'antenne, sinon du PFL) : la reconfiguration
  à chaud ferme et rouvre la sortie du bus (`AudioEngine.CloseOutput` ajouté) ; si le nouveau périphérique refuse (fréquence
  différente, exclusif occupé), l'ancienne sortie est rouverte et le réglage est annoncé « au prochain lancement ». **La sortie antenne
  ne change jamais pendant que le poste tient l'antenne** (refus explicite, section verrouillée).
- **Bouton TESTER par bus** : un bip de 0,6 s (WAV généré, 1 kHz, −6 dB) joué sur le bus avec les réglages affichés, jamais à l'antenne
  quand elle est tenue. C'est le seul moyen honnête de vérifier un câblage sans deviner.
- **Raccourcis remappables** par un catalogue (`ShortcutCatalog` : clé stable, libellé, geste par défaut) ; les surcharges seules sont
  écrites dans le fichier ; gestes vérifiés par le lecteur de raccourcis, doublons refusés ; export / import JSON pour dupliquer un poste. Les
  touches de cartwall (F1–F12, Maj+F1–F12) restent fixes : elles sont écrites sur les cellules.
- **Voice tracking** : gate, compresseur, limiteur et coupe-bas exposés (sous-ensemble de `VoiceProcessorSettings`), pris en compte à la
  prochaine prise (la chaîne d'enregistrement est recréée), dossier des prises configurable.
- **Fenêtre** accessible avant la connexion (bouton PARAMÈTRES de l'écran de connexion) et depuis l'antenne (Ctrl+, ; `--settings` au
  lancement pour les captures) ; ENREGISTRER = valider, appliquer, écrire, fermer ; APPLIQUER garde la fenêtre ouverte.

**Alternatives écartées** : redémarrage obligatoire pour tout changement audio (inacceptable en régie pour le casque ou le cartwall) ;
recréation complète du moteur à chaud (couperait l'antenne en studio local et perdrait les players préchargés) ; raccourcis en
`KeyBinding` XAML seulement (impossibles à changer sans recompiler) ; onglets par défaut (hors thème).
