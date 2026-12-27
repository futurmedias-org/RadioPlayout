# radioaudio : bibliothèque audio native du poste

[English](README.md) · **Français**

Bibliothèque C mince au-dessus de [miniaudio](https://github.com/mackron/miniaudio), appelée par P/Invoke depuis
`src/Client/Radio.Client.NativeAudio` (compatible Native AOT). Décision et conséquences : [ADR-0045](../../docs/adr/0045-audio-natif-miniaudio.fr.md).

| Fichier | Rôle |
|---|---|
| `radioaudio.h` | API C étroite : contexte (pilote du système ou backend null), énumération, ouverture d'une sortie ou d'une entrée float32 entrelacée, start / stop / close, format négocié |
| `radioaudio.c` | Implémentation ; inclut miniaudio en mode implémentation, limité aux périphériques (ni décodage, ni moteur, ni graphe de nœuds) |
| `miniaudio.h` | miniaudio **0.11.26**, non modifié |
| `LICENSE-miniaudio.txt` | Licence de miniaudio : domaine public (Unlicense) ou MIT-0, au choix ; copiée à côté de l'exécutable du poste |
| `build-windows.cmd`, `build-macos.sh`, `build-linux.sh` | Reconstruction des binaires commités |

## Version de miniaudio épinglée

- Version : **0.11.26** (étiquette `0.11.26`, publiée le 2026-10-31), commit `877ea4a7c2601c7b0f2a44e83dfac42e6470fea6`
- `miniaudio.h` : SHA-256 `6b376c7fbb1352ba1e0e432ab66069b335ea9405e45cb6c30b97ef0f3c9c3e0e`
- Source : `https://github.com/mackron/miniaudio/blob/0.11.26/miniaudio.h`

Backends compilés : WASAPI (Windows), Core Audio (macOS, liaison directe aux frameworks, `MA_NO_RUNTIME_LINKING` : pas de chargement à
l'exécution, compatible avec la signature et la notarisation), PulseAudio puis ALSA (Linux, chargés à l'exécution), et partout le backend
null (horloge logicielle de miniaudio, pour les tests sans carte son). Un contexte du système n'essaie jamais le backend null en silence.

## Binaires commités

Copiés à plat à côté des assemblies par `Radio.Client.NativeAudio.csproj` (construction, publication, Native AOT). Publié pour un RID, le
poste n'emporte que celui de son système.

| RID | Fichier (`src/Client/Radio.Client.NativeAudio/runtimes/<rid>/native/`) | Construit avec | SHA-256 |
|---|---|---|---|
| win-x64 | `radioaudio.dll` | MSVC (Visual Studio 2022), `/O2 /MT /Brepro`, dépend seulement de `KERNEL32.dll` | `f5be298abf1f0ce11c69e8759bd56ed6ca142176e727ef5258ae0e1e0c1053c1` |
| osx-arm64 | `libradioaudio.dylib` | Apple clang 21, macOS 12 minimum, signature ad hoc de l'éditeur de liens, `@rpath/libradioaudio.dylib` | `495f2dc26a7f83a21286f24dfd98ad170657ef65dfd1fdd8f4dc1cd1ee87371c` |
| linux-x64 | `libradioaudio.so` | gcc 13 (Ubuntu 24.04), glibc 2.34 minimum ; sert aux tests sur le backend null (CI Linux) | `43ce2f744967bbd52eec72f0928b958d628e83c1557bffa592425b859989ba01` |

La construction Windows est reproductible (même source, même binaire). L'application macOS finale signe la bibliothèque avec son identité
(hors de ce dossier).

## Reconstruire

Depuis la racine du dépôt :

```sh
native\radioaudio\build-windows.cmd     # Windows : outils C++ de Visual Studio, trouvés par vswhere
sh native/radioaudio/build-macos.sh     # macOS : outils en ligne de commande de Xcode
sh native/radioaudio/build-linux.sh     # Linux : gcc (aucun paquet de développement audio requis)
```

Chaque script dépose son binaire dans `runtimes/<rid>/native/`. Ensuite : `dotnet test tests/Radio.Client.NativeAudio.Tests` (backend null) ;
sur une machine avec une carte son, `RADIO_NATIVE_AUDIO_HARDWARE=1` ajoute l'énumération du vrai pilote et l'ouverture de la sortie par
défaut en partage, en ne rendant que du silence.

## Changer de version ou d'API

- **Nouvelle version de miniaudio** : remplacer `miniaudio.h` et `LICENSE-miniaudio.txt` par ceux de l'étiquette voulue (octets exacts,
  fins de ligne LF), mettre à jour ce fichier, la version dans `HelpScreenViewModel.Licenses` (licences tierces du poste) et dans le test
  `Library_reports_the_pinned_miniaudio_version`, reconstruire les trois binaires, relancer les tests.
- **Changement de l'API C** : incrémenter `RA_ABI_VERSION` (`radioaudio.h`) et `RadioAudioNative.AbiVersion` ensemble ; une bibliothèque d'une
  autre version est refusée au chargement (le poste retombe sur l'horloge logicielle et le journal le dit).
- Le callback ne doit jamais rien allouer, verrouiller ni écrire : il passe directement le tampon du pilote au rendu C#.
