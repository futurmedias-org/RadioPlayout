using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Health;
using Radio.Server.Data;
using Xunit;
using Xunit.Abstractions;

namespace Radio.Server.Tests.Health;

/// <summary>
/// Bouche-trous et reprise de secours (complements ADR-0011 / ADR-0015 du 2026-09-29) sur SQLite, avec une mediatheque qui reproduit
/// une station en exploitation (fin septembre) : « Bed » instrumentaux a -15 dB dans « 2 HABILLAGE POUR VT », emissions parlees d'une heure (Other),
/// COMBLAGES (categorie de nature Pub, ~41 s), musique de l'heure, Classiques, categories hors antenne « Z_ » et « > ».
/// Les elements jamais diffuses (beds, emissions) sont en tete de l'ordre « moins recemment diffuse » : c'est ce qui les faisait choisir.
/// </summary>
public sealed class AirFillServiceTests : IDisposable
{
    // Lundi 28/09/2026 18:20:20 a Paris : trou de 39:40 avant l'heure fixe de 19:00 (17:00 UTC).
    private static readonly DateTime Hour = new(2026, 9, 28, 16, 0, 0, DateTimeKind.Utc);
    private static readonly DateTime Top = Hour.AddHours(1);
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly int _stationId;
    private readonly Dictionary<string, int> _cat = new();
    private readonly Dictionary<string, List<long>> _items = new();
    private readonly Playlist _playlist = new();
    private readonly ITestOutputHelper _out;

    public AirFillServiceTests(ITestOutputHelper output)
    {
        _out = output;
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
        Category Cat(string code, string name, ItemKind kind) { var c = new Category { StationId = st.Id, Code = code, Name = name, Kind = kind }; db.Categories.Add(c); return c; }
        var cats = new[]
        {
            Cat("SUPERHIT", "2 Superhit", ItemKind.Music), Cat("CLASSIQUES", "5 Classiques", ItemKind.Music), Cat("HOUSE", "HOUSE", ItemKind.Music),
            Cat("HABILLAGE_VT", "2 HABILLAGE POUR VT", ItemKind.Jingle), Cat("EMISSIONS", "EMISSIONS", ItemKind.Other),
            Cat("COMBLAGES", "COMBLAGES", ItemKind.Ad), Cat("Z_HORS_DIFFUSION_COMBLAGE", "Z_HORS_DIFFUSION_COMBLAGE", ItemKind.Music),
            Cat("ARCHIVES", "> ARCHIVES", ItemKind.Music),
        };
        db.SaveChanges();
        foreach (var c in cats) _cat[c.Code] = c.Id;

        int n = 0;
        void Add(string cat, ItemKind kind, string title, int seconds, DateTime? lastPlayed = null)
        {
            string path = $"/srv/audio/{n++:D4}.mp3";
            var m = new MediaItem
            {
                StationId = st.Id,
                CategoryId = _cat[cat],
                Kind = kind,
                FilePath = path,
                FilePathHash = RadioDbContext.HashPath(path),
                Title = title,
                Artist = $"Artiste {n:D4}",
                DurationMs = seconds * 1000,
                SearchText = "x",
                LastPlayedAt = lastPlayed,
            };
            db.MediaItems.Add(m);
            db.SaveChanges();
            (_items.TryGetValue(cat, out var l) ? l : _items[cat] = new List<long>()).Add(m.Id);
        }
        // Jamais diffuses : en tete de l'ordre « moins recemment diffuse » (ce qui les faisait choisir sur le staging).
        for (int i = 0; i < 12; i++) Add("HABILLAGE_VT", ItemKind.Bed, $"Bed - CUT {i:D3} CAGE (reggaeton) -15db", 20 + i * 4);
        Add("EMISSIONS", ItemKind.Other, "LA VOYANCE EM01P2", 58 * 60);
        Add("EMISSIONS", ItemKind.Other, "LA VOYANCE EM03P1", 60 * 60);
        Add("EMISSIONS", ItemKind.Other, "CHRONIQUE", 5 * 60);
        for (int i = 0; i < 40; i++) Add("COMBLAGES", ItemKind.Ad, $"COMBLAGE {i:D2}", 35 + i % 13);
        // Musique : deja diffusee il y a plus de 4 h (hors de toutes les separations).
        var old = Hour.AddHours(-10);
        for (int i = 0; i < 30; i++) Add("SUPERHIT", ItemKind.Music, $"Superhit {i:D2}", 180 + i * 2, old.AddMinutes(i));
        Add("SUPERHIT", ItemKind.Music, "Superhit extended mix", 9 * 60, old);
        for (int i = 0; i < 20; i++) Add("CLASSIQUES", ItemKind.Music, $"Classiques {i:D2}", 200 + i * 2, old.AddMinutes(i));
        for (int i = 0; i < 15; i++) Add("HOUSE", ItemKind.Music, $"House {i:D2}", 240 + i * 4, old.AddMinutes(i));
        for (int i = 0; i < 30; i++) Add("Z_HORS_DIFFUSION_COMBLAGE", ItemKind.Music, $"Hors diffusion {i:D2}", 150 + i * 2);
        for (int i = 0; i < 5; i++) Add("ARCHIVES", ItemKind.Music, $"Archive {i}", 180);
    }

