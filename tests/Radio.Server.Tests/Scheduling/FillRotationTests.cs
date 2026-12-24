using FluentAssertions;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using Xunit.Abstractions;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Finir un bloc ne fait pas revenir les memes titres (complement ADR-0011 du 2026-11-05) : une station aux blocs de 14:30 ou la quatrieme place tombe vers la
/// 9e minute, et dont la categorie de cette place n'a que quelques titres assez longs pour finir le bloc d'un coup. Sur 14 jours, aucun d'eux ne passe hors de son tour.
/// </summary>
public sealed class FillRotationTests
{
    private const int Hot = 1, Current = 2, Recurrent = 3, Gold = 4, Jingles = 10;

    private static readonly DateTime H0 = new(2026, 9, 28, 6, 0, 0, DateTimeKind.Utc);

    private readonly ITestOutputHelper _output;

    public FillRotationTests(ITestOutputHelper output) => _output = output;

    private static Candidate Item(long id, ItemKind kind, int category, int durationMs)
    {
        string artist = kind == ItemKind.Music ? $"Artiste {id:D4}" : "";
        string title = $"Element {id:D4}";
        var cues = new CuePointsDto(0, durationMs, null, null, null, null, null, 0);
        return new Candidate
        {
            Id = id,
            Kind = kind,
            Title = title,
            Artist = artist,
            TitleKey = Keys.Title(artist, title),
            ArtistKey = Keys.Artist(artist),
            AlbumKey = "",
            FilePath = $"sim:{id}",
            DurationMs = durationMs,
            Cues = cues,
            AirLengthMs = Candidate.AirLength(cues, durationMs),
            FadeOutMs = 3000,
            CategoryId = category,
            Energy = 5,
        };
    }

    /// <summary>Titres de 2:40 a 3:40 ; la categorie Recurrent a en plus six titres de 5 minutes et quelques, les seuls qui finissent le bloc depuis la 9e minute.</summary>
    private static List<Candidate> Library()
    {
        var rng = new Random(5);
        var list = new List<Candidate>();
        long id = 1;
        foreach (var (category, count) in new[] { (Hot, 56), (Current, 110), (Recurrent, 255), (Gold, 280) })
            for (int i = 0; i < count; i++) list.Add(Item(id++, ItemKind.Music, category, 160_000 + rng.Next(60_000)));
        for (int i = 0; i < 6; i++) list.Add(Item(id++, ItemKind.Music, Recurrent, 300_000 + i * 8_000));
        for (int i = 0; i < 60; i++) list.Add(Item(id++, ItemKind.Jingle, Jingles, 3_000 + rng.Next(5_000)));
        return list;
    }

    private static MusicTemplate Sequence()
    {
        int[] order = { Hot, Jingles, Current, Jingles, Hot, Jingles, Recurrent, Jingles, Gold, Jingles };
        var template = new MusicTemplate { Id = 1, StationId = 1, Code = "SEQ", Name = "SEQ" };
        for (int block = 1; block <= 3; block++)
            for (int i = 0; i < order.Length; i++)
                template.Slots.Add(new MusicTemplateSlot { Position = (block - 1) * order.Length + i, Block = block, Source = Src(category: order[i]), Label = $"cat {order[i]}" });
        return template;
    }

    private static ClockSlot TemplateFill(int position, int? untilMs) => new()
    {
        Id = 100 + position,
        Position = position,
        Block = position + 1,
        Kind = ClockSlotKind.Fill,
        Source = new PickSource(),
        MusicTemplateId = 1,
        FillUntilMs = untilMs,
    };

    [Fact]
    public void A_title_that_fits_the_end_of_a_block_does_not_come_back_out_of_turn()
    {
        var library = Library();
        var byId = library.ToDictionary(c => c.Id);
        var template = Sequence();
        var gen = new LogGenerator(Context(library, Rules(artist: 120, title: 180, album: 0, tol: 30), 11, templates: new Dictionary<int, MusicTemplate> { [1] = template },
            catRules: new Dictionary<int, CategoryRule> { [Jingles] = new() { CategoryId = Jingles, TitleSeparationMin = 0, ArtistSeparationMin = 0 } }));
        var clock = Clock("BLOCS", TemplateFill(0, 870_000), TemplateFill(1, 2_660_000), TemplateFill(2, null));

        var plays = new Dictionary<long, int>();
        int hours = 14 * 24, late = 0;
        for (int h = 0; h < hours; h++)
        {
            var plan = gen.GenerateHour(H0.AddHours(h), clock);
            if (Math.Abs(plan.DeltaMs) > 30_000) late++;
            foreach (var e in plan.Entries)
                if (e.MediaItemId is { } id && byId[id].CategoryId == Recurrent) plays[id] = plays.GetValueOrDefault(id) + 1;
        }

        double mean = plays.Values.Average();
        int max = plays.Values.Max();
        int longMax = plays.Where(p => byId[p.Key].AirLengthMs >= 290_000).Select(p => p.Value).DefaultIfEmpty(0).Max();
        _output.WriteLine($"Recurrent : {plays.Count} titres, {plays.Values.Sum()} passages, moyenne {mean:0.0}, maximum {max}, titres longs {longMax}, heures hors tolerance {late}");
        late.Should().Be(0, "la precision de l'heure ne change pas");
        plays.Count.Should().BeGreaterThan(200, "toute la categorie tourne");
        max.Should().BeLessThanOrEqualTo((int)Math.Ceiling(mean * 3) + 2, "aucun titre ne passe hors de son tour, meme quand sa duree tombe juste");
    }
}
