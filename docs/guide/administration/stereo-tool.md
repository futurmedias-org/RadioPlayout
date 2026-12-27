# Stereo Tool

**English** · [Français](stereo-tool.fr.md)

Sound processing is built into the server ([ADR-0041](../../adr/0041-stereo-tool-integre.md)): `stereo_tool_cmd` runs under its supervision, each broadcast output takes either the "processed" or the "raw" signal, and the server **falls back to raw by itself** if Stereo Tool stops or hangs.

`stereo_tool_cmd` is **proprietary software from Thimeo, never shipped with Radio Playout**: the operator supplies the binary and buys the licence.

## Enable

- **Binary**: in the image (`--build-arg STEREOTOOL_CMD_URL=…` and `STEREOTOOL_CMD_SHA256`, or `deploy/docker/Dockerfile.stereotool` from a local file; such an image may only be published to a private registry), or mounted through a volume (chart: `stereoTool.binary`).
- **Activation**: `RADIO_STEREOTOOL_CMD`, set by the chart with `stereoTool.enabled: true`.
- **Licence and preset** (`.sts`): uploaded from the web administration, Stereo Tool screen, or with `radio-server stereotool licence` / `sts`. They live on the data volume, under `stereotool/`. The licence is write-only.
- **Interface port**: `stereoTool.uiPort` (8091) must match the setting in the database: `radio-server stereotool enable RADIO --port 8091`.
- **Resources**: Stereo Tool alone uses about two cores. Plan for 3 to 4 reserved cores.

## Operate

From the web administration, Stereo Tool screen: processing state, activation, bypass (raw sound on the air, Stereo Tool keeps running), licence, preset, previous presets, **Ouvrir l'interface** ("Open the interface") in a new tab.

Stereo Tool's web interface has no password: it is never published as it is. It goes through the API's authenticated proxy, and the chart's NetworkPolicy closes it to the rest of the cluster.

An output set to "processed" keeps going during a Stereo Tool failure, with the raw signal. The alert "Stereo Tool hors traitement" (Stereo Tool out of processing) reports it.
