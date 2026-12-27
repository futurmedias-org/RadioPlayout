# Ajouter et supprimer des fichiers

[English](ajout-suppression.md) · **Français**

On ajoute des fichiers au serveur depuis son poste : la fiche est complète tout de suite (analyse, marqueurs, forme
d'onde), les doublons sont détectés. Supprimer retire la fiche et son fichier du serveur, en une fois et pour de bon : il n'y a pas de
corbeille.

## Ajouter

Depuis la médiathèque (droit `mediatheque.ajouter`) :

- **Ajouter des fichiers…** (Ctrl+Maj+A) ;
- **Ajouter un dossier…** (récursif, fichiers audio seulement) ;
- **glisser-déposer depuis l'Explorateur** sur la liste (dans la catégorie sélectionnée) ou sur une catégorie de l'arbre.

La **bande IMPORTS** sous les résultats suit chaque fichier, deux transferts à la fois :

| État | Sens |
|---|---|
| EN ATTENTE | dans la file |
| ENVOI 43 % | transfert en cours |
| ANALYSE | sonie, marqueurs automatiques, forme d'onde sur le serveur |
| AJOUTÉ | la fiche existe ; la ligne entre dans la liste à sa place et devient courante |
| DOUBLON | contenu déjà présent dans la station : la fiche existante revient |
| ANNULÉ / ERREUR | avec le message du serveur |

Boutons : Annuler (par ligne), Tout annuler, Effacer les terminés. La case **« Garder les tags du fichier »** reprend titre et artiste des
tags ; décochée, ce sont le titre et l'artiste saisis sur le poste. Le commentaire de la fiche garde « Ajouté depuis le poste par *compte*
le *date* ».

### Ce que fait le serveur

- **Rangement** : le fichier va dans le dossier où sa catégorie (ou sa catégorie parente) a déjà ses fichiers ; à défaut, la racine de
  scan de la catégorie, puis une racine de la même famille (musique, habillage…), puis la première racine active. Nom assaini, collisions
  suffixées « (2) », « (3) ».
- **Formats** : ceux du scan (`.mp3 .flac .wav .ogg .oga .opus .m4a .aac .mp4 .wma .aiff .aif`), jusqu'à 4 Gio.
- **Rien ne reste sur disque** si l'envoi est interrompu ou si la taille reçue diffère.
- **Doublon de contenu** (même empreinte que le scan) : la copie est supprimée, la fiche existante revient avec « fichier identique déjà
  présent : *titre* ». Un contenu dont la fiche était « fichier manquant » est **relié** à cette fiche (historique, marqueurs manuels et
  passages conservés).

> [!WARNING]
> **Côté serveur**, le service doit pouvoir écrire dans les racines de scan (UID et GID 999 dans l'image). Par exemple :
> `chown -R 999:999 /srv/audio/radio && find /srv/audio/radio -type d -exec chmod 2775 {} +`. Un refus de droits répond par un message
> clair (409). En Docker Compose, monter la médiathèque en écriture pour les stations qui reçoivent des fichiers.

## Supprimer

- **Supprimer…** : Suppr, clic droit ou le bouton de la colonne de droite dans la médiathèque, ou « Supprimer… » (bouton rouge) dans la
  fiche ; une sélection de plusieurs lignes se supprime en un seul geste.
- Le serveur dit d'abord ce qui va se passer, sans rien écrire ; le poste pose sa question en rouge : « Supprimer « Artiste — Titre » ? »,
  la fiche et son fichier audio disparaissent, rien ne pourra être annulé, l'historique de diffusion et les relevés gardent le titre et
  l'artiste, combien de lignes des heures à venir changeront. « Supprimer définitivement » ou « Annuler ». Ctrl+Z ne défait rien.
- **Refusé, avec la raison** (rien n'est supprimé pour cet élément) : à l'antenne, chargé dans un deck ou à venir dans la playlist,
  élément fixe d'une horloge, spot d'une campagne (supprimez d'abord la campagne), sur le cartwall, inséré par un événement, ou fichier
  que le serveur n'a pas le droit d'effacer.
- **Heures à venir** : une ligne tirée par l'horloge est remplacée par un nouveau tirage, une ligne ajoutée à la main est retirée ; les
  heures déjà chargées et passées ne changent pas.
- Le fichier reste quand une autre station le lit, ou quand il est hors des dossiers de la médiathèque ; un fichier déjà absent n'empêche
  rien (c'est ainsi qu'on fait le ménage dans « Fichier manquant »).
- En ligne de commande : `radio-server media delete RADIO 512` (aperçu), puis `radio-server media delete RADIO 512 --confirm`.

## Les fiches hors diffusion

Une fiche peut être **hors diffusion** : jamais tirée ni diffusée, mais gardée. C'est le cas d'éléments repris de mAirList qui ne se convertissent pas, et de ceux
qu'un poste plus ancien a mis de côté. Le filtre rapide **Hors diffusion** les montre, seulement s'il en
reste : lignes grisées, **Remettre en diffusion**, ou **Supprimer…** pour de bon. En ligne de commande : `radio-server media restore RADIO 512`.

Face à un serveur plus ancien, qui ne sait pas supprimer, le poste propose « Mettre hors diffusion… » : la fiche sort de l'antenne, son
fichier est gardé, et la question le dit.

Tout est grisé, avec la raison en infobulle, sans le droit « Supprimer des sons » ou en démonstration.

Décision : [ADR-0035](../../adr/0035-mediatheque-ajout-depuis-le-poste.fr.md).
