# ADR-0002 — NAudio pour WASAPI/ASIO, isolé derrière `IAudioBackend`

[English](0002-naudio-derriere-iaudiobackend.md) · **Français**

**Statut** : accepté (2026-09-20)

**Décision** : NAudio 2.2.1 (MIT) fournit uniquement l'ouverture du périphérique et le thread de
callback. Le moteur lui livre du float32 ; la négociation de format (float32, int32, int24, int16
en exclusif) et la conversion sont faites dans `RenderWaveProvider`, sans DMO ni resampler NAudio
sur le chemin RT. Le thread pilote est élevé en MMCSS « Pro Audio » au premier callback.

**Alternatives écartées** :
- BASS (un4seen) : excellent décodeur, licence payante en usage commercial (~125 € par produit,
  add-ons en sus), pas de gain sur WASAPI/ASIO puisque le mixage est fait maison. Réévaluable via
  `IAudioBackend` si NAudio montrait une faiblesse pilote.
- Appels WASAPI directs (COM manuel) : plus de contrôle, beaucoup plus de code à maintenir pour un
  gain nul aujourd'hui. Reste l'option de sortie si le repli exclusif→partagé de NAudio devenait
  un problème.

**Conséquence** : NAudio ne décode pas en production (ADR-0003) ; il reste comme décodeur de
secours Windows (`NAudioDecoderFactory`).
