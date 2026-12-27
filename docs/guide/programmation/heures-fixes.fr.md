# Heures fixes et top à 00:00

[English](heures-fixes.md) · **Français**

Un top horaire part à l'heure exacte : il est préchargé 30 s avant, part à 00:00 (±20 ms mesurés) en fondant le titre en cours, et rien
de l'heure suivante ne passe avant lui. Ces règles sont dans l'automation partagée : le serveur et le studio local les appliquent de la même
façon.

## Heure fixe, heure souple

| | Heure fixe (H) | Heure souple (S) |
|---|---|---|
| Départ | à son heure exacte, ce qui joue part en fondu | à la fin de ce qui joue, **jamais avant** son heure |
| Usage | top horaire, écran pub à 15:00 pile, flash à heure dite | repère de milieu d'heure qui peut glisser |
| Dans la playlist | « 18:10:00 **H** » | « 18:11:23 **S** » |

## Les règles du top

1. **Préchargé 30 s avant** dans un player. Sans player libre, le player préchargé dont l'élément passe le plus tard est libéré pour lui
   (son élément redevient « en attente », rien n'est perdu) — jamais un player qui tient une heure fixe, ni un player armé à moins de 300 ms
   de son enchaînement.
2. **Départ à l'heure exacte**, ce qui joue en fondu. La boucle du moteur se réveille à l'instant voulu ; mesuré à ±20 ms de HH:00:00.
3. **Rien de ce qui suit ne part avant lui** en AUTO : ni enchaînement, ni reprise après un trou, ni reprise de secours, ni PLAY NEXT. Un
   PLAY NEXT en AUTO devant un top pas encore dû coupe l'élément en cours et laisse le bouche-trou combler. En ASSIST et LIVE, PLAY NEXT
   reste libre et prime.
4. **Trou avant le top** (au moins 3 s) : comblé par un **bouche-trou** inséré juste avant le top, coupé en fondu à l'heure. Voir
   [Bouche-trou et secours](bouche-trou-secours.fr.md). Un trou de moins de 3 s reste un court silence. En studio local, pas de source de
   bouche-trou : le trou reste un silence, mais le top ne part jamais en avance.
5. **À l'heure, ce qui attend encore devant le top est sauté**, avec la note « sauté : heure fixe 21:00 » (visible dans la playlist) et un
   incident récapitulatif. Exceptions, qui passent juste après le top : les **insertions à la main** (insertion, glisser-déposer, voice
   track, recyclage) et les lignes à heure imposée plus tardive.

L'**ancre** d'un élément (posée dans l'éditeur de cue) le fait démarrer en avance pour que l'ancre tombe pile sur l'heure.

## L'heure chargée à sa place

- L'heure suivante est chargée **15 minutes avant son début** (vers H:45), bien avant le préchargement du top.
- Elle est insérée **à sa place** : après l'heure précédente, avant ce qui est prévu plus tard ; jamais devant ce qui joue ; jamais deux
  fois (un seul chargement à la fois, bouton et chargement périodique compris).
- **Charger l'heure suivante** (en-tête de la playlist) ne charge que l'heure suivante ou celle d'après : jamais une heure lointaine (le
  26/09, pendant un trou de programmation, il avait chargé l'heure du 01/10 à 00:00, d'où un silence à minuit ce jour-là).

## Toujours un top à 00:00

- Un repère **souple de début d'heure** (les horloges importées de mAirList ont `StartOfHour Timing="Soft"`) est joué comme une heure fixe
  au chargement : le top part à 00:00.
- La **première ligne d'une heure de la liste principale part à 00:00 en heure fixe** même si l'horloge ne lui donne aucun repère (le
  30/09, un repère retiré d'une horloge avait laissé partir un top à 16:57 après un redémarrage). Conséquence voulue : un élément qui
  déborde sur l'heure suivante (un mix DJ d'une heure pile) est coupé en fondu par le top. Pour une émission qui doit passer en entier,
  marquez son heure **[heure libre](heure-libre.fr.md)** : l'heure suivante reprend alors à sa fin, calée sur l'heure, sans son top.
- Les horloges et le LOG en base ne changent pas : la conversion se fait au chargement dans la playlist.

## La reprise à l'heure courante

Après un redémarrage, une reprise de secours ou la perte d'un studio, le moteur reprend à l'heure courante : une heure fixe déjà due fait
foi ; une heure fixe ou souple encore à venir n'est **jamais** démarrée en avance (préchargement, bouche-trou, départ à l'heure exacte).

## Ce qui n'existe plus : l'auto float

Le backtiming ne déplace plus rien autour d'une heure fixe : l'ordre de la playlist fait foi. Il annonce ce qui ne démarrera pas avant le
top (« il sera sauté à l'heure » ou « inséré à la main, il passera juste après ») et la coupure du dernier élément.

Décisions : [ADR-0011](../../adr/0011-programmation-musicale.fr.md) (complément du 2026-09-27), [ADR-0008](../../adr/0008-automation-partagee-et-verrou-antenne.fr.md),
[ADR-0019](../../adr/0019-marqueurs-etendus.fr.md) (ancre).
