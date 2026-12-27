# L'éditeur de cue

[English](editeur-cue.md) · **Français**

L'éditeur de cue pose les marqueurs d'un titre comme dans mAirList : on écoute (Espace), on place le curseur, on appuie sur la lettre du
marqueur. Ce qu'on entend dans l'éditeur est exactement ce que jouera l'antenne. Il s'ouvre par Ctrl+E (playlist, médiathèque, fiche).

## Depuis l'Antenne : les repères de la ligne

Ouvert depuis la playlist (Ctrl+E, ou clic droit › **Repères de cette ligne (éditeur de cue)…**), l'éditeur montre les repères **de cette
ligne de la playlist** : ce que l'antenne jouera pour ce passage-là. Un bandeau le rappelle : « Repères de la ligne de 14:32 dans la
playlist : enregistrer change ce que l'antenne jouera pour cette ligne. »

- **Enregistrer** change la ligne seule ; la fiche de l'élément dans la médiathèque ne bouge pas.
- **Enregistrer aussi dans la médiathèque** (case du bandeau, décochée à chaque ouverture) : cochée, la fiche change aussi, et avec elle
  tous les prochains passages de l'élément. La case n'existe que pour une ligne qui vient de la médiathèque.
- Si l'antenne refuse (ligne déjà partie, droit manquant), la raison s'écrit dans l'éditeur, rien n'est écrit dans la médiathèque et les
  repères modifiés restent à l'écran.
- Ouvert depuis la médiathèque ou la fiche, l'éditeur règle toujours la fiche de l'élément, comme avant.

Pour régler l'enchaînement entre deux lignes en voyant les deux formes d'onde, préférez l'[éditeur de mix](editeur-mix.fr.md) (Ctrl+Maj+X).

## La fenêtre, de haut en bas

1. **Titre** « Artiste — Titre », durée effective, « ● non enregistré » s'il y a des changements.
2. **Forme d'onde** pleine largeur (au moins 45 % de la hauteur) : tête de lecture de 2 px avec bulle de temps, drapeaux des marqueurs,
   zones intro / outro / extrait / boucle teintées, hors début / fin éteint. Clic = positionner la tête (en lecture, la pré-écoute y
   saute) ; glisser un drapeau = déplacer le marqueur (il se saisit à 12 px de part et d'autre de son trait : la bande qui s'allume au
   survol montre la prise ; entre deux drapeaux proches, le plus proche est pris) ; molette = défilement ; Ctrl+molette = zoom.
3. **Transport** centré : ⏹ **Retour** (là où la dernière lecture a démarré) · ▶/⏸ avec la position « 0:12.30 » et le reste « −2:41 »
   (Espace) · ▶ **Intro** (Maj+N) · ▶ **Enchaînement** (Maj+S : 3 s avant jusqu'à la fin, comme à l'antenne) · ▶ *marqueur choisi* (P : quelques secondes avant) ·
   ▶ **Depuis le marqueur** (Maj+P : exactement à partir du marqueur choisi, sans avance). À droite, le **vumètre de
   pré-écoute**.
4. **Cinq boutons** : **Début · Intro · Outro · Enchaînement · Fin**. Clic = poser au curseur ; clic droit = Poser / Aller / Écouter /
   Automatique ou Effacer. « manuel » quand la valeur est surchargée, ⚠ avec le message si elle est incohérente. Intro, Outro et
   Enchaînement ont en plus une corbeille, **Supprimer** : le marqueur disparaît pour ce titre (« supprimé »), même quand l'analyse en a
   trouvé un ; **Auto** le remet. Sans enchaînement, le titre va jusqu'à sa fin et le suivant part ensuite, sans fondu de sortie ; sans
   outro ni intro, pas de compte à rebours de parole. Depuis la médiathèque, la fiche change : cela s'applique aux prochaines générations,
   les heures déjà planifiées ne changent pas. Depuis l'Antenne (Ctrl+E sur une ligne), c'est la ligne qui change, tout de suite ; une
   ligne à qui il manque un marqueur s'affiche « non posé » (et non « supprimé ») et le garde tant qu'on n'y touche pas. Il faut un serveur à jour (contrat 1.37) : face à un serveur plus ancien, la corbeille est grisée et son
   infobulle dit pourquoi, et Suppr revient à l'automatique en le disant.
5. **Options** : fondu de sortie (Aucun · 1 · 2 · 3 · 5 s), gain (−1 · −0,1 · valeur · +0,1 · +1 · Auto), zoom (− + Ajuster),
   ↶ Annuler, **Avancé ▸**.
