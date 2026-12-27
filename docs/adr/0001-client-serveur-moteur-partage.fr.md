# ADR-0001 — Client Windows / serveur Linux, un seul moteur audio partagé

[English](0001-client-serveur-moteur-partage.md) · **Français**

**Statut** : accepté (2026-09-20)

**Contexte** : le produit est un serveur Linux headless qui tient l'antenne seul, et un poste studio de bureau
qui peut prendre l'antenne en local. Les deux lisent des fichiers, mixent, crossfadent.

**Décision** : un unique projet `Radio.Audio` (net8.0, zéro API Windows) porte players, bus, rings,
événements et contrat RT. Les pilotes sont derrière `IAudioBackend` : `Radio.Client.Audio` (WASAPI /
ASIO via NAudio), `Radio.Server.Audio` (ALSA / PipeWire, ou `NullAudioBackend` comme horloge quand
il n'y a pas de carte son). Le découpage demandé `Radio.Server.Audio` / `Radio.Client.Audio` est
conservé, mais ce sont des couches pilote au-dessus du cœur, pas deux moteurs.

**Alternatives écartées** :
- Deux moteurs distincts : deux fois les bugs de segue et de fade, comportements divergents à la
  reprise d'antenne serveur ↔ client, crossfade de bascule impossible à garantir identique.
- Moteur natif (C/C++) : meilleure maîtrise RT, mais double toolchain et P/Invoke sur le chemin
  critique ; le test « zéro allocation » montre que .NET suffit avec de la discipline.
