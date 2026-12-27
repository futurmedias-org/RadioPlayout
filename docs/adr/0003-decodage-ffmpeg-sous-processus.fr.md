# ADR-0003 — Décodage par sous-processus FFmpeg

[English](0003-decodage-ffmpeg-sous-processus.md) · **Français**

**Statut** : accepté (2026-09-20)

**Contexte** : formats exigés MP3, WAV, FLAC, AAC/M4A, OGG, WMA, Opus, sur Windows et Linux.
NAudio ne couvre ni FLAC, ni OGG, ni Opus et n'existe pas sous Linux.

**Décision** : `FfmpegDecoderFactory` lance un processus `ffmpeg` par élément
(`-ss cue-in -i fichier -f f32le -ar <moteur> -ac 2 -`) et lit le PCM sur stdout depuis le thread
décodeur. Binaire LGPL embarqué (`tools/ffmpeg/<rid>/`), localisé par `RADIO_FFMPEG`, dossier
applicatif, puis PATH. La durée n'est pas demandée à FFmpeg au moment de la lecture : elle vient de
la base (scan avec `ffprobe`).

**Pourquoi un processus et pas une lib** : un crash ou une fuite dans un codec ne touche pas le
process de playout (exigence « un fichier corrompu passe au suivant ») ; aucune dépendance native
à charger dans le process .NET ; mêmes résultats sur les deux OS. Coût : ~30–60 ms de démarrage
par élément, absorbé par le pré-chargement (les players sont `Ready` bien avant leur segue).

**Alternatives écartées** : FFmpeg.AutoGen / libav en P/Invoke (crash = antenne coupée),
NVorbis + Concentus + NAudio.Flac (trois bibliothèques, pas de WMA/AAC sous Linux).
