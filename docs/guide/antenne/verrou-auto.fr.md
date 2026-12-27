# Le verrou de transport en AUTO

[English](verrou-auto.md) · **Français**

En AUTO, l'automation tient l'antenne seule : aucun geste ne doit pouvoir l'interrompre par accident. PLAY NEXT, FADE, STOP, ON et le transport des decks sont désactivés en AUTO, partout.

> [!NOTE]
> **Pour agir : passer d'abord en ASSIST (Ctrl+2) ou LIVE (Ctrl+3).** Tout se réactive dès que le mode arrive (aussitôt en studio local et
> en démonstration, au retour de l'état du serveur en télécommande).

## Pourquoi

Demande de l'exploitation : « AUTO = on désactive PLAY NEXT, FADE et STOP (même sur player A / B), mesure de sécurité. » Un Espace, un
F12 ou un fader fermé par mégarde coupait le titre en cours.

## Ce qui est désactivé en AUTO

| Où | Désactivé |
|---|---|
| Barre d'antenne | PLAY NEXT, FADE, STOP |
| Playlist | ON (bouton de la ligne et clic droit) |
| Decks A et B | PLAY, PAUSE / REPRENDRE, FADE, STOP |
| Touches | Espace, F10, F12, Ctrl+Entrée (et les touches qu'on leur a données dans Paramètres › Raccourcis) |
| Console DHD | ouvrir / fermer un fader de deck, touches PLAY NEXT, FADE, STOP de la console |
| Serveur (API) | commandes `PlayNext`, `Fade`, `Stop`, `StopEntry`, `FadeEntry`, `Pause`, `Unpause`, `Resume`, `PlayNow` |

À l'écran : boutons gris (STOP n'est plus rouge), infobulle et ligne sous les decks avec un cadenas : « Désactivé en AUTO (sécurité) :
passez en ASSIST (Ctrl+2) ou LIVE (Ctrl+3) ». Une touche verrouillée ne fait rien et la phrase s'écrit dans la dernière information, sans
fenêtre à fermer. La console journalise « Console : « Fader 1 ouvert » ignoré en AUTO ».

## Ce qui reste actif en AUTO

PFL, cartwall et STOP CARTS, changement de mode, Jouer ensuite, Retirer, Recycler, Monter / Descendre, Charger l'heure suivante, Retirer
les joués, Vider la playlist (avec sa confirmation), éditeurs de cue et de mix, voice track. Côté console : PFL, cartwall, modes et
actions du serveur.

## Ce qui n'est pas concerné

Le verrou porte sur les gestes, pas sur le moteur. L'enchaînement au point de mix, les heures fixes, le bouche-trou, la reprise de secours,
la reprise du serveur après la perte d'un studio et les **actions programmées** (un événement ou un déclencheur qui fait PLAY NEXT) passent
directement par l'automation.

## Bon à savoir

- **Un poste plus ancien est protégé aussi** : le serveur applique la même règle à toute commande reçue par l'API, et chaque refus est
  tracé dans l'audit.
- **En studio local**, le poste applique la même règle à son antenne.
- **Pause** : une antenne mise en pause en ASSIST puis passée en AUTO reste en pause ; repasser en ASSIST pour la reprendre.

Décision : [ADR-0008](../../adr/0008-automation-partagee-et-verrou-antenne.fr.md), complément « AUTO verrouille le transport ».
