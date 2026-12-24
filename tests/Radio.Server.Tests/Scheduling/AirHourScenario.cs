using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Station realiste pour les rejeux d'antenne : trois categories musicales aux marqueurs varies (segue et fondu, sans segue, sans
/// cue-out, cue-in decale, segue colle au cue-out), des jingles courts (segue en fin, « sur intro » : le suivant part sous le jingle,
/// sans segue), des tops horaires et des titres electro longs. Les horloges ressemblent a celles importees de mAirList.
/// Les lignes passent par le meme chemin qu'a l'antenne : generateur, ligne de log, ligne de playlist, insertion de l'heure a sa place.
/// </summary>
internal static class AirHourScenario
{
    public const int Current = 1, Recurrent = 2, Classiques = 3, Jingles = 10, Tops = 11, Electro = 20;

    /// <summary>Lundi 28/09/2026 08:00 heure de Paris.</summary>
    public static readonly DateTime H0 = new(2026, 9, 28, 6, 0, 0, DateTimeKind.Utc);

    public static List<Candidate> Library(int seed = 7)
    {
        var rng = new Random(seed);
        var list = new List<Candidate>();
        long id = 1;
        foreach (int cat in new[] { Current, Recurrent, Classiques })
            for (int i = 0; i < 120; i++) list.Add(Song(id++, cat, rng, 150_000 + rng.Next(150_000)));
        for (int i = 0; i < 100; i++) list.Add(Song(id++, Electro, rng, 360_000 + rng.Next(240_000), electro: true));
        for (int i = 0; i < 40; i++) list.Add(Jingle(id++, Jingles, rng, 2_000 + rng.Next(10_000)));
        for (int i = 0; i < 10; i++) list.Add(Jingle(id++, Tops, rng, 4_000 + rng.Next(6_000), top: true));
        return list;
    }

    private static Candidate Song(long id, int cat, Random rng, int dur, bool electro = false)
    {
        int cueIn = 0, profile = rng.Next(100);
        int? cueOut = dur - rng.Next(2_000), segue = null, outro = null, fade = null;
        if (electro) { segue = cueOut - 8_000 - rng.Next(12_000); fade = 6_000 + rng.Next(6_000); }
        else if (profile < 45) { cueIn = rng.Next(800); segue = cueOut - 3_000 - rng.Next(6_000); outro = segue - 5_000 - rng.Next(10_000); fade = rng.Next(3) == 0 ? null : 2_000 + rng.Next(4_000); }
        else if (profile < 65) { cueOut = dur - rng.Next(3_000); }                                  // sans segue : le suivant part au cue-out
        else if (profile < 80) { cueOut = null; }                                                   // sans marqueur : fin de fichier
        else if (profile < 90) { cueOut = null; segue = dur - 2_000 - rng.Next(5_000); }            // segue sans cue-out
        else { cueIn = 300 + rng.Next(1_500); segue = cueOut - 500; fade = 1_000; }                 // segue colle au cue-out
        return Make(id, ItemKind.Music, cat, $"Artiste {id % 97:D2}", $"Titre {id:D4}", dur, new CuePointsDto(cueIn, cueOut, null, outro, segue, null, fade, 0), rng);
    }

    private static Candidate Jingle(long id, int cat, Random rng, int dur, bool top = false)
    {
        int profile = rng.Next(100);
        int? segue = profile < 40 ? dur - 300 - rng.Next(1_200)          // segue en fin de jingle
            : profile < 70 && !top ? 200 + rng.Next(800)                  // « sur intro » : le titre suivant part sous le jingle
            : null;                                                       // sans segue
        return Make(id, top ? ItemKind.Id : ItemKind.Jingle, cat, "", $"{(top ? "Top" : "Jingle")} {id}", dur, new CuePointsDto(0, dur, null, null, segue, null, segue is null ? null : 500, 0), rng);
    }

    private static Candidate Make(long id, ItemKind kind, int cat, string artist, string title, int dur, CuePointsDto cues, Random rng) => new()
    {
        Id = id,
        Kind = kind,
        Title = title,
        Artist = artist,
        TitleKey = Keys.Title(artist, title),
        ArtistKey = Keys.Artist(artist),
        AlbumKey = "",
        FilePath = $"sim:{dur}",
        DurationMs = dur,
        Cues = cues,
        AirLengthMs = Candidate.AirLength(cues, dur),
        FadeOutMs = cues.FadeOutMs ?? 3000,
        CategoryId = cat,
        Energy = 1 + (int)(id % 10),
    };