    public void Dispose() => _database.Dispose();

    private RadioDbContext Db() => new(_options);

    private AirFillService Service(int? emergencyCategoryId = null, int seed = 7, DateTime? now = null)
        => new(_stationId, "RADIO", _playlist, Db, new AirFillOptions(emergencyCategoryId, Seed: seed, UtcNow: () => now ?? Hour.AddMinutes(33)));

    private Task SetAsync(Func<string, string> key, string value) => new ServerSettingsStore(Db).SetAsync(key("RADIO"), value);

    private static GapFillRequest Gap(TimeSpan gap) => new(gap, Top - gap, Top);

    private static string HourTimingText(DateTime utc) => TimeZoneInfo.ConvertTimeFromUtc(utc, TimeZoneInfo.FindSystemTimeZoneById("Europe/Paris")).ToString("HH:mm:ss");

    /// <summary>Log de l'heure 18:00 (Paris) : dix Superhit deja planifies de 18:00 a 18:20, comme une heure generee puis chargee.</summary>
    private void LogHourOfPowerRotation()
    {
        using var db = Db();
        var hour = new LogHourRow { StationId = _stationId, HourStartUtc = Hour, State = 1, ClockName = "RADIO" };
        var ids = _items["SUPERHIT"].Take(6).ToList();
        for (int i = 0; i < ids.Count; i++)
            hour.Entries.Add(new LogEntryRow { StationId = _stationId, Position = i, MediaItemId = ids[i], Kind = ItemKind.Music, Title = $"Superhit {i:D2}", FilePath = "/x", ScheduledAtUtc = Hour.AddMinutes(3 * i), AirLengthMs = 180_000 });
        hour.Entries.Add(new LogEntryRow { StationId = _stationId, Position = ids.Count, MediaItemId = _items["HABILLAGE_VT"][0], Kind = ItemKind.Bed, Title = "Bed", FilePath = "/x", ScheduledAtUtc = Hour.AddMinutes(19), AirLengthMs = 20_000 });
        db.LogHours.Add(hour);
        db.SaveChanges();
    }

    private async Task<Dictionary<long, MediaItem>> ItemsAsync()
    {
        using var db = Db();
        return await db.MediaItems.AsNoTracking().ToDictionaryAsync(m => m.Id);
    }

    private static void ShouldBeMusicOnly(IEnumerable<PlaylistEntry> entries)
    {
        foreach (var e in entries)
        {
            e.Kind.Should().Be(ItemKind.Music, $"« {e.Title} » : que de la musique, jamais un bed, un jingle ou une emission");
            e.AirLength.Should().BeLessThanOrEqualTo(TimeSpan.FromMinutes(7), "jamais d'element long");
        }
    }

    [Fact]
    public async Task Staging_case_1_a_bed_is_never_a_filler_even_when_it_was_never_played()
    {
        LogHourOfPowerRotation();
        foreach (var seconds in new[] { 5, 20, 45, 90 })
        {
            var fill = await Service(seed: seconds).PickGapFillerAsync(Gap(TimeSpan.FromSeconds(seconds)), CancellationToken.None);
            fill.Should().NotBeNull();
            ShouldBeMusicOnly(fill!.Entries);
            fill.Entries.Should().NotContain(e => e.Title.StartsWith("Bed"));
            TimeSpan.FromTicks(fill.Entries.Sum(e => e.AirLength.Ticks)).Should().BeGreaterThanOrEqualTo(TimeSpan.FromSeconds(seconds), "le trou est couvert");
        }
    }

