# Les séquences musicales

[English](sequences.md) · **Français**

Une séquence musicale donne, pour chaque bloc d'une heure, l'ordre des catégories à tirer en boucle : c'est la couleur de l'heure. Elle est
séparée de l'horloge, comme les modèles musicaux de mAirList : la même structure peut prendre une couleur « journée », « nuit » ou
« électro » selon l'heure.

## Le principe du bloc

- Un créneau d'horloge **Bloc de séquence** ou **Remplissage** porte un **numéro de bloc** (1 par défaut).
- À la génération, il boucle sur **les catégories de ce bloc dans la séquence affectée à l'heure** par la grille.
- Si la séquence n'a pas ce bloc, toutes ses catégories servent (repli explicite, jamais une heure vide).
- Sans séquence du tout : conflit « Aucune séquence musicale », le créneau reste vide. Il n'y a jamais de source implicite.
- Une séquence propre à un créneau l'emporte sur celle de la grille (horloge spéciale d'émission thématique).

Quelques structures suffisent souvent pour toute la semaine, et une vingtaine de séquences (journée, nuit, électro du week-end…) changent la musique
sans toucher à la structure. Exemple, la séquence « JOURNEE », bloc 1 : Superhit, jingle court, Hit, jingle court, Nouveauté, jingle long,
Recurrent, jingle court, Gold.

## L'onglet SÉQUENCES

- La liste des séquences, puis **une colonne étroite par bloc**, les catégories empilées (pastille de couleur, code, nom), et à droite le
  volet **CATÉGORIES**.
- Réordonner : glisser une catégorie par sa poignée ⋮⋮ à une autre place du bloc ou dans un autre bloc, Ctrl+↑ / Ctrl+↓ ; retirer : Suppr ou ×.

### Ajouter une catégorie à un bloc

Les catégories sont rangées **comme dans la médiathèque** : chaque catégorie sous sa catégorie parente (« Genres › Électro › Club »), dans
le même ordre, les dossiers repliés. Une station importée de mAirList, avec plus de cent catégories, se lit ainsi dossier par dossier au lieu
d'une longue liste.

- **Glisser-déposer** : prenez une catégorie dans le volet **CATÉGORIES** et déposez-la dans un bloc. Un **trait** montre la place exacte où
  elle tombera (entre deux catégories, en tête, en fin de bloc) et le bloc visé est souligné. Déposée sur **Ajouter un bloc**, elle ouvre un
  nouveau bloc qui commence par elle. Échap pendant le glisser l'annule.
- **Ajouter une catégorie…**, sous chaque bloc, ouvre la **fenêtre d'ajout** : le même arbre, avec une recherche. Elle dit où la catégorie ira
  (« En fin de bloc, en 5e position. »).
- **Musique / Toutes** : par défaut seules les catégories de musique s'affichent ; **Toutes** ajoute jingles, pubs, bruitages et les autres
  natures, chacune avec sa pastille (JIN, PUB…). Une recherche qui ne trouve rien en musique le dit : « Rien en musique pour « impact » :
  1 catégorie dans les autres natures (« Toutes ») ».
- **La recherche** porte sur le nom, le chemin et le code : « electro club » trouve Genres › Électro › Club. Elle déplie les dossiers qui
  contiennent un résultat, et les dossiers parents restent affichés, atténués, pour situer chaque résultat.
- **Entrée ou double-clic** prend la catégorie. Dans le volet, elle s'ajoute après la catégorie choisie dans un bloc (à défaut en fin du dernier
  bloc). La catégorie ajoutée est choisie aussitôt : Ctrl+↑ / Ctrl+↓ et Suppr agissent sur elle.

### Tout au clavier

| Touche | Action |
|---|---|
| Inser | Fenêtre d'ajout, pour placer une catégorie juste après celle choisie (sans catégorie choisie : en fin du premier bloc) |
| ↓ dans la recherche | Descendre sur le résultat actif (le premier trouvé), puis ↑ ↓ pour parcourir |
| → · ← | Déplier le dossier actif (ou passer à son premier enfant) · le replier (ou remonter au parent) |
| Entrée | Prendre la catégorie active (repérée par un filet à gauche) |
| Échap | Effacer la recherche, puis fermer la fenêtre sans rien ajouter |
| Ctrl+↑ · Ctrl+↓ · Suppr | Monter, descendre, retirer la catégorie choisie dans son bloc |
| Ctrl+S | Enregistrer la séquence |

Dans le volet et dans la fenêtre d'ajout, Suppr et Inser ne touchent pas aux blocs : l'arbre garde ses touches.

