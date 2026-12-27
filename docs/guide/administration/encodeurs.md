# Encoders and Icecast

**English** · [Français](encodeurs.fr.md)

The server encodes the air bus with FFmpeg and pushes it to Icecast 2 or SHOUTcast, in MP3, AAC, Opus or lossless FLAC. Titles
go through a separate connection at the start of each item; a network cut does not cut the air or the listeners already connected.

## Add a profile

```bash
radio-server encoder add RADIO principal --kind icecast2 --host 127.0.0.1 --port 8000 --mount /radio \
  --password … --codec mp3 --bitrate 128 --metadata delayed --delay 8
radio-server encoder test RADIO principal --seconds 20     # 1 kHz sine: credentials, mount, codec, titles
radio-server encoder list RADIO
```

| Option | Values |
|---|---|
| `--kind` | `icecast2` (default), `shoutcast` (v1, and v2 in compatible mode) |
| `--codec` | `mp3`, `aac`, `opus`, `flac` (lossless, Ogg, bitrate ignored: Stereo Tool input) |
| `--bitrate`, `--rate`, `--mono` | bitrate (kb/s), sample rate (48000), mono |
| `--metadata` | `off`, `immediate`, `delayed` (compensates the encoder + player buffer, `--delay 8` s by default) |
| `--metadata-mount /radio` | public mount that receives the titles when the encoder only feeds an input mount (mandatory in FLAC with titles) |
| `--stream-name`, `--genre`, `--url`, `--public` | stream headers |
| `--processor "…"` | an inline processing command (PCM stdin → stdout) in front of FFmpeg |
| `--disabled` | profile created disabled |

Management: `encoder enable|disable|remove RADIO <name>`. The server reloads the profiles every 60 s.

## How it runs

- **A tap on the air bus**: the audio thread copies each block into a ring; the encoder reads it at its own pace. If it is late, a block
  is lost and counted: the rendering never waits.
- **FFmpeg as a subprocess** encodes at real-time pace.
- **Reconnection** with exponential backoff (1, 2, 4… 60 s); during a cut, the pump keeps going, the byte queue is bounded (6 s) and purged
  on reconnection to restart from the live feed. "Stream cut / restored" incidents.
- **Hot standby** (a studio holds the air): the encoder sends silence at real-time pace, the mount stays open, the listeners
  stay connected.
- **Titles**: a separate HTTP connection (`/admin/metadata` on Icecast, `/admin.cgi` on SHOUTcast), never in the stream. Only music
  changes the title by default: a jingle does not replace it.
- **Listeners**: the server polls its stream servers every 15 s and records the counter at the start and end of each item in the
  airing history.

## Now-playing

```bash
radio-server nowplaying RADIO --format "{artist} - {title}" --kinds Music,News \
  --text /var/lib/radio-server/np.txt --json /var/lib/radio-server/np.json --webhook https://…
```

Text / JSON / XML files written atomically and a JSON webhook, with the same title rules as the encoders.

## An Icecast next to the server

The chart provides an Icecast (`icecast.enabled`): one mount point `/<lower-case code>` per station, with a "web" MP3 128 kb/s output created automatically if the station has none; an output set by hand is never modified. Docker Compose offers a test one (`--profile icecast`).
See [Home-made Icecast and public stream](../../kubernetes.md#home-run-icecast-and-public-stream).

Checking the sources: `curl -s http://<icecast>:8000/status-json.xsl | jq '.icestats.source[] | {listenurl, listeners, server_type}'`.

The server reloads its outputs every 60 s, and immediately when they are changed through the API or the web administration.

## Diagnostics

`radio-server encoder listen --port 8000` starts a small local Icecast server that accepts a source and shows what it receives (without
broadcasting): useful for testing a profile or a soak test without touching the real server.

Decisions: [ADR-0013](../../adr/0013-encodeurs-dsp-metadonnees.md), [ADR-0031](../../adr/0031-audit-heures-auditeurs.md) (listeners),
[ADR-0040](../../adr/0040-chaine-stereo-tool-externe.md) (FLAC and public mount).