    [Fact]
    public async Task Staging_cases_2_and_3_a_39_minute_gap_gets_several_titles_of_the_hour_music_and_never_a_long_show()
    {
        LogHourOfPowerRotation();
        var gap = new TimeSpan(0, 39, 40);
        var fill = await Service().PickGapFillerAsync(Gap(gap), CancellationToken.None);
        fill.Should().NotBeNull();
        var entries = fill!.Entries;
        var at = Top - gap;
        foreach (var e in entries) { _out.WriteLine($"{HourTimingText(at)}  {e.AirLength:m\\:ss}  {e.Kind,-6} {e.Title}"); at += e.AirLength; }
        _out.WriteLine($"top a {HourTimingText(Top)} : dernier titre coupe apres {(Top - (at - entries[^1].AirLength)):m\\:ss}");
        ShouldBeMusicOnly(entries);
        entries.Should().NotContain(e => e.Title.StartsWith("LA VOYANCE") || e.Title == "CHRONIQUE", "une emission parlee n'est jamais un bouche-trou");
        entries.Count.Should().BeGreaterThanOrEqualTo(10, "39:40 de titres de 3 a 4 min");
        entries.Select(e => e.MediaItemId).Should().OnlyHaveUniqueItems("rotation : jamais deux fois le meme titre");
        var items = await ItemsAsync();
        entries.Should().OnlyContain(e => items[e.MediaItemId!.Value].CategoryId == _cat["SUPERHIT"], "par defaut, la musique de l'heure (categories des lignes Music du log)");
        entries.Select(e => e.MediaItemId!.Value).Should().NotIntersectWith(_items["SUPERHIT"].Take(6), "les titres deja au log de l'heure respectent la separation");
        entries.Should().NotContain(e => e.Title == "Superhit extended mix", "9 min : trop long pour combler");
        var total = TimeSpan.FromTicks(entries.Sum(e => e.AirLength.Ticks));
        total.Should().BeGreaterThanOrEqualTo(gap, "le trou est couvert jusqu'au top");
        (total - entries[^1].AirLength).Should().BeLessThan(gap, "seul le dernier titre passe le top : il sera coupe en fondu par l'heure fixe");
        fill.Source.Should().Be("musique de l'heure : 2 Superhit");
    }

    [Fact]
    public async Task A_short_gap_takes_the_configured_short_filler_category_at_the_closest_length()
    {
        using (var db = Db()) { db.RotationRules.Add(new RotationRules { StationId = _stationId, RandomWindowPercent = 100 }); db.SaveChanges(); }
        await SetAsync(ServerSettingsStore.FillerShortKey, "comblages");
        var service = Service();
        var fill = await service.PickGapFillerAsync(Gap(TimeSpan.FromSeconds(20)), CancellationToken.None);
        fill!.Entries.Should().ContainSingle();
        fill.Entries[0].Title.Should().StartWith("COMBLAGE", "comblage configure : sa nature (Pub) est acceptee parce qu'il est configure");
        fill.Entries[0].AirLength.Should().Be(TimeSpan.FromSeconds(35), "au plus juste : le plus court qui couvre les 20 s");
        fill.Source.Should().Be("catégorie COMBLAGES");

        // 50 s : aucun comblage ne couvre seul le trou (35 a 47 s) : deux comblages enchaines, le second au plus juste.
        var two = await service.PickGapFillerAsync(Gap(TimeSpan.FromSeconds(50)), CancellationToken.None);
        two!.Entries.Should().HaveCount(2).And.OnlyContain(e => e.Title.StartsWith("COMBLAGE"));
        TimeSpan.FromTicks(two.Entries.Sum(e => e.AirLength.Ticks)).Should().BeGreaterThanOrEqualTo(TimeSpan.FromSeconds(50));

        // Un trou de plus de 60 s ne prend pas les comblages : la musique (ici toute la musique, l'heure n'a ni log ni horloge).
        var longer = await service.PickGapFillerAsync(Gap(TimeSpan.FromSeconds(150)), CancellationToken.None);
        longer!.Entries.Should().ContainSingle().Which.Kind.Should().Be(ItemKind.Music);
        longer.Source.Should().Be("toute la musique");
    }

    [Fact]
    public async Task Without_a_log_the_hour_music_comes_from_the_clock_of_the_hour()
    {
        using (var db = Db())
        {
            var clock = new Clock { StationId = _stationId, Code = "FLUX", Name = "Flux electro" };
            clock.Slots.Add(new ClockSlot { Position = 0, Kind = ClockSlotKind.Item, MediaItemId = _items["HABILLAGE_VT"][0] });
            clock.Slots.Add(new ClockSlot { Position = 1, Kind = ClockSlotKind.Pick, Source = new PickSource { CategoryId = _cat["HOUSE"] } });
            clock.Slots.Add(new ClockSlot { Position = 2, Kind = ClockSlotKind.Pick, Source = new PickSource { CategoryId = _cat["HABILLAGE_VT"] } });
            db.Clocks.Add(clock);
            db.SaveChanges();
            for (int d = 0; d < 7; d++) for (int h = 0; h < 24; h++) db.GridAssignments.Add(new GridAssignment { StationId = _stationId, DayOfWeek = d, Hour = h, ClockId = clock.Id });
            db.SaveChanges();
        }
        var fill = await Service().PickGapFillerAsync(Gap(TimeSpan.FromMinutes(12)), CancellationToken.None);
        var items = await ItemsAsync();
        fill!.Entries.Should().OnlyContain(e => items[e.MediaItemId!.Value].CategoryId == _cat["HOUSE"], "la categorie musicale des creneaux de l'horloge ; l'habillage n'en est pas une");
        fill.Source.Should().Be("musique de l'heure : HOUSE");
    }

