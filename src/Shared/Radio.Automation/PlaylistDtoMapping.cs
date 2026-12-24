using Radio.Contracts;

namespace Radio.Automation;

/// <summary>Conversions entree de playlist &lt;-&gt; DTO du contrat. Partage serveur / client.</summary>
public static class PlaylistDtoMapping
{
    public static PlaylistEntryDto ToDto(PlaylistEntry e) => new(e.Id, e.MediaItemId, e.Kind, e.Title, e.Artist, e.FilePath, e.DurationMs, e.Cues,
        (int)e.Timing, e.FixedTimeUtc, e.FadeOutMs, (int)e.Status, e.ScheduledAtUtc, e.StartedAtUtc, e.EndedAtUtc, e.Note, (int)e.Origin, e.LogHourUtc, e.Screen,
        e.Overlay, e.Duck);

    public static PlaylistEntry FromDto(PlaylistEntryDto d) => new()
    {
        Id = d.Id,
        MediaItemId = d.MediaItemId,
        Kind = d.Kind,
        Title = d.Title,
        Artist = d.Artist,
        FilePath = d.FilePath,
        DurationMs = d.DurationMs,
        Cues = d.Cues,
        Timing = (EntryTiming)d.Timing,
        FixedTimeUtc = d.FixedTimeUtc,
        FadeOutMs = d.FadeOutMs,
        Status = (EntryStatus)d.Status,
        ScheduledAtUtc = d.ScheduledAtUtc,
        StartedAtUtc = d.StartedAtUtc,
        EndedAtUtc = d.EndedAtUtc,
        Note = d.Note,
        Origin = Enum.IsDefined(typeof(EntryOrigin), d.Origin) ? (EntryOrigin)d.Origin : EntryOrigin.Other,
        LogHourUtc = d.LogHourUtc,
        Screen = d.Screen,
        Overlay = d.Overlay is null ? null : VoiceOverlayRules.Normalize(d.Overlay),
        Duck = d.Duck is null ? null : VoiceOverlayRules.Normalize(d.Duck),
    };
}
