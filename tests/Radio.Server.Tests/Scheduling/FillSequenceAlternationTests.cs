using System.Globalization;
using System.Security.Cryptography;
using System.Text;
using FluentAssertions;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using Xunit.Abstractions;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Fin de remplissage et alternance de la sequence (complement ADR-0011 du 2026-11-17) : une sequence qui alterne musique et
/// jingle de flux (pop, jingle, rock, jingle, electro, jingle) garde son alternance jusqu'au bout de chaque bloc. Pres de la fin, le generateur
/// ajustait l'heure en prenant « la source du tour puis les autres sources du bloc » : un titre d'une autre source musicale prenait la place du
/// jingle prevu, et deux titres se suivaient (constat : bloc fini par pop puis rock, ou pop, electro, pop). Une sequence sans habillage et un
/// remplissage a source unique tirent exactement comme avant (empreinte epinglee, calculee sur le code d'avant).
/// </summary>
public sealed class FillSequenceAlternationTests
{
    private const int Pop = 1, Rock = 2, Electro = 3, Mixed = 4, Flux = 10, Tops = 11, Voice = 13, Pub15 = 21, Pub45 = 22, Pub00 = 23;
    private static readonly DateTime H0 = AirHourScenario.H0;

    private readonly ITestOutputHelper _out;
    public FillSequenceAlternationTests(ITestOutputHelper output) => _out = output;

    // ------------------------------------------------------------------ station

    /// <summary>Trois categories musicales de 2:30 a 5:00 (marqueurs varies), un jingle de flux de 13 elements de 2 a 4 s, des tops.</summary>
    private static List<Candidate> Library(int seed = 3, bool extras = false)
    {
        var rng = new Random(seed);
        var list = new List<Candidate>();
        long id = 1;
        foreach (int cat in new[] { Pop, Rock, Electro })
            for (int i = 0; i < 150; i++) list.Add(Song(id++, cat, rng, 150_000 + rng.Next(150_000)));
        for (int i = 0; i < 13; i++) list.Add(Short(id++, ItemKind.Jingle, Flux, $"Jingle flux {i + 1}", 2_000 + rng.Next(2_000), rng));
        for (int i = 0; i < 6; i++) list.Add(Short(id++, ItemKind.Id, Tops, $"Top {i + 1}", 4_000 + rng.Next(4_000), rng));
        if (!extras) return list;
        // Chroniques (voice tracks de 1 a 3 min) et source mixte (3 titres et 12 jingles de 2 a 8 s), tirees apres : le reste de la bibliotheque ne change pas.
        for (int i = 0; i < 8; i++) list.Add(Short(id++, ItemKind.Voicetrack, Voice, $"Chronique {i + 1}", 60_000 + rng.Next(120_000), rng));
        for (int i = 0; i < 3; i++) list.Add(Song(id++, Mixed, rng, 150_000 + rng.Next(150_000)));
        for (int i = 0; i < 12; i++) list.Add(Short(id++, ItemKind.Jingle, Mixed, $"Jingle mixte {i + 1}", 2_000 + rng.Next(6_000), rng));
        return list;
    }

    private static Candidate Song(long id, int cat, Random rng, int dur)
    {
        int cueIn = 0, profile = rng.Next(100);
        int? cueOut = dur - rng.Next(2_000), segue = null, fade = null;
        if (profile < 50) { cueIn = rng.Next(800); segue = cueOut - 3_000 - rng.Next(6_000); fade = 2_000 + rng.Next(4_000); }
        else if (profile < 80) cueOut = dur - rng.Next(3_000);
        else cueOut = null;
        return Make(id, ItemKind.Music, cat, $"Artiste {id % 89:D2}", $"Titre {id:D4}", dur, new CuePointsDto(cueIn, cueOut, null, null, segue, null, fade, 0));
    }

    private static Candidate Short(long id, ItemKind kind, int cat, string title, int dur, Random rng)
    {
        int? segue = rng.Next(2) == 0 ? dur - 300 - rng.Next(600) : null;
        return Make(id, kind, cat, "", title, dur, new CuePointsDto(0, dur, null, null, segue, null, segue is null ? null : 300, 0));
    }

    private static Candidate Make(long id, ItemKind kind, int cat, string artist, string title, int dur, CuePointsDto cues) => new()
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