    [Fact]
    public async Task Rotation_is_respected_titles_played_recently_are_not_taken_and_the_next_source_completes()
    {
        await SetAsync(ServerSettingsStore.FillerLongKey, "CLASSIQUES");
        var classiques = _items["CLASSIQUES"];
        using (var db = Db())
        {
            // 18 Classiques sur 20 passes dans les deux dernieres heures (as-run) : seuls deux restent dans les regles (separation 3 h par defaut).
            for (int i = 0; i < 18; i++)
                db.AsRun.Add(new AsRunEntry { StationId = _stationId, MediaItemId = classiques[i], Kind = ItemKind.Music, Title = $"Classiques {i:D2}", StartedAtUtc = Hour.AddMinutes(-100 + i * 5), ClientKey = $"k{i}" });
            db.SaveChanges();
        }
        var fill = await Service().PickGapFillerAsync(Gap(TimeSpan.FromMinutes(12)), CancellationToken.None);
        var ids = fill!.Entries.Select(e => e.MediaItemId!.Value).ToList();
        ids.Should().NotIntersectWith(classiques.Take(18), "un titre passe il y a moins de 3 h ne revient pas en bouche-trou");
        ids.Should().Contain(classiques[18]).And.Contain(classiques[19]);
        ids.Should().OnlyHaveUniqueItems();
        ShouldBeMusicOnly(fill.Entries);
        fill.Source.Should().Be("catégorie 5 Classiques + toute la musique", "la categorie configuree epuisee, la suite vient de la musique");
    }

    [Fact]
    public async Task Settings_are_read_on_each_request_without_restarting()
    {
        LogHourOfPowerRotation();
        var service = Service();
        var items = await ItemsAsync();
        int CategoryOf(GapFill? f) => items[f!.Entries[0].MediaItemId!.Value].CategoryId!.Value;

        CategoryOf(await service.PickGapFillerAsync(Gap(TimeSpan.FromMinutes(3)), CancellationToken.None)).Should().Be(_cat["SUPERHIT"], "defaut : musique de l'heure");
        await SetAsync(ServerSettingsStore.FillerLongKey, "CLASSIQUES");
        CategoryOf(await service.PickGapFillerAsync(Gap(TimeSpan.FromMinutes(3)), CancellationToken.None)).Should().Be(_cat["CLASSIQUES"], "reglage pris a chaud");
        await SetAsync(ServerSettingsStore.FillerLongKey, "Z_HORS_DIFFUSION_COMBLAGE");
        CategoryOf(await service.PickGapFillerAsync(Gap(TimeSpan.FromMinutes(3)), CancellationToken.None)).Should().Be(_cat["Z_HORS_DIFFUSION_COMBLAGE"], "une categorie « Z_ » configuree explicitement est tiree");
        (await new ServerSettingsStore(Db).RemoveAsync(ServerSettingsStore.FillerLongKey("RADIO"))).Should().BeTrue();
        CategoryOf(await service.PickGapFillerAsync(Gap(TimeSpan.FromMinutes(3)), CancellationToken.None)).Should().Be(_cat["SUPERHIT"], "retour au defaut");
    }

    [Fact]
    public async Task Pending_playlist_lines_are_never_picked_again()
    {
        await SetAsync(ServerSettingsStore.FillerLongKey, "CLASSIQUES");
        using (var db = Db())
            foreach (var m in await db.MediaItems.AsNoTracking().Where(m => m.CategoryId == _cat["CLASSIQUES"]).OrderBy(m => m.Id).Take(19).ToListAsync())
                _playlist.Append(Radio.Server.Core.PlaylistStore.FromMedia(m));
        var fill = await Service().PickGapFillerAsync(Gap(TimeSpan.FromMinutes(3)), CancellationToken.None);
        fill!.Entries[0].MediaItemId.Should().Be(_items["CLASSIQUES"][19], "les 19 autres Classiques attendent deja dans la playlist");
    }

