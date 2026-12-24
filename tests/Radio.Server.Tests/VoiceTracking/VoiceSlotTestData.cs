using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;

namespace Radio.Server.Tests.VoiceTracking;

/// <summary>
/// Station de test pour les voix preparees a l'avance (complement ADR-0014 du 2026-11-02) : musique, un jingle, et une horloge « VT » posee sur
/// toute la grille : top fixe, jingle, emplacement « VT d'ouverture » (15 s), remplissage jusqu'a :30, repere souple a :30, emplacement sans
/// libelle (20 s par defaut), remplissage jusqu'a la fin de l'heure.
/// </summary>
internal static class VoiceSlotTestData
{
    public const string OpeningLabel = "VT d'ouverture";
    public const int OpeningMs = 15_000;

    public sealed record Seeded(int StationId, long JingleId, int MusicCategoryId);

    public static async Task<Seeded> SeedAsync(Func<RadioDbContext> db, string code = "RADIO", string name = "Ma radio")
    {
        using var ctx = db();
        var st = new Station { Code = code, Name = name, TimeZone = "Europe/Paris" };
        ctx.Stations.Add(st);
        await ctx.SaveChangesAsync();
        var mus = new Category { StationId = st.Id, Code = "MUS", Name = "Musique", Kind = ItemKind.Music };
        var jin = new Category { StationId = st.Id, Code = "JIN", Name = "Jingles", Kind = ItemKind.Jingle };
        ctx.Categories.AddRange(mus, jin);
        await ctx.SaveChangesAsync();
        for (int i = 0; i < 120; i++)
        {
            int sec = 180 + (i * 7) % 61;
            string path = $"/m/{code}/{i:D6}.flac";
            ctx.MediaItems.Add(new MediaItem
            {
                StationId = st.Id,
                CategoryId = mus.Id,
                Kind = ItemKind.Music,
                FilePath = path,
                FilePathHash = RadioDbContext.HashPath(path),
                Title = $"Titre {i:D4}",
                Artist = $"Artiste {i % 40:D3}",
                Album = $"Album {i / 12}",
                DurationMs = sec * 1000,
                AutoCueOutMs = sec * 1000,
                AutoSegueMs = sec * 1000 - 4000,
                IntroEndMs = 12_000,
                OutroStartMs = sec * 1000 - 9000,
                SearchText = "x",
            });
        }
        string jpath = $"/m/{code}/jingle.wav";
        var jingle = new MediaItem
        {
            StationId = st.Id,
            CategoryId = jin.Id,
            Kind = ItemKind.Jingle,
            FilePath = jpath,
            FilePathHash = RadioDbContext.HashPath(jpath),
            Title = "Jingle station",
            Artist = "",
            DurationMs = 8_000,
            AutoCueOutMs = 8_000,
            SearchText = "jingle",
        };
        ctx.MediaItems.Add(jingle);
        await ctx.SaveChangesAsync();

        var none = new PickSourceDto(null, null, null, null, null, null, null, null);
        var music = none with { CategoryId = mus.Id };
        var slots = new List<ClockSlotDto>
        {
            new(0, 0, ClockSlotKind.Marker, null, 0, 1, null, null, none, null, null),
            new(0, 1, ClockSlotKind.Item, "Jingle", 0, 0, jingle.Id, null, none, null, null),
            new(0, 2, ClockSlotKind.VoiceTrack, OpeningLabel, 0, 0, null, null, none, null, null, DurationMs: OpeningMs),
            new(0, 3, ClockSlotKind.Fill, "Musique", 0, 0, null, null, music, 30 * 60_000, null),
            new(0, 4, ClockSlotKind.Marker, null, 30 * 60_000, 2, null, null, none, null, null),
            new(0, 5, ClockSlotKind.VoiceTrack, null, 0, 0, null, null, none, null, null),
            new(0, 6, ClockSlotKind.Fill, "Musique", 0, 0, null, null, music, null, null),
        };
        var sched = new SchedulingService(db);
        var clock = await sched.SaveClockAsync(new ClockDto(0, st.Id, "VT", "Horloge avec voix", null, null, slots));
        var cells = new List<GridAssignmentDto>();
        for (int d = 0; d < 7; d++) for (int h = 0; h < 24; h++) cells.Add(new GridAssignmentDto(d, h, clock.Id));
        await sched.SetGridAsync(st.Id, cells);
        return new Seeded(st.Id, jingle.Id, mus.Id);
    }

    /// <summary>WAV PCM 16 bits mono 48 kHz de silence, de la duree demandee.</summary>
    public static MemoryStream Wav(int ms)
    {
        int dataLen = ms * 48 * 2;
        var s = new MemoryStream(44 + dataLen);
        using (var w = new BinaryWriter(s, System.Text.Encoding.ASCII, leaveOpen: true))
        {
            w.Write("RIFF"u8); w.Write(36 + dataLen); w.Write("WAVE"u8);
            w.Write("fmt "u8); w.Write(16); w.Write((short)1); w.Write((short)1); w.Write(48_000); w.Write(96_000); w.Write((short)2); w.Write((short)16);
            w.Write("data"u8); w.Write(dataLen); w.Write(new byte[dataLen]);
        }
        s.Position = 0;
        return s;
    }

    /// <summary>Prise d'un voice track de <paramref name="ms"/> : rognee (150 / 250 ms), le suivant part 1,5 s avant la fin.</summary>
    public static RegisterVoiceTrackRequest Take(int stationId, int ms, DateTime recordedAtUtc, string by = "Julie", string title = "VT test", long? slot = null, CuePointsDto? previousCues = null)
        => new(stationId, "prise.wav", ms, new CuePointsDto(150, ms - 250, null, null, ms - 1500, null, 0, 0), null, previousCues, null, null, by, recordedAtUtc, title, LogEntryIdSlot: slot);
}