    /// <summary>Sequence en trois blocs ; chaque creneau a sa propre source (comme en base : une source par creneau de sequence).</summary>
    private static MusicTemplate Sequence(int id, params int[] order)
    {
        var t = new MusicTemplate { Id = id, StationId = 1, Code = $"SEQ{id}", Name = $"SEQ{id}" };
        for (int block = 1; block <= 3; block++)
            for (int i = 0; i < order.Length; i++)
                t.Slots.Add(new MusicTemplateSlot { Position = (block - 1) * order.Length + i, Block = block, Source = Src(category: order[i]), Label = $"cat {order[i]}" });
        return t;
    }

    private const int Alternating = 1, MusicOnly = 2, Chronicle = 3, MixedFlux = 4;

    private static Dictionary<int, MusicTemplate> Templates() => new()
    {
        [Alternating] = Sequence(Alternating, Pop, Flux, Rock, Flux, Electro, Flux),
        [MusicOnly] = Sequence(MusicOnly, Pop, Rock, Electro),
        [Chronicle] = Sequence(Chronicle, Pop, Rock, Voice),
        [MixedFlux] = Sequence(MixedFlux, Mixed, Flux, Rock, Flux),
    };

    private static GenerationContext Context(int seed, IReadOnlyDictionary<(int, DateTime), ScreenHour>? screens = null, bool extras = false)
    {
        var baseCtx = SchedulingTestData.Context(Library(extras: extras), Rules(artist: 30, title: 120, album: 0, tol: 30), seed, templates: Templates(),
            catRules: new Dictionary<int, CategoryRule>
            {
                [Flux] = new() { CategoryId = Flux, TitleSeparationMin = 10, TrackSeparationMin = 10 },
                [Tops] = new() { CategoryId = Tops, TitleSeparationMin = 10, TrackSeparationMin = 10 },
                [Mixed] = new() { CategoryId = Mixed, TitleSeparationMin = 10, TrackSeparationMin = 10 },
            });
        return new GenerationContext
        {
            Catalog = baseCtx.Catalog,
            History = baseCtx.History,
            Rules = baseCtx.Rules,
            CategoryRules = baseCtx.CategoryRules,
            Templates = baseCtx.Templates,
            TimeZone = baseCtx.TimeZone,
            Rng = baseCtx.Rng,
            ScreenHours = screens ?? new Dictionary<(int, DateTime), ScreenHour>(),
        };
    }

    private static ClockSlot Screen(int pos, int listId, int timing, int offsetMs, string label)
        => new() { Id = 100 + pos, Position = pos, Kind = ClockSlotKind.ListInsert, LogListId = listId, Timing = timing, OffsetMs = offsetMs, Label = label };

    private static ClockSlot BlockFill(int pos, int block, int templateId, int? untilMs = null)
        => new() { Id = 100 + pos, Position = pos, Kind = ClockSlotKind.Fill, Source = new PickSource(), MusicTemplateId = templateId, Block = block, FillUntilMs = untilMs };

    /// <summary>
    /// Horloge du constat : top, bloc 1 jusqu'a 14:30, ecran de :15 a heure fixe, bloc 2 jusqu'a 44:20, ecran de :45 a heure fixe, bloc 3,
    /// ecran de fin d'heure (enchaine), repere de l'heure suivante.
    /// </summary>
    private static Clock FluxClock(int templateId) => Clock("FLUX",
        Marker(0, 0, 1), Pick(1, Src(category: Tops), "Top"), BlockFill(2, 1, templateId, 870_000),
        Screen(3, Pub15, 1, 900_000, "Ecran :15"), BlockFill(4, 2, templateId, 2_660_000),
        Screen(5, Pub45, 1, 2_700_000, "Ecran :45"), BlockFill(6, 3, templateId),
        Screen(7, Pub00, 0, 0, "Ecran de fin d'heure"), Marker(8, 3_600_000, 1));

    private static List<PlannedEntry> ScreenLines(string code, params int[] ms) => ms.Select((d, i) => new PlannedEntry
    {
        MediaItemId = 9000 + i,
        Kind = i == 0 || i == ms.Length - 1 ? ItemKind.Jingle : ItemKind.Ad,
        Title = $"{code} {i + 1}",
        Artist = "",
        FilePath = $"sim:{d}",
        DurationMs = d,
        Cues = new CuePointsDto(0, d, null, null, null, null, null, 0),
        FadeOutMs = 0,
        AirLengthMs = d,
        SourceLabel = code,
    }).ToList();