    [Fact]
    public async Task Emergency_fill_after_a_silence_is_music_only_and_never_a_bed_a_show_or_an_off_air_category()
    {
        var service = Service();
        int n = await service.EmergencyFillAsync(5, CancellationToken.None);
        n.Should().Be(5);
        var entries = _playlist.Snapshot();
        entries.Should().HaveCount(5);
        ShouldBeMusicOnly(entries);
        var items = await ItemsAsync();
        entries.Should().NotContain(e => items[e.MediaItemId!.Value].CategoryId == _cat["Z_HORS_DIFFUSION_COMBLAGE"] || items[e.MediaItemId!.Value].CategoryId == _cat["ARCHIVES"],
            "« Z_ » et « > » ne sont jamais tires par defaut, meme jamais diffuses");
        entries.Should().OnlyContain(e => e.Note == "secours : toute la musique");
        entries.Select(e => e.MediaItemId).Should().OnlyHaveUniqueItems();
    }

    [Fact]
    public async Task Emergency_fill_uses_the_emergency_category_and_the_launch_option_wins_over_the_setting()
    {
        await SetAsync(ServerSettingsStore.EmergencyCategoryKey, "CLASSIQUES");
        var items = await ItemsAsync();
        (await Service().EmergencyFillAsync(3, CancellationToken.None)).Should().Be(3);
        _playlist.Snapshot().Should().OnlyContain(e => items[e.MediaItemId!.Value].CategoryId == _cat["CLASSIQUES"]);
        _playlist.Snapshot()[0].Note.Should().Be("secours : catégorie de secours 5 Classiques");

        _playlist.Clear();
        (await Service(emergencyCategoryId: _cat["HOUSE"]).EmergencyFillAsync(3, CancellationToken.None)).Should().Be(3);
        _playlist.Snapshot().Should().OnlyContain(e => items[e.MediaItemId!.Value].CategoryId == _cat["HOUSE"], "--emergency-category l'emporte sur le reglage");

        // Secours configure sur une categorie d'emissions : jamais d'emission, la suite vient de la musique.
        _playlist.Clear();
        await SetAsync(ServerSettingsStore.EmergencyCategoryKey, "EMISSIONS");
        (await Service().EmergencyFillAsync(2, CancellationToken.None)).Should().Be(2);
        ShouldBeMusicOnly(_playlist.Snapshot());
    }

    [Fact]
    public async Task Emergency_fill_takes_titles_that_are_also_in_the_emergency_category_but_never_one_filed_off_air()
    {
        // Categories secondaires : des titres HOUSE aussi dans CLASSIQUES entrent dans le secours ; des titres « Z_ » ajoutes a
        // CLASSIQUES n'en sortent jamais, alors que, jamais diffuses, ils seraient en tete de l'ordre.
        var house = _items["HOUSE"].Take(5).ToList();
        var offAir = _items["Z_HORS_DIFFUSION_COMBLAGE"].Take(5).ToList();
        using (var db = Db())
        {
            foreach (long id in house.Concat(offAir)) db.MediaItemCategories.Add(new MediaItemCategory { MediaItemId = id, CategoryId = _cat["CLASSIQUES"] });
            db.SaveChanges();
        }
        await SetAsync(ServerSettingsStore.EmergencyCategoryKey, "CLASSIQUES");
        (await Service().EmergencyFillAsync(25, CancellationToken.None)).Should().Be(25);
        var picked = _playlist.Snapshot().Select(e => e.MediaItemId!.Value).ToList();
        picked.Should().NotIntersectWith(offAir, "un titre range hors antenne n'en ressort pas par une categorie secondaire");
        picked.Should().Contain(id => house.Contains(id), "un titre aussi dans la categorie de secours en fait partie");
        picked.Should().OnlyContain(id => _items["CLASSIQUES"].Contains(id) || house.Contains(id));
        _playlist.Snapshot().Should().OnlyContain(e => e.Note == "secours : catégorie de secours 5 Classiques");
    }

    [Theory]
    [InlineData("Z_HORS_DIFFUSION_COMBLAGE", true)]
    [InlineData("Z HORS DIFFUSION", true)]
    [InlineData("ZZ Archives", true)]
    [InlineData("> CORBEILLE", true)]
    [InlineData(">Archives", true)]
    [InlineData("Zouk", false)]
    [InlineData("ZOUK", false)]
    [InlineData("2 Superhit", false)]
    [InlineData("", false)]
    public void Off_air_category_names_follow_the_mairlist_convention(string name, bool offAir)
        => AirFillSettings.IsOffAirName(name).Should().Be(offAir);
}
