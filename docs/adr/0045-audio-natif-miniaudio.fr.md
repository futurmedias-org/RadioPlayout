# ADR-0045 — Audio natif du poste par miniaudio : WASAPI et Core Audio par une bibliothèque C maison, ASIO reste à NAudio

[English](0045-audio-natif-miniaudio.md) · **Français**

**Statut** : accepté (2026-10-31). Remplace ADR-0002 pour le poste Avalonia en ce qui concerne WASAPI ; l'ancien poste garde NAudio tel quel.

**Contexte** : le poste Avalonia vise Native AOT (aucun IL à décompiler) et macOS Apple Silicon. Deux blocages restaient dans l'audio :

- **Windows en AOT** : NAudio ouvre WASAPI par l'interop COM intégrée (`[ComImport]` : `MMDeviceEnumeratorComObject`), absente en Native AOT.
  L'ILC prévient « will always throw » et, à l'exécution, le poste publié retombait sur l'horloge logicielle : aucun son.
- **macOS** : aucun backend ; le poste tournait sur l'horloge logicielle, sans énumération des périphériques ni micro.

Il fallait un moteur de sortie et d'entrée natif, multiplateforme, compatible AOT, sans licence commerciale, qui garde le contrat temps réel
du moteur partagé (`src/Shared/Radio.Audio/ARCHITECTURE.md` : dans le rendu, zéro allocation, aucun verrou, aucune E/S, aucune exception
sortante) et le comportement du backend NAudio (identifiants, repli de l'exclusif, période, diagnostics).

## Décision

### miniaudio, derrière une bibliothèque C maison mince

- **miniaudio 0.11.26** (domaine public ou MIT-0, au choix), un seul en-tête vendu dans `native/radioaudio/miniaudio.h` sans modification ;
  version, commit, empreinte et commande de reconstruction dans [native/radioaudio/README.md](../../native/radioaudio/README.fr.md).
- **`radioaudio`** (`native/radioaudio/radioaudio.c` + `.h`) : une API C étroite et stable plutôt que les structures de miniaudio en
  P/Invoke (énormes, pleines d'unions, propres à chaque plate-forme et à chaque version). Contexte (pilote du système, ou backend null de
  miniaudio pour les tests sans carte son), énumération des sorties et des entrées (identifiant UTF-8, nom, défaut, canaux et fréquence
  du mixage partagé), ouverture d'une sortie (périphérique ou défaut, partagé ou exclusif, fréquence, canaux, période en ms) ou d'une entrée,
  start / stop / close, lecture du format réellement négocié et de la taille des blocs. Les callbacks remontent au C# par un pointeur de
  fonction et un `void* user`. Version d'interface (`RA_ABI_VERSION`) vérifiée au chargement.
- Backends compilés : **WASAPI** (Windows), **Core Audio** (macOS, liaison directe aux frameworks : rien n'est chargé à l'exécution,
  compatible avec la signature et la notarisation), PulseAudio puis ALSA (Linux, tests), et partout le backend **null**. Un contexte du
  système ne retombe jamais en silence sur le backend null.
- **Binaires précompilés commités** dans `src/Client/Radio.Client.NativeAudio/runtimes/{rid}/native/` : `radioaudio.dll` (win-x64, MSVC, CRT
  statique, construction reproductible), `libradioaudio.dylib` (osx-arm64, macOS 12+, `@rpath`), `libradioaudio.so` (linux-x64, pour la CI).
  Copiés à plat à côté des assemblies, à la construction comme à la publication, Native AOT compris ; publié pour un RID, le poste n'emporte
  que la sienne. Scripts : `build-windows.cmd`, `build-macos.sh`, `build-linux.sh`.

### Projet `Radio.Client.NativeAudio` (net8.0, `IsAotCompatible`)

- `MiniaudioBackend : IAudioBackend` et sa sortie `MiniaudioOutput : IAudioOutput, IAudioOutputDiagnostics` ; `MiniaudioInputBackend :
  IAudioInputBackend` et `MiniaudioInput` ; `MiniaudioContext` (un contexte partagé par les sorties et le micro) ; `ApiRoutingBackend`
  (composite qui route chaque ouverture par `AudioOutputSettings.Api`).
- Interop sans réflexion : `[LibraryImport]` générés à la compilation, callbacks `delegate* unmanaged[Cdecl]` vers des méthodes
  `[UnmanagedCallersOnly]` ; l'objet C# est retrouvé par une poignée GC passée en `user` (libérée seulement après la fermeture du flux, qui
  garantit qu'aucun callback ne tourne plus).
- **Comportement repris de NAudio** :
  - identifiants : sous WASAPI, l'identifiant est celui du point de terminaison MMDevice (`IMMDevice::GetId`), le même que NAudio — vérifié
    sur un poste réel (16 sorties et 16 entrées, ensembles identiques, même défaut) : les `DeviceId` déjà enregistrés restent valides ; sous
    Core Audio, l'UID du périphérique. Résolution identique : identifiant exact, sinon première partie de nom, sinon `ArgumentException` ;
  - mode exclusif refusé (périphérique occupé, format, mode interdit) : repli en partagé sur le même périphérique, `EffectiveApi` le dit et
    `FallbackReason` donne la raison (le poste l'écrit au journal) ;
  - période = `LatencyMs` borné entre 3 et 200 ms ; miniaudio rappelle par blocs de taille fixe, `BufferFrames` est cette taille réelle ;
  - `ObservedCallbackFrames` : taille des derniers blocs demandés par le pilote ;
  - le callback de rendu remplit toujours tout le tampon : blocs de 4096 frames au plus vers le rendu C#, silence si le rendu lève (compté)
    ou si la sortie est arrêtée ;
  - fréquence du moteur = fréquence du mixage partagé du périphérique (`GetSharedMixFormat` : `GetMixFormat` sous WASAPI, fréquence
    nominale sous Core Audio) : aucun rééchantillonnage sur le chemin de rendu ; miniaudio ne fait que convertir vers le format du
    périphérique (float vers entier en exclusif, stéréo vers une carte multivoie dont les voies en plus restent muettes) ;
  - thread du pilote en MMCSS « Pro Audio » sous Windows (comme NAudio), thread temps réel de Core Audio sous macOS ;
  - l'entrée livre du float32 entrelacé au format demandé (miniaudio convertit canaux et fréquence), toujours en partage ; ASIO refusé.

### `AudioApi.CoreAudio = 4`

Seul changement dans `src/Shared`. Les réglages restent partagés entre systèmes (`client.json`, défaut
« WasapiShared ») : `Radio.Client.Core.AudioApiPolicy` les lit pour le système courant. Sous macOS, toute valeur (l'ancien défaut compris)
ouvre Core Audio et les Paramètres ne proposent que « Core Audio » ; sous Windows, WASAPI partagé, WASAPI exclusif et ASIO, et « CoreAudio »
(réglages venus d'un Mac) ouvre WASAPI partagé. La validation de `ClientConfig` accepte CoreAudio ; libellé « Core Audio » dans `Wording`.

### Poste Avalonia

- `Platform/PlatformAudio.cs` remplace `Platform/Windows/WindowsAudio.cs` : moteur sur `MiniaudioBackend` sous Windows et macOS ; sous
  Windows, `ApiRoutingBackend` confie `Api == Asio` (et l'énumération des pilotes ASIO, lue dans le registre) à `NAudioBackend`, tout le
  reste à miniaudio. Micro du voice tracking par `MiniaudioInputBackend` partout. Décodeur NAudio de secours sous Windows quand FFmpeg manque.
- Bibliothèque native absente, d'une autre architecture ou d'une autre version : retour sur l'horloge logicielle avec une ligne au journal,
  comme avant. Au démarrage, une ligne dit le moteur ouvert (« Audio : miniaudio 0.11.26 (WASAPI), ASIO par NAudio, moteur 48000 Hz ; PFL… »).
- `AudioHost.IsHardwareAudio` (au lieu de `IsWindowsAudio`) ; `PlatformChrome.HasAudioDrivers` vaut vrai sous Windows et macOS.
- Licence de miniaudio dans « Aide › À propos › Licences tierces » et `LICENSE-miniaudio.txt` à côté de l'exécutable.

## Alternatives écartées

- **WASAPI en COM généré** (`ComWrappers`, `[GeneratedComInterface]`) : règle l'AOT sous Windows seulement, beaucoup de code COM à maintenir,
  rien pour macOS.
- **miniaudio appelé directement depuis C#** : structures de plusieurs dizaines de kilo-octets, unions et champs propres à chaque plate-forme,
  qui changent d'une version à l'autre ; une erreur de disposition corrompt la mémoire en silence. La couche C tient en quelques fonctions.
- **PortAudio** : construction plus lourde (CMake, une bibliothèque par backend), et son ASIO demande le SDK Steinberg ; aucun gain sur
  miniaudio pour WASAPI et Core Audio.
- **BASS** : licence commerciale par produit (ADR-0002), inadaptée à un produit loué à plusieurs radios.
- **ASIO par miniaudio** : miniaudio ne gère pas ASIO ; il reste à NAudio, sous Windows seulement.

## Conséquences

- Le poste publié en Native AOT sous Windows a du son (WASAPI par miniaudio) ; le smoke `tools/aot-smoke.ps1` l'a vérifié au journal. ASIO
  passe encore par NAudio (avertissements de découpage de NAudio.Asio à la publication ; non éprouvé en AOT faute de pilote ASIO).
- macOS a ses sorties et son micro par Core Audio. Sur le Mac de construction, l'énumération Core Audio et l'ouverture de la sortie par
  défaut fonctionnent ; les callbacks n'y ont pas pu être comptés par SSH (le système n'y fait tourner aucune E/S audio, `afplay` d'un
  fichier silencieux reste bloqué aussi) : à éprouver depuis la session graphique d'un Mac.
- Tests : `tests/Radio.Client.NativeAudio.Tests` sur le backend null (ouverture, start / stop / close répétés, format et période, tampon
  toujours rempli, repli de l'exclusif simulé, aucune allocation sur le thread du pilote ni sur le thread de capture, bus du moteur rendu par
  miniaudio, entrée qui livre des blocs) ; ils s'ignorent si la bibliothèque manque pour le RID courant. Les essais sur le vrai pilote
  (énumération, identifiants comparés à NAudio, sortie par défaut en partage qui ne rend que du silence) demandent `RADIO_NATIVE_AUDIO_HARDWARE=1`.
- Mettre à jour miniaudio ou l'API C : procédure dans [native/radioaudio/README.md](../../native/radioaudio/README.fr.md) (trois binaires à
  reconstruire, version d'interface à incrémenter avec le code C#).
- Limites connues : pas de mode exclusif (« hog mode ») sous macOS ; un périphérique débranché arrête le flux (`MiniaudioInput.IsRunning`
  passe à faux) sans notification remontée au poste ; une sortie ouverte sur le périphérique par défaut suit le changement de défaut du système
  (miniaudio).
