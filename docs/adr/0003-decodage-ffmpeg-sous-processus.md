# ADR-0003 — Decoding through an FFmpeg subprocess

**English** · [Français](0003-decodage-ffmpeg-sous-processus.fr.md)

**Status**: accepted (2026-09-20)

**Context**: required formats are MP3, WAV, FLAC, AAC/M4A, OGG, WMA and Opus, on Windows and Linux. NAudio covers neither FLAC, OGG nor Opus, and does
not exist on Linux.

**Decision**: `FfmpegDecoderFactory` starts one `ffmpeg` process per item (`-ss cue-in -i fichier -f f32le -ar <moteur> -ac 2 -`) and reads the PCM on
stdout from the decoder thread. The binary is LGPL and bundled (`tools/ffmpeg/<rid>/`); it is located through `RADIO_FFMPEG`, then the application
folder, then PATH. The duration is not requested from FFmpeg at playback time: it comes from the database (scan with `ffprobe`).

**Why a process and not a library**: a crash or a leak in a codec does not touch the playout process (requirement: "a corrupt file moves on to the
next one"); no native dependency to load into the .NET process; same results on both OSes. Cost: ~30–60 ms of startup per item, absorbed by
preloading (the players are `Ready` well before their segue).

**Alternatives rejected**: FFmpeg.AutoGen / libav through P/Invoke (a crash = dead air), NVorbis + Concentus + NAudio.Flac (three libraries, and no
WMA/AAC on Linux).