Le même arbre sert, dans l'onglet HORLOGES, à choisir la catégorie d'un **titre tiré** ou d'un **remplissage**, et celle d'un cas « Titre
tiré » d'un créneau **Condition** (voir [Les horloges](horloges.fr.md)).

### Le reste de l'onglet
- Contexte : « Utilisée par STD (blocs 1 et 2) · 112 cases de la grille » ; « aucune horloge ne joue ce bloc » en ambre sous un bloc
  orphelin.
- Nouvelle, Dupliquer, Supprimer…, Enregistrer (Ctrl+S).

La grille affecte horloge **et** séquence par case ; **Séquence seule** (clic droit d'une case) ne change que la séquence. L'aperçu de
Régénérer et l'heure du LOG indiquent la séquence utilisée.

## Supprimer une séquence

**Supprimer…** retire de la station la séquence affichée, seulement quand **plus rien ne s'en sert**. Tant qu'elle sert, le bouton est grisé
et la raison est écrite sous le titre de la séquence (et en infobulle du bouton), dans les mots du serveur :

| Ce qui la retient | Ce qu'il faut faire d'abord |
|---|---|
| « sert dans les horloges MATIN, STD » : un créneau de ces horloges la nomme | HORLOGES : changer ou retirer ces créneaux |
| « est affectée à 12 case(s) de grille » : toutes listes et toutes rotations comptées | GRILLE : affecter une autre séquence à ces cases, ou « Aucune séquence » (clic droit, **Séquence seule**) |
| « sert dans 2 exception(s) de date » : dates passées comprises | GRILLE, Exceptions de date : les supprimer ou les refaire avec une autre séquence |

Une fois la grille, l'horloge ou l'exception enregistrée, le bouton se dégrise de lui-même.

Ce que **ce poste** a modifié sans l'enregistrer compte aussi : une horloge ouverte dans HORLOGES dont un créneau choisit la séquence, ou des
cases de GRILLE qui la reçoivent, grisent le bouton (« L'horloge STD, non enregistrée, la cite : … »). Enregistrez-les ou annulez-les d'abord.

- La suppression se **confirme en rouge**. La confirmation le rappelle : **les heures déjà générées ne changent pas**, elles gardent leurs
  titres et le nom de la séquence. Seules les générations suivantes ne la connaissent plus.
- Pendant la suppression, l'onglet attend la réponse du serveur : la liste et les champs sont inactifs quelques instants.
- Après la suppression, la liste est relue et la séquence voisine s'affiche. Les listes de choix des onglets HORLOGES et GRILLE sont relues
  aussi ; une horloge en cours de modification garde ses modifications.
- Une séquence supprimée par un autre poste pendant que vous la modifiez : le poste le dit aussitôt. « Dupliquer » la garde comme nouvelle
  séquence avec vos modifications, « Annuler » les abandonne ; « Enregistrer » ne la recrée jamais en silence.
- Une séquence supprimée par un autre poste alors que ce poste la cite encore dans une horloge ou une case non enregistrée s'affiche
  « séquence supprimée » : choisissez-en une autre, le serveur refuserait de l'enregistrer.
- Une séquence **pas encore enregistrée** n'a rien à supprimer : « Annuler » abandonne la saisie. Une séquence **modifiée sans être
  enregistrée** se supprime quand même ; la confirmation dit que ses modifications partent avec elle (comme pour une horloge).
- Si un autre poste a posé la séquence sur la grille entre-temps, le serveur refuse : sa phrase s'affiche telle quelle, rien n'est supprimé
  et le bouton se grise avec cette raison.
- Si le serveur ne répond pas (réseau, délai), le poste ne conclut rien : il relit la liste et dit ce qu'il y voit (« supprimée » si elle
  n'y est plus, « toujours dans la liste » sinon).

> [!NOTE]
> Un serveur plus ancien que le contrat 1.28 ne sait pas supprimer une séquence : le bouton reste grisé et le dit (« Ce serveur est trop
> ancien… »). Créer, dupliquer et enregistrer marchent comme avant.

## En ligne de commande

```bash
radio-server program sequences RADIO
radio-server program sequence set RADIO JOURNEE --name "Journée" --b1 SUPERHIT,HIT,NEW --b2 RECURRENT,GOLD
radio-server program grid RADIO all 6-19 STD --sequence JOURNEE
radio-server program sequence import RADIO sequences.csv    # lignes « CODE;Nom;bloc;CAT1,CAT2,… »
```

La migration mAirList crée directement les séquences depuis les modèles musicaux.

Décision : [ADR-0025](../../adr/0025-sequences-musicales.fr.md).
