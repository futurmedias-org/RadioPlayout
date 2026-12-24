using System.Text.Json;
using System.Text.Json.Serialization;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Core.Scheduling;

/// <summary>Conversions entites &lt;-&gt; DTO du contrat et lignes de log.</summary>
public static class SchedulingMapping
{
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web) { Converters = { new JsonStringEnumConverter() } };

    public static ClockDto ToDto(Clock c) => new(c.Id, c.StationId, c.Code, c.Name, c.Color, c.Notes, c.Slots.OrderBy(s => s.Position).Select(ToDto).ToList(), c.LogListId);

    /// <summary>
    /// Un creneau d'horloge. Les cas (<see cref="ClockSlotDto.Branches"/>) ne sont rendus que pour un creneau Condition, dans l'ordre de leur position :
    /// null pour les autres natures (comme avant le contrat 1.30).
    /// </summary>
    public static ClockSlotDto ToDto(ClockSlot s) => new(s.Id, s.Position, s.Kind, s.Label, s.OffsetMs, s.Timing, s.MediaItemId, s.MusicTemplateId, s.Source.ToDto(), s.FillUntilMs, s.MaxItems, s.Block,
        s.LogListId, s.DurationMs, s.Kind == ClockSlotKind.Condition ? s.Branches.OrderBy(b => b.Position).Select(ToDto).ToList() : null);

    /// <summary>Un cas d'un creneau Condition, tel qu'il est en base (une source sans aucun critere se rend null).</summary>
    public static ClockSlotBranchDto ToDto(ClockSlotBranch b)
        => new(b.DaysMask, b.FromMinute, b.ToMinute, b.Kind, b.MediaItemId, b.Source.IsEmpty ? null : b.Source.ToDto(), b.Label);

    public static void Apply(Clock c, ClockDto d)
    {
        c.Code = d.Code; c.Name = d.Name; c.Color = d.Color; c.Notes = d.Notes; c.LogListId = d.LogListId; c.UpdatedAtUtc = DateTime.UtcNow;
        c.Slots.Clear();
        int pos = 0;
        foreach (var s in d.Slots.OrderBy(s => s.Position))
        {
            if (s.Kind == ClockSlotKind.Condition)
            {
                // Creneau Condition (complement ADR-0011 du 2026-11-11) : il garde sa place, son heure et son libelle ; son contenu est dans ses cas, sous
                // leur forme enregistree (« Sinon » ajoute s'il manque). Ses autres champs sont vides : un controle de reference ne doit rien y trouver.
                var slot = new ClockSlot { Position = pos++, Kind = s.Kind, Label = s.Label, OffsetMs = s.OffsetMs, Timing = s.Timing, Source = new PickSource(), Block = 1 };
                int at = 0;
                foreach (var b in ClockConditions.Normalize(s.Branches))
                    slot.Branches.Add(new ClockSlotBranch { Position = at++, Label = b.Label, DaysMask = b.DaysMask, FromMinute = b.FromMinute, ToMinute = b.ToMinute, Kind = b.Kind, MediaItemId = b.MediaItemId, Source = PickSource.From(b.Source) });
                c.Slots.Add(slot);
                continue;
            }
            c.Slots.Add(new ClockSlot
            {
                Position = pos++,
                Kind = s.Kind,
                Label = s.Label,
                OffsetMs = s.OffsetMs,
                Timing = s.Timing,
                MediaItemId = s.MediaItemId,
                MusicTemplateId = s.MusicTemplateId,
                Source = PickSource.From(s.Source),
                FillUntilMs = s.FillUntilMs,
                MaxItems = s.MaxItems,
                Block = Math.Max(1, s.Block),
                LogListId = s.Kind == ClockSlotKind.ListInsert ? s.LogListId : null,
                DurationMs = s.Kind == ClockSlotKind.VoiceTrack ? s.DurationMs : null
            });
        }
    }

    public static MusicTemplateDto ToDto(MusicTemplate t) => new(t.Id, t.StationId, t.Code, t.Name, t.Notes,
        t.Slots.OrderBy(s => s.Block).ThenBy(s => s.Position).Select(s => new MusicTemplateSlotDto(s.Id, s.Position, s.Label, s.Source.ToDto(), s.Block)).ToList());

    public static void Apply(MusicTemplate t, MusicTemplateDto d)
    {
        t.Code = d.Code; t.Name = d.Name; t.Notes = d.Notes; t.UpdatedAtUtc = DateTime.UtcNow;
        t.Slots.Clear();
        int pos = 0;
        foreach (var s in d.Slots.OrderBy(s => s.Block).ThenBy(s => s.Position)) t.Slots.Add(new MusicTemplateSlot { Position = pos++, Label = s.Label, Source = PickSource.From(s.Source), Block = Math.Max(1, s.Block) });
    }

    public static string ConflictsToJson(IEnumerable<ScheduleConflictDto> conflicts) => JsonSerializer.Serialize(conflicts.ToList(), Json);

    public static List<ScheduleConflictDto> ConflictsFromJson(string? json)
    {
        if (string.IsNullOrWhiteSpace(json)) return new List<ScheduleConflictDto>();
        try { return JsonSerializer.Deserialize<List<ScheduleConflictDto>>(json, Json) ?? new List<ScheduleConflictDto>(); }
        catch (JsonException) { return new List<ScheduleConflictDto>(); }
    }

    public static LogEntryRow ToRow(PlannedEntry e, int stationId, long hourId, int position) => Apply(new LogEntryRow { StationId = stationId, LogHourId = hourId }, e, position);

    public static LogEntryRow Apply(LogEntryRow r, PlannedEntry e, int position)
    {
        r.Position = position; r.MediaItemId = e.MediaItemId; r.Kind = e.Kind; r.Title = e.Title; r.Artist = e.Artist; r.FilePath = e.FilePath; r.DurationMs = e.DurationMs;
        r.CueInMs = e.Cues.CueInMs; r.CueOutMs = e.Cues.CueOutMs; r.SegueMs = e.Cues.SegueMs; r.IntroEndMs = e.Cues.IntroEndMs; r.OutroStartMs = e.Cues.OutroStartMs;
        r.FadeOutMs = e.FadeOutMs; r.GainDb = e.Cues.GainDb; r.Timing = (int)e.Timing; r.FixedTimeUtc = e.FixedTimeUtc; r.ScheduledAtUtc = e.ScheduledAtUtc; r.AirLengthMs = e.AirLengthMs;
        r.ClockSlotId = e.ClockSlotId; r.SourceLabel = e.SourceLabel; r.Note = e.Note; r.ScreenListId = e.ScreenListId; r.ScreenName = e.ScreenName;
        r.WriteOverlay(e.Overlay); r.WriteDuck(e.Duck);
        r.VoiceSlotMs = e.VoiceSlotMs; VoiceSlotRevision.Write(r, e.VoiceSlotMs is null ? null : e.VoiceSlotRevision);
        return r;
    }

    public static LogEntryDto ToDto(LogEntryRow r, DateTime hourStartUtc) => new(r.Id, hourStartUtc, r.Position, r.MediaItemId, r.Kind, r.Title, r.Artist, r.FilePath, r.DurationMs,
        new CuePointsDto(r.CueInMs, r.CueOutMs, r.IntroEndMs, r.OutroStartMs, r.SegueMs, null, r.FadeOutMs, r.GainDb), r.Timing, r.FixedTimeUtc, r.ScheduledAtUtc, r.AirLengthMs, r.SourceLabel, r.Note, r.State, r.ScreenListId, r.ScreenName,
        r.ReadOverlay(), r.ReadDuck(), r.VoiceSlotMs);

    public static LogHourDto ToDto(LogHourRow h, bool includeEntries = true) => new(h.StationId, h.HourStartUtc, h.ClockId, h.ClockName, h.GeneratedAtUtc, h.PlannedMs, h.DeltaMs, h.State,
        includeEntries ? h.Entries.OrderBy(e => e.Position).Select(e => ToDto(e, h.HourStartUtc)).ToList() : Array.Empty<LogEntryDto>(),
        ConflictsFromJson(h.ConflictsJson), h.LogListId, h.IsManuallyEdited, h.MusicTemplateName, h.Version, h.EditedBy, h.EditedFrom, h.EditedAtUtc, h.ScreensMs, h.IsFree,
        h.State == 1 && h.LogListId == LogListDto.MainId ? h.LoadedVersion : null);

    /// <summary>Ligne de playlist a partir d'une ligne de log (insertion d'une liste separee par son evenement : timing fixe par l'action).</summary>
    public static PlaylistEntry ToPlaylistEntry(LogEntryRow r) => Build(r, 0);

    /// <summary>
    /// <paramref name="id"/> : identifiant deja pris a la playlist (<see cref="Playlist.NewId"/>) quand la ligne y entre sans passer par ses insertions
    /// (« Régénérer la suite ») ; 0 = attribue a l'insertion.
    /// </summary>
    private static PlaylistEntry Build(LogEntryRow r, long id) => new()
    {
        Id = id,
        MediaItemId = r.MediaItemId,
        Kind = r.Kind,
        Title = r.Title,
        Artist = r.Artist,
        FilePath = r.FilePath,
        DurationMs = r.DurationMs,
        Cues = new CuePointsDto(r.CueInMs, r.CueOutMs, r.IntroEndMs, r.OutroStartMs, r.SegueMs, null, r.FadeOutMs, r.GainDb),
        Timing = (EntryTiming)r.Timing,
        FixedTimeUtc = r.FixedTimeUtc,
        FadeOutMs = r.FadeOutMs,
        Note = r.SourceLabel,
        Screen = r.ScreenName,
        ScheduledAtUtc = r.ScheduledAtUtc,
        Overlay = r.ReadOverlay(),
        Duck = r.ReadDuck(), // la voix posee et la baisse sous un VT partent a l'antenne avec la ligne
    };

    /// <summary>
    /// Ligne de playlist a partir d'une ligne de l'heure de log principale <paramref name="hourStartUtc"/> (chargeur d'antenne) :
    /// marquee « log » avec son heure (insertion a sa place, restes sautes a l'heure fixe suivante). Un repere souple au debut de
    /// l'heure (horloges importees de mAirList : StartOfHour Timing="Soft") devient une heure fixe dans la playlist : le top part a
    /// 00:00 pile au lieu d'attendre la fin du titre en cours (complement ADR-0011 du 2026-09-27). De meme, la premiere ligne d'une heure
    /// sans repere de debut (horloge dont le repere « Start de l'heure » a ete retire) part a 00:00 en heure fixe : une heure commence
    /// toujours a son top, meme apres un redemarrage (complement du 2026-09-30). Les horloges et le log en base ne changent pas ; les
    /// reperes souples en cours d'heure gardent leur sens (jamais avant leur heure, apres le titre en cours).
    /// </summary>
    public static PlaylistEntry ToPlaylistEntry(LogEntryRow r, DateTime hourStartUtc) => ToPlaylistEntry(r, hourStartUtc, 0);

    /// <summary>Meme ligne, avec un identifiant deja pris a la playlist (<see cref="Playlist.NewId"/>) ; 0 = attribue a l'insertion.</summary>
    public static PlaylistEntry ToPlaylistEntry(LogEntryRow r, DateTime hourStartUtc, long id)
    {
        var e = Build(r, id);
        e.Origin = EntryOrigin.Log;
        e.LogHourUtc = hourStartUtc;
        if (e.Timing == EntryTiming.Soft && e.FixedTimeUtc is { } f && f == hourStartUtc) e.Timing = EntryTiming.Hard;
        else if (r.Position == 0 && e.Timing == EntryTiming.Normal) { e.Timing = EntryTiming.Hard; e.FixedTimeUtc = hourStartUtc; }
        return e;
    }
}