6. **Avancé** (replié, mémorisé par poste) : la table des douze marqueurs avec un champ `m:ss.cc` éditable (millièmes acceptés ; vide =
   retour à l'automatique), extrait et boucle avec écoute, sonie, ReplayGain, durées, « Vue normalisée ».
7. **Pied** : statut ou erreur · Fermer · **Enregistrer et fermer** (Entrée, le seul vert).

**Espace = lecture / pause quel que soit le focus.** La pause laisse le curseur en place. Pendant le téléchargement du fichier, le
transport est grisé et l'écrit (« Téléchargement du fichier… ») ; sans fichier ou sans sortie de pré-écoute : « Pré-écoute indisponible :
raison ». Fermer la fenêtre coupe toujours le son.

## Les touches « curseur puis touche »

| Touche | Effet |
|---|---|
| ← / → | Curseur ±100 ms (Maj : ±1 s ; Ctrl : ±10 ms) |
| Origine / Fin | Curseur sur le début / la fin (Ctrl : début / fin du fichier) |
| ↑ / ↓, 1 à 5 | Choisir le marqueur (1 Début, 2 Intro, 3 Outro, 4 Enchaînement, 5 Fin) |
| **I** · **N** · **R** · **S** · **O** | Poser au curseur : début · fin d'intro (puis intro 2, intro 3) · outro · enchaînement · fin |
| **H** · **J** | Poser le début / la fin d'extrait |
| **L** · **A** · **F** | Poser la boucle (début puis fin) · l'ancre · la fin du fondu de sortie |
| Suppr, Retour arrière | **Supprimer** le marqueur choisi : fin d'intro, outro ou enchaînement disparaissent même si l'analyse en propose un (« supprimé ») ; les autres marqueurs reviennent à l'automatique (ou sont effacés) |
| Maj+Suppr, Maj+Retour arrière | **Revenir à l'automatique** : le marqueur choisi reprend la valeur de l'analyse (ou est effacé s'il n'en a pas), même s'il avait été supprimé |
| P | Écouter autour du marqueur choisi (3 s avant ; 5 s avant pour la fin) |
| Maj+P | Écouter exactement depuis le marqueur choisi, sans avance |
| Maj+N · Maj+S · Maj+O | Écouter l'intro · l'enchaînement · la fin (5 dernières secondes) |
| + / − / 0 / Z | Zoom avant · arrière · tout le fichier · sur le marqueur choisi (20 s) |
| Ctrl+Z | Annuler (200 niveaux, un glisser = un pas) |
| Ctrl+S · **Entrée** | Enregistrer · enregistrer et fermer |
| Échap | Fermer (confirmation si des marqueurs ne sont pas enregistrés) |
| F1 | Aide |

## Règles

- **Cohérence** : début ≤ fin d'intro ≤ enchaînement ≤ fin ; extrait et boucle par paire entre début et fin ; ancre dans l'élément.
  L'erreur s'écrit en phrase (« La fin doit être après le début. ») et bloque l'enregistrement. Le serveur revérifie les mêmes règles.
- **Automatique et manuel** : l'analyse du serveur propose début, fin, enchaînement, outro et extrait ; une valeur posée à la main
  prime. Intro 2 / 3, boucle et ancre se posent toujours à la main.
- **Forme d'onde à la demande** : un élément jamais analysé (import mAirList avant le scan) est analysé par le serveur à la première
  ouverture, en quelques secondes, et le résultat est gardé en base.
- **Pré-écoute** sur le bus PFL uniquement : rien de ce qu'on écoute ne peut sortir à l'antenne.

## Les marqueurs avancés

| Marqueur | Rôle à l'antenne |
|---|---|
| Intro 2, Intro 3 | Le décompte INTRO du deck vise le prochain point d'intro et s'éteint après le dernier. |
| Extrait | Sert aux [extraits à venir](../programmation/evenements-actions.fr.md) ; détecté au scan (les 10 s les plus énergiques hors intro et outro). |
| Boucle | Pour un tapis : le décodeur revient au début de boucle en atteignant sa fin ; l'élément ne se termine plus seul. |
| Ancre | Pour une heure fixe : l'élément démarre en avance pour que l'ancre tombe pile sur l'heure. |

Décisions : [ADR-0009](../../adr/0009-editeur-de-cue-formes-d-onde-en-base.fr.md), [ADR-0019](../../adr/0019-marqueurs-etendus.fr.md),
[ADR-0034](../../adr/0034-passe-ux-cue-mediatheque.fr.md), [ADR-0036](../../adr/0036-editeur-de-cue-operateur-d-abord.fr.md).