    private static MusicTemplate Template(int id, string code, params int[] categories)
    {
        var t = new MusicTemplate { Id = id, StationId = 1, Code = code, Name = code };
        for (int i = 0; i < categories.Length; i++) t.Slots.Add(new MusicTemplateSlot { Position = i, Source = Src(category: categories[i]), Label = $"cat {categories[i]}" });
        return t;
    }

    public static readonly Dictionary<int, MusicTemplate> Templates = new()
    {
        [1] = Template(1, "MUSIQUE", Current, Recurrent, Classiques),
        [2] = Template(2, "JOURNEE", Current, Jingles, Recurrent, Jingles, Classiques, Jingles),
        [3] = Template(3, "ELECTRO", Electro, Jingles),
        [4] = Template(4, "HABILLAGE", Current, Jingles, Jingles, Tops, Jingles, Recurrent),
    };

    private static ClockSlot TemplateFill(int pos, int templateId, int? untilMs = null) => new() { Id = 100 + pos, Position = pos, Kind = ClockSlotKind.Fill, Source = new PickSource(), MusicTemplateId = templateId, FillUntilMs = untilMs };

    /// <summary>Musique seule : top a l'heure fixe, puis remplissage jusqu'a la fin de l'heure.</summary>
    public static Clock MusicOnly() => Clock("MUSIQUE", Marker(0, 0, 1), Pick(1, Src(category: Tops), "Top"), TemplateFill(2, 1));

    /// <summary>Musique et jingles, blocs comme mAirList (bloc 1 jusqu'a 14:30, bloc 2 jusqu'a 44:20, bloc 3 jusqu'a la fin), jingle entre les blocs.</summary>
    public static Clock MusicAndJingles() => Clock("JOURNEE", Marker(0, 0, 1), Pick(1, Src(category: Tops), "Top"), TemplateFill(2, 2, 870_000),
        Pick(3, Src(category: Jingles), "Jingle"), TemplateFill(4, 2, 2_660_000), Pick(5, Src(category: Jingles), "Jingle"), TemplateFill(6, 2));

    /// <summary>Electro : titres de 6 a 10 minutes, jingle entre deux titres.</summary>
    public static Clock ElectroLong() => Clock("ELECTRO", Marker(0, 0, 1), Pick(1, Src(category: Tops), "Top"), TemplateFill(2, 3));

    /// <summary>Habillage enchaine : trois jingles et un top entre deux titres (elements courts a la suite, players tous occupes par des fondus).</summary>
    public static Clock Imaging() => Clock("HABILLAGE", Marker(0, 0, 1), Pick(1, Src(category: Tops), "Top"), TemplateFill(2, 4));

    public static Clock ByName(string name) => name switch
    {
        "MUSIQUE" => MusicOnly(),
        "JOURNEE" => MusicAndJingles(),
        "ELECTRO" => ElectroLong(),
        "HABILLAGE" => Imaging(),
        _ => throw new ArgumentOutOfRangeException(nameof(name)),
    };

    /// <summary>Regles de la station (tolerance 30 s comme RADIO) ; habillage peu separe, comme les dossiers de jingles de mAirList.</summary>
    public static GenerationContext Context(int seed = 11) => SchedulingTestData.Context(Library(), Rules(artist: 30, title: 120, album: 0, tol: 30), seed, templates: Templates,
        catRules: new Dictionary<int, CategoryRule>
        {
            [Jingles] = new() { CategoryId = Jingles, TitleSeparationMin = 10, TrackSeparationMin = 10 },
            [Tops] = new() { CategoryId = Tops, TitleSeparationMin = 10, TrackSeparationMin = 10 },
        });

    /// <summary>Lignes de playlist d'une heure generee, par le chemin de l'antenne : ligne de log en base, puis ligne de playlist du chargeur.</summary>
    public static List<PlaylistEntry> ToPlaylist(HourPlan plan)
        => plan.Entries.Select((e, i) => SchedulingMapping.ToPlaylistEntry(SchedulingMapping.ToRow(e, 1, 1, i), plan.HourStartUtc)).ToList();
}