    private static Dictionary<(int, DateTime), ScreenHour> ScreenHours(DateTime from, int hours)
    {
        var map = new Dictionary<(int, DateTime), ScreenHour>();
        for (int h = 0; h < hours; h++)
        {
            var at = from.AddHours(h);
            map[(Pub15, at)] = new ScreenHour(Pub15, "PUB15", "Ecran :15", ScreenLines("PUB15", 1_000, 30_000, 31_000, 2_000));
            map[(Pub45, at)] = new ScreenHour(Pub45, "PUB45", "Ecran :45", ScreenLines("PUB45", 1_000, 24_000, 30_000, 2_000));
            map[(Pub00, at)] = new ScreenHour(Pub00, "PUB00", "Ecran de fin", ScreenLines("PUB00", 1_000, 20_000, 2_000));
        }
        return map;
    }

    private static List<HourPlan> Generate(int seed, int hours, int templateId, bool extras = false)
    {
        var gen = new LogGenerator(Context(seed, ScreenHours(H0, hours), extras));
        var clock = FluxClock(templateId);
        return Enumerable.Range(0, hours).Select(h => gen.GenerateHour(H0.AddHours(h), clock)).ToList();
    }

    private static string T(PlannedEntry e) => HourTiming.ToLocal(e.ScheduledAtUtc, Paris).ToString("HH:mm:ss", CultureInfo.InvariantCulture);

    // ------------------------------------------------------------------ alternance

    [Theory]
    [InlineData(11)]
    [InlineData(23)]
    [InlineData(37)]
    [InlineData(53)]
    [InlineData(71)]
    public void Two_music_titles_never_follow_each_other_when_the_sequence_puts_a_jingle_between_them(int seed)
    {
        const int Hours = 48;
        var plans = Generate(seed, Hours, Alternating);
        var all = plans.SelectMany(p => p.Entries).ToList();
        var pairs = all.Zip(all.Skip(1)).Where(x => x.First.Kind == ItemKind.Music && x.Second.Kind == ItemKind.Music).ToList();
        foreach (var (a, b) in pairs.Take(10)) _out.WriteLine($"graine {seed} : {T(a)} {a.SourceLabel} {a.Name}  puis  {T(b)} {b.SourceLabel} {b.Name}");
        var deltas = plans.Select(p => p.DeltaMs).ToList();
        _out.WriteLine($"graine {seed} : {pairs.Count} paires musique-musique sur {Hours} h ; fin d'heure de {deltas.Min() / 1000.0:+0.0;-0.0} a {deltas.Max() / 1000.0:+0.0;-0.0} s");

        pairs.Should().BeEmpty("la sequence met un jingle de flux entre deux titres : l'ajustement de fin ne le saute jamais");
        all.Count(e => e.Kind == ItemKind.Jingle && e.ScreenListId is null).Should().BeGreaterThan(Hours * 10, "le jingle de flux passe a chaque tour");
    }

