# ADR-0004 — Rings SPSC lock-free, événements RT republiés vers `Channel<T>`

[English](0004-rings-spsc-et-pump-evenements.md) · **Français**

**Statut** : accepté (2026-09-20)

**Décision** : toutes les frontières vers ou depuis le thread audio sont des `SpscRingBuffer<T>`
(un producteur, un consommateur, index monotones, sans verrou) :
échantillons décodeur→RT, commandes contrôle→RT, événements RT→pump. Un thread « pump » draine les
rings d'événements et écrit dans un `Channel<AudioEvent>` non borné, consommé par l'UI ou le serveur.

**Pourquoi pas `Channel<T>` directement depuis le RT** : `UnboundedChannel<T>.TryWrite` alloue un
segment tous les 32 éléments et `BoundedChannel<T>` prend un verrou. Ni l'un ni l'autre n'est
acceptable dans le callback. Le `Channel<T>` reste l'interface publique, exactement comme demandé,
mais il est alimenté hors RT.

**Segue sur le thread audio** : le démarrage du player suivant est déclenché dans `RenderAdd` du
player courant, avec l'offset exact dans le bloc, et le bus fait une seconde passe pour les
players déjà rendus dans ce bloc. Alternative écartée : événement `SegueReached` → automation →
`Play()` (précision d'un bloc pilote + latence de commande, pas de gapless garanti).
