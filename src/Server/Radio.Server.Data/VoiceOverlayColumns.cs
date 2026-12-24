using Radio.Contracts;

namespace Radio.Server.Data;

/// <summary>
/// Colonnes d'une voix posee pendant une ligne et de la baisse sous la voix d'une ligne voice track (complement ADR-0014 du 2026-10-01),
/// communes aux lignes de log (<see cref="LogEntryRow"/>) et de playlist (<see cref="PlaylistEntryRow"/>). Une voix posee existe quand
/// <see cref="OverlayFilePath"/> est renseigne ; la baisse quand <see cref="DuckDb"/> l'est. Copie figee du voice track, comme le reste de
/// la ligne : la ligne reste jouable si le media disparait.
/// </summary>
public interface IVoiceOverlayColumns
{
    long? OverlayMediaItemId { get; set; }
    string? OverlayFilePath { get; set; }
    string? OverlayTitle { get; set; }
    int OverlayDurationMs { get; set; }
    int OverlayCueInMs { get; set; }
    int OverlayCueOutMs { get; set; }
    int OverlayOffsetMs { get; set; }
    float OverlayDuckDb { get; set; }
    int OverlayDuckDownMs { get; set; }
    int OverlayDuckUpMs { get; set; }
    float OverlayGainDb { get; set; }
    float? DuckDb { get; set; }
    int? DuckDownMs { get; set; }
    int? DuckUpMs { get; set; }
}

/// <summary>Lecture / ecriture des colonnes de voix posee et de baisse vers les DTO du contrat.</summary>
public static class VoiceOverlayColumns
{
    public const int MaxPathLength = 1024;
    public const int MaxTitleLength = 256;

    public static VoiceOverlayDto? ReadOverlay(this IVoiceOverlayColumns r)
        => string.IsNullOrEmpty(r.OverlayFilePath) ? null
            : new VoiceOverlayDto(r.OverlayMediaItemId, r.OverlayFilePath, r.OverlayTitle ?? "", r.OverlayDurationMs, r.OverlayCueInMs, r.OverlayCueOutMs,
                r.OverlayOffsetMs, r.OverlayDuckDb, r.OverlayDuckDownMs, r.OverlayDuckUpMs, r.OverlayGainDb);

    public static VoiceDuckDto? ReadDuck(this IVoiceOverlayColumns r)
        => r.DuckDb is { } db ? new VoiceDuckDto(db, r.DuckDownMs ?? VoiceOverlayRules.DefaultDownMs, r.DuckUpMs ?? VoiceOverlayRules.DefaultUpMs) : null;

    public static void WriteOverlay(this IVoiceOverlayColumns r, VoiceOverlayDto? overlay)
    {
        var o = overlay is null ? null : VoiceOverlayRules.Normalize(overlay);
        r.OverlayMediaItemId = o?.MediaItemId;
        r.OverlayFilePath = o is null ? null : Trunc(o.FilePath, MaxPathLength);
        r.OverlayTitle = o is null ? null : Trunc(o.Title, MaxTitleLength);
        r.OverlayDurationMs = o?.DurationMs ?? 0;
        r.OverlayCueInMs = o?.CueInMs ?? 0;
        r.OverlayCueOutMs = o?.CueOutMs ?? 0;
        r.OverlayOffsetMs = o?.OffsetMs ?? 0;
        r.OverlayDuckDb = (float)(o?.DuckDb ?? 0);
        r.OverlayDuckDownMs = o?.DuckDownMs ?? 0;
        r.OverlayDuckUpMs = o?.DuckUpMs ?? 0;
        r.OverlayGainDb = (float)(o?.GainDb ?? 0);
    }

    public static void WriteDuck(this IVoiceOverlayColumns r, VoiceDuckDto? duck)
    {
        var d = duck is null ? null : VoiceOverlayRules.Normalize(duck);
        r.DuckDb = d is null ? null : (float)d.DuckDb;
        r.DuckDownMs = d?.DownMs;
        r.DuckUpMs = d?.UpMs;
    }

    private static string Trunc(string s, int max) => s.Length > max ? s[..max] : s;
}