    [Theory]
    [InlineData(11)]
    [InlineData(23)]
    [InlineData(37)]
    [InlineData(53)]
    [InlineData(71)]
    public void Each_block_and_each_hour_still_end_in_their_window_or_the_gap_is_written(int seed)
    {
        const int Hours = 48;
        var plans = Generate(seed, Hours, Alternating);
        var blockEnds = new List<long>();
        foreach (var plan in plans)
        {
            bool written = plan.Conflicts.Any(c => c.Kind is ScheduleConflictKind.HourOverrun or ScheduleConflictKind.HourUnderrun or ScheduleConflictKind.MarkerGap or ScheduleConflictKind.MarkerOverrun);
            if (plan.DeltaMs < -LogGenerator.FillEarlyMs || plan.DeltaMs > LogGenerator.FillLateMs)
                written.Should().BeTrue($"l'heure de {plan.HourStartUtc:HH:mm} UTC finit a {plan.DeltaMs} ms de son top : l'ecart est ecrit");
            // Devant chaque ecran a heure fixe : le bloc finit dans la fenetre, ou c'est ecrit.
            foreach (int list in new[] { Pub15, Pub45 })
            {
                int first = plan.Entries.FindIndex(e => e.ScreenListId == list);
                var before = plan.Entries[first - 1];
                long end = (long)(before.ScheduledAtUtc - plan.HourStartUtc).TotalMilliseconds + before.AirLengthMs;
                long at = list == Pub15 ? 900_000 : 2_700_000;
                blockEnds.Add(end - at);
                if (end < at - LogGenerator.FillEarlyMs || end > at + LogGenerator.FillLateMs)
                    plan.Conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.MarkerGap || c.Kind == ScheduleConflictKind.MarkerOverrun,
                        $"le bloc devant l'ecran de {at / 60_000} min finit a {(end - at) / 1000.0:+0.0;-0.0} s : c'est ecrit");
            }
        }
        int outside = plans.Count(p => p.DeltaMs < -LogGenerator.FillEarlyMs || p.DeltaMs > LogGenerator.FillLateMs);
        _out.WriteLine($"graine {seed} : {outside} heure(s) hors fenetre sur {Hours} ; blocs devant les ecrans de {blockEnds.Min() / 1000.0:+0.0;-0.0} a {blockEnds.Max() / 1000.0:+0.0;-0.0} s");
        outside.Should().BeLessThanOrEqualTo(Hours / 24, "l'heure finit dans sa fenetre, sauf rare dernier recours ecrit");
    }

    /// <summary>
    /// Bloc pop / jingle jusqu'a 16:39, titres de 3:20 et jingles de 3 s : apres quatre titres et trois jingles, au tour du jingle, il reste 3:10.
    /// Un titre de 3:20 finirait le bloc a +10 s a la place du jingle (ce que faisait le code d'avant : deux titres de suite). Avec un titre de 3:07
    /// au catalogue, garder chaque jingle laisse une fin dans la fenetre : l'alternance tient jusqu'au bout (le code d'avant collait deux titres). Sans lui, garder le jingle deborderait de
    /// 13 s : le bloc finit comme avant (dans sa fenetre), et le titre qui prend la place du jingle le dit sur sa ligne.
    /// </summary>
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void The_jingle_is_kept_only_when_a_title_can_still_end_the_block_in_its_window(bool withShortTitle)
    {
        var lib = new List<Candidate>();
        for (int i = 0; i < 40; i++) lib.Add(Cand(i + 1, $"Artiste {i}", $"Titre {i}", 200, category: Pop));
        if (withShortTitle) lib.Add(Cand(100, "Artiste court", "Titre court", 187, category: Pop));
        for (int i = 0; i < 13; i++) lib.Add(Cand(500 + i, "", $"Jingle {i}", 3, category: Flux, kind: ItemKind.Jingle));
        var t = new MusicTemplate { Id = 1, StationId = 1, Code = "S", Name = "S" };
        t.Slots.Add(new MusicTemplateSlot { Position = 0, Block = 1, Source = Src(category: Pop) });
        t.Slots.Add(new MusicTemplateSlot { Position = 1, Block = 1, Source = Src(category: Flux) });
        var ctx = SchedulingTestData.Context(lib, Rules(artist: 0, title: 30, album: 0, tol: 30), 7, templates: new Dictionary<int, MusicTemplate> { [1] = t },
            catRules: new Dictionary<int, CategoryRule> { [Flux] = new() { CategoryId = Flux, TitleSeparationMin = 0, TrackSeparationMin = 0 } });
        var clock = Clock("C", Marker(0, 0, 1), new ClockSlot { Id = 101, Position = 1, Kind = ClockSlotKind.Fill, Source = new PickSource(), MusicTemplateId = 1, FillUntilMs = 999_000 },
            Marker(2, 999_000, 1), Pick(3, Src(category: Pop)), Fill(4, Src(category: Pop)));
        var plan = new LogGenerator(ctx).GenerateHour(H0, clock);
        var block = plan.Entries.Where(e => e.ClockSlotId == 101).ToList();
        foreach (var e in block) _out.WriteLine($"{(e.ScheduledAtUtc - H0).TotalSeconds,6:0.0} {e.Kind,-6} {e.AirLengthMs / 1000.0,5:0.0} {e.Note}");

        var last = block[^1];
        long end = (long)(last.ScheduledAtUtc - H0).TotalMilliseconds + last.AirLengthMs - 999_000;
        end.Should().BeInRange(-LogGenerator.FillEarlyMs, LogGenerator.FillLateMs, "le bloc finit dans sa fenetre dans les deux cas");
        block.Take(block.Count - 1).Should().OnlyContain(e => e.Note == null, "aucun autre ajustement");
        if (withShortTitle)
        {
            last.Note.Should().BeNull();
            block.Zip(block.Skip(1)).Should().NotContain(x => x.First.Kind == ItemKind.Music && x.Second.Kind == ItemKind.Music, "le jingle du tour est garde");
        }
        else
        {
            block.TakeLast(2).Select(e => e.Kind).Should().Equal(new[] { ItemKind.Music, ItemKind.Music }, "garder le jingle ne laissait aucune fin possible : comme avant");
            last.Note.Should().Be(LogGenerator.StandInNote, "le titre a la place du jingle est ecrit");
        }
    }

    /// <summary>
    /// Une chronique (voice track de 1 a 3 min) n'est pas de l'habillage : la sequence pop, rock, chronique tire exactement comme avant (empreintes
    /// de bf9a2fe), et une source mixte (titres et jingles) au tour d'un titre aussi. Le premier correctif gardait la chronique et faisait deborder
    /// le titre suivant de plus de 2 minutes sur l'ecran a heure fixe.
    /// </summary>
    [Theory]
    [InlineData(Chronicle, 1, "3EEDC0D7602FBBDD")]
    [InlineData(Chronicle, 2, "EDF3C3C4956B9009")]
    [InlineData(Chronicle, 3, "91EA68B7D476A5FA")]
    [InlineData(MixedFlux, 1, "CACA75FBD154F1E5")]
    [InlineData(MixedFlux, 2, "7D20104CCE525853")]
    [InlineData(MixedFlux, 3, "F8CB8872295BFEE0")]
    public void Long_non_music_elements_and_mixed_sources_draw_as_before(int templateId, int seed, string expected)
    {
        var plans = Generate(seed, 24, templateId, extras: true);
        string actual = Fingerprint(plans);
        int outside = plans.Count(p => p.DeltaMs < -LogGenerator.FillEarlyMs || p.DeltaMs > LogGenerator.FillLateMs);
        _out.WriteLine($"sequence {templateId} graine {seed} : {actual}, {outside} heure(s) hors fenetre");
        actual.Should().Be(expected, "meme graine, meme LOG qu'avant le correctif");
    }

    [Fact]
    public void A_replayed_chronicle_sequence_never_cuts_a_title_before_a_fixed_screen()
    {
        // Graine 4, heures 17 et 18 (01:00 et 02:00 a Paris) : le premier correctif gardait deux fois une chronique avant un ecran a heure fixe, et le
        // titre suivant debordait de 1:41 puis 2:12 sur l'ecran (coupe en fondu a l'antenne). Le code d'avant, comme celui-ci, finit ces blocs dans la fenetre.
        var plans = Generate(4, 19, Chronicle, extras: true);
        var h = H0.AddHours(17);
        using var sim = new AirSimulation(h);
        var lines = new List<(PlaylistEntry Line, PlannedEntry Planned)>();
        for (int k = 17; k <= 18; k++) lines.AddRange(sim.Playlist.InsertHour(plans[k].HourStartUtc, AirHourScenario.ToPlaylist(plans[k])).Zip(plans[k].Entries));
        sim.Engine.PlayNext();
        sim.RunUntil(h.AddMinutes(110));
        var played = lines.Where(x => sim.StartOf(x.Line.Id) is not null).OrderBy(x => sim.StartOf(x.Line.Id)).ToList();
        foreach (var x in played) _out.WriteLine($"{(sim.StartOf(x.Line.Id)!.Value - h).TotalSeconds,7:0.0} {x.Line.Kind,-10} {x.Planned.AirLengthMs / 1000.0,6:0.0} {x.Line.Title} {x.Planned.Timing}");
        played.Should().Contain(x => x.Line.Kind == ItemKind.Voicetrack);
        foreach (var (a, b) in played.Zip(played.Skip(1)).Where(x => x.First.Line.Kind == ItemKind.Music))
        {
            var heard = sim.StartOf(b.Line.Id)!.Value - sim.StartOf(a.Line.Id)!.Value;
            heard.Should().BeGreaterThanOrEqualTo(TimeSpan.FromMilliseconds(a.Planned.AirLengthMs - LogGenerator.FillLateMs - 50),
                $"« {a.Line.Title} » n'est coupe au plus que de la fenetre de fin (10 s)");
        }
        sim.SilentBlocks.Should().BeEmpty();
    }

    // ------------------------------------------------------------------ antenne

    [Fact]
    public void A_replayed_hour_keeps_the_alternation_on_air_without_silence_and_with_its_markers_on_time()
    {
        var gen = new LogGenerator(Context(23, ScreenHours(H0, 3)));
        var clock = FluxClock(Alternating);
        var hours = Enumerable.Range(0, 3).Select(k => (Start: H0.AddHours(k), Plan: gen.GenerateHour(H0.AddHours(k), clock))).ToList();

        using var sim = new AirSimulation(H0);
        var lines = new List<(PlaylistEntry Line, PlannedEntry Planned)>();
        void Load(int k) => lines.AddRange(sim.Playlist.InsertHour(hours[k].Start, AirHourScenario.ToPlaylist(hours[k].Plan)).Zip(hours[k].Plan.Entries));
        Load(0);
        int loaded = 1;
        sim.BeforeStep = s => { if (loaded < hours.Count && s.Now >= hours[loaded].Start.AddMinutes(-15)) Load(loaded++); };
        sim.Engine.PlayNext();
        var end = H0.AddHours(2).AddSeconds(20);
        sim.RunUntil(end);

        var played = lines.Where(x => sim.StartOf(x.Line.Id) is { } at && at < H0.AddHours(2)).OrderBy(x => sim.StartOf(x.Line.Id)).ToList();
        played.Zip(played.Skip(1)).Should().NotContain(x => x.First.Line.Kind == ItemKind.Music && x.Second.Line.Kind == ItemKind.Music, "a l'antenne aussi, un jingle entre deux titres");
        played.Should().Contain(x => x.Line.Kind == ItemKind.Jingle);

        // Silence : au plus le trou court qu'un bloc peut laisser devant une heure fixe (fenetre de fin, bouche-trou), jamais plus.
        var gaps = Gaps(sim.SilentBlocks);
        _out.WriteLine($"trous : {(gaps.Count == 0 ? "aucun" : string.Join(", ", gaps.Select(g => $"{HourTiming.ToLocal(g.From, Paris):HH:mm:ss} {g.Length.TotalSeconds:0.0} s")))}");
        gaps.Should().NotContain(g => g.Length > TimeSpan.FromMilliseconds(LogGenerator.FillLateMs), "aucun silence au-dela de la fenetre de fin d'un bloc");

        // Reperes : ecrans a :15 et :45 et tops partis a leur heure.
        foreach (var (line, planned) in lines.Where(x => x.Planned.Timing == EntryTiming.Hard && x.Planned.FixedTimeUtc < H0.AddHours(2)))
        {
            var start = sim.StartOf(line.Id);
            start.Should().NotBeNull($"{line.Title} est parti");
            start!.Value.Should().BeCloseTo(planned.FixedTimeUtc!.Value, TimeSpan.FromMilliseconds(60), $"{line.Title} part a son heure fixe");
        }
        lines.Count(x => x.Planned.Timing == EntryTiming.Hard && x.Planned.FixedTimeUtc < H0.AddHours(2)).Should().BeGreaterThanOrEqualTo(6, "deux tops et quatre ecrans");
    }

    private static List<(DateTime From, TimeSpan Length)> Gaps(IReadOnlyList<DateTime> silent)
    {
        var gaps = new List<(DateTime, TimeSpan)>();
        for (int i = 0; i < silent.Count;)
        {
            int j = i;
            while (j + 1 < silent.Count && silent[j + 1] - silent[j] <= TimeSpan.FromMilliseconds(40)) j++;
            gaps.Add((silent[i], silent[j] - silent[i] + TimeSpan.FromMilliseconds(20)));
            i = j + 1;
        }
        return gaps;
    }

    // ------------------------------------------------------------------ identite du tirage

    /// <summary>Empreinte d'une suite d'heures : chaque ligne (element, depart, heure fixe, note) et chaque conflit (nature, gravite, position, phrase).</summary>
    private static string Fingerprint(IEnumerable<HourPlan> plans)
    {
        var sb = new StringBuilder();
        foreach (var p in plans)
        {
            sb.Append(p.HourStartUtc.Ticks).Append('|').Append(p.PlannedMs).Append('\n');
            foreach (var e in p.Entries)
                sb.Append(e.MediaItemId).Append(';').Append(e.Kind).Append(';').Append(e.ScheduledAtUtc.Ticks).Append(';').Append((int)e.Timing).Append(';')
                  .Append(e.FixedTimeUtc?.Ticks).Append(';').Append(e.SourceLabel).Append(';').Append(e.Note).Append(';').Append(e.ScreenListId).Append('\n');
            foreach (var c in p.Conflicts) sb.Append(c.Kind).Append(';').Append(c.Severity).Append(';').Append(c.Position).Append(';').Append(c.Message).Append('\n');
        }
        return Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(sb.ToString())))[..16];
    }

    private static string Hours(GenerationContext ctx, Func<Clock> clock, int hours = 24, IReadOnlyList<ScreenBreak>? screens = null)
    {
        var gen = new LogGenerator(ctx);
        return Fingerprint(Enumerable.Range(0, hours).Select(h => gen.GenerateHour(H0.AddHours(h), clock(), screens: screens)).ToList());
    }

    private static readonly IReadOnlyList<ScreenBreak> Reserved = new[]
    {
        new ScreenBreak(Pub15, "PUB15", "Ecran :15", 15 * 60_000, 95_000),
        new ScreenBreak(Pub45, "PUB45", "Ecran :45", 45 * 60_000, 80_000),
    };

    /// <summary>
    /// Sequences et remplissages sans habillage, remplissage a source unique : meme graine, meme LOG qu'avant le correctif. Empreintes calculees
    /// sur origin/main bf9a2fe (graines 11, 23, 37 ; 24 heures chacune ; horloges musique seule, blocs avec ecrans, remplissage sur une categorie).
    /// </summary>
    [Theory]
    [InlineData("FLUX-MUSIQUE", 11, "393E3049287F6CFF")]
    [InlineData("FLUX-MUSIQUE", 23, "06C92870391A604F")]
    [InlineData("FLUX-MUSIQUE", 37, "DF4B5ED1B1779C0D")]
    [InlineData("MUSIQUE", 11, "684931B55CB59313")]
    [InlineData("MUSIQUE", 23, "52A6A3A419E0BDF2")]
    [InlineData("MUSIQUE", 37, "026EC4067BE050D3")]
    [InlineData("SOURCE-UNIQUE", 11, "FB183C22C4B53437")]
    [InlineData("SOURCE-UNIQUE", 23, "17A033734B37BFC8")]
    [InlineData("SOURCE-UNIQUE", 37, "9DDF84C729F9FC6B")]
    [InlineData("STANDARD", 11, "D5CF4FBC5F7017CA")]
    [InlineData("STANDARD", 23, "D3072F636CECD7B0")]
    [InlineData("STANDARD", 37, "97502ABDD4AFB698")]
    public void A_sequence_without_imaging_and_a_single_source_fill_draw_exactly_as_before(string clock, int seed, string expected)
    {
        string actual = clock switch
        {
            // Horloge du constat, sequence sans jingle de flux (pop, rock, electro) : trois sources musicales, ecrans integres.
            "FLUX-MUSIQUE" => Hours(Context(seed, ScreenHours(H0, 24)), () => FluxClock(MusicOnly)),
            // Station realiste des rejeux : sequence musicale a trois sources, ecrans reserves par leurs evenements.
            "MUSIQUE" => Hours(AirHourScenario.Context(seed), AirHourScenario.MusicOnly, screens: Reserved),
            // Remplissage sur sa propre source (une seule categorie), reperes souples et jingles fixes de l'horloge.
            "SOURCE-UNIQUE" => Hours(Context(seed), () => Clock("UNIQUE", Marker(0, 0, 1), Pick(1, Src(category: Tops), "Top"), Fill(2, Src(category: Pop), untilMs: 870_000),
                Pick(3, Src(category: Flux), "Jingle"), Fill(4, Src(category: Rock)), Marker(5, 2_700_000, 2), Pick(6, Src(category: Flux), "Jingle"), Fill(7, Src(category: Electro)))),
            "STANDARD" => Hours(SchedulingTestData.Context(StandardLibrary(140), Rules(), seed, categories: null), () => StandardClock(9_999, Src(category: 1)), 12),
            _ => throw new ArgumentOutOfRangeException(nameof(clock)),
        };
        _out.WriteLine($"{clock} graine {seed} : {actual}");
        actual.Should().Be(expected, "meme graine, meme LOG : une sequence sans habillage tire comme avant");
    }

    private static List<Candidate> StandardLibrary(int n)
    {
        var list = SchedulingTestData.Library(n);
        list.Add(Cand(9_999, "", "Jingle station", 5, category: 99, kind: ItemKind.Jingle));
        return list;
    }
}
