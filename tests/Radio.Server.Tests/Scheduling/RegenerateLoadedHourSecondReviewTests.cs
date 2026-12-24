using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using Xunit.Abstractions;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// « Régénérer la suite » : cas de la seconde relecture (sondes P1 a P7). Principe : l'antenne d'abord. La suite tiree tombe juste
/// avant la ligne gardee qui l'arrete, sinon rien n'est remplace et le refus dit quoi faire. Ligne d'une autre heure ou ligne deja passee au milieu
/// de l'heure : la suite s'arrete devant la premiere ligne a venir qui suit. Spot ou info : jamais perdu, jamais diffuse deux fois. Heure qui joue
/// avant son heure (chargee « en suivant ») : refus.
/// </summary>
public sealed class RegenerateLoadedHourSecondReviewTests : IDisposable
{
    private readonly ITestOutputHelper _out;
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly int _stationId;
    private readonly int _musicCat;
    private readonly long _jingle;
    private readonly long _spot;

    public RegenerateLoadedHourSecondReviewTests(ITestOutputHelper output)
    {
        _out = output;
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
        var mus = new Category { StationId = st.Id, Code = "MUS", Name = "Musique", Kind = ItemKind.Music };
        var jin = new Category { StationId = st.Id, Code = "JIN", Name = "Jingles", Kind = ItemKind.Jingle };
        db.Categories.AddRange(mus, jin);
        db.SaveChanges();
        _musicCat = mus.Id;
        for (int i = 0; i < 400; i++)
        {
            int sec = 180 + (i * 7) % 61;
            string path = $"/m/{i:D6}.flac";
            db.MediaItems.Add(new MediaItem
            {
                StationId = st.Id,
                CategoryId = mus.Id,
                Kind = ItemKind.Music,
                FilePath = path,
                FilePathHash = RadioDbContext.HashPath(path),
                Title = $"Titre {i:D4}",
                Artist = $"Artiste {i % 60:D3}",
                Album = $"Album {i / 12}",
                Energy = 1 + i % 10,
                DurationMs = sec * 1000,
                AutoCueOutMs = sec * 1000,
                AutoSegueMs = sec * 1000 - 4000,
                SearchText = "x",
            });
        }
        var j = new MediaItem { StationId = st.Id, CategoryId = jin.Id, Kind = ItemKind.Jingle, FilePath = "/j/0.wav", FilePathHash = RadioDbContext.HashPath("/j/0.wav"), Title = "Jingle 0", Artist = "", DurationMs = 8000, SearchText = "j" };
        var spot = new MediaItem { StationId = st.Id, Kind = ItemKind.Ad, FilePath = "/p/spot.wav", FilePathHash = RadioDbContext.HashPath("/p/spot.wav"), Title = "Spot Garage", Artist = "", DurationMs = 30_000, AutoCueOutMs = 30_000, SearchText = "spot" };
        db.MediaItems.AddRange(j, spot);
        db.SaveChanges();
        _jingle = j.Id;
        _spot = spot.Id;
    }

    public void Dispose() => _database.Dispose();
    private RadioDbContext Db() => new(_options);

    private static Task<LoadedHourRegenerationDto> Regen(LogLoader loader, int station, PlaylistStore store, DateTime hour, DateTime now, bool confirmed, int? seed = null)
        => loader.RegenerateLoadedHourAsync(station, store, hour, () => now, confirmed, null, "steven", null, seed);

    private PickSourceDto None => new(null, null, null, null, null, null, null, null);
    private PickSourceDto Music => new(_musicCat, null, null, null, null, null, null, null);

    /// <summary>Heures T0 et T0+1 generees (horloge par defaut, ou celle donnee) et chargees dans la playlist du serveur.</summary>
    private async Task<(PlaylistStore Store, LogLoader Loader, DurableWriter Writer)> OnAirAsync(Func<SchedulingService, Task>? clock = null)
    {
        var svc = new SchedulingService(Db);
        await svc.CreateDefaultProgrammingAsync(_stationId);
        if (clock is not null) await clock(svc);
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 1));
        var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(Db, scheduling: svc);
        await loader.LoadDueHoursAsync(_stationId, store, T0, TimeSpan.FromMinutes(5));
        await loader.LoadNextHourAsync(_stationId, store, T0.AddMinutes(10));
        return (store, loader, writer);
    }

    private async Task UseClock(SchedulingService svc, params ClockSlotDto[] slots)
    {
        var c = await svc.SaveClockAsync(new ClockDto(0, _stationId, "TEST", "Horloge de test", null, null, slots));
        var cells = new List<GridAssignmentDto>();
        for (int d = 0; d < 7; d++) for (int h = 0; h < 24; h++) cells.Add(new GridAssignmentDto(d, h, c.Id));
        await svc.SetGridAsync(_stationId, cells);
    }

    /// <summary>L'antenne joue la ligne de l'heure T0 prevue a <paramref name="at"/>, partie <paramref name="early"/> plus tot ; les precedentes sont jouees.</summary>
    private static PlaylistEntry AirAt(PlaylistStore store, DateTime at, TimeSpan? early = null)
    {
        PlaylistEntry? playing = null;
        store.Playlist.Mutate(list =>
        {
            var hour = list.Where(e => e.LogHourUtc == T0).ToList();
            int k = hour.FindLastIndex(e => e.ScheduledAtUtc <= at);
            for (int i = 0; i < k; i++) { hour[i].Status = EntryStatus.Played; hour[i].StartedAtUtc = hour[i].ScheduledAtUtc; hour[i].EndedAtUtc = hour[i].ScheduledAtUtc + hour[i].AirLength; }
            playing = hour[k];
            playing.Status = EntryStatus.Playing;
            playing.StartedAtUtc = playing.ScheduledAtUtc - (early ?? TimeSpan.Zero);
        });
        return playing!;
    }

    private static DateTime ProjectedEnd(PlaylistStore store, DateTime hour, DateTime now)
    {
        var list = store.Playlist.Snapshot();
        var starts = LoadedHourTail.ProjectStarts(list, now);
        var last = list.Last(e => e.LogHourUtc == hour && e.IsPending);
        return starts[last.Id] + last.AirLength;
    }

    private static DateTime StartOf(PlaylistStore store, long id, DateTime now) => LoadedHourTail.ProjectStarts(store.Playlist.Snapshot(), now)[id];

    private static void Retouch(PlaylistStore store, PlaylistEntry e) => store.Playlist.UpdateCues(e.Id, e.Cues with { CueInMs = e.Cues.CueInMs + 200 }).Should().BeTrue();

    private static string Ids(PlaylistStore store) => string.Join(",", store.Playlist.Snapshot().Select(e => $"{e.Id}:{e.Status}"));

    private void Dump(PlaylistStore store, DateTime now, string title)
    {
        var list = store.Playlist.Snapshot();
        var starts = LoadedHourTail.ProjectStarts(list, now);
        _out.WriteLine($"--- {title}");
        foreach (var e in list.Take(60))
            _out.WriteLine($"{e.Id,5} {e.LogHourUtc:HH} {e.Status,-8} {e.Kind,-9} {e.Timing,-6} {(starts.TryGetValue(e.Id, out var s) ? s.ToString("HH:mm:ss") : (e.StartedAtUtc?.ToString("HH:mm:ss") ?? "")),8} {e.AirLength:mm\\:ss} {e.Title}");
    }

    // ---------------------------------------------------------------- P1 : creneaux « Tirage » sans remplissage : jamais de debordement sur la ligne gardee

    /// <summary>
    /// Horloge de quinze creneaux « Tirage » puis un remplissage : la suite ne peut pas s'ajuster au temps qui la separe de la ligne gardee. Ou bien
    /// elle tombe juste (la ligne gardee garde son heure a 15 s pres), ou bien rien n'est remplace et le refus le dit.
    /// </summary>
    [Theory]
    [InlineData(1)]
    [InlineData(2)]
    [InlineData(3)]
    [InlineData(4)]
    public async Task Pick_slots_never_push_the_kept_line_the_rest_fits_before_it_or_nothing_is_replaced(int seed)
    {
        var (store, loader, writer) = await OnAirAsync(async svc =>
        {
            var slots = new List<ClockSlotDto> { new(0, 0, ClockSlotKind.Marker, null, 0, 1, null, null, None, null, null), new(0, 1, ClockSlotKind.Item, "Jingle", 0, 0, _jingle, null, None, null, null) };
            for (int i = 0; i < 15; i++) slots.Add(new ClockSlotDto(0, 2 + i, ClockSlotKind.Pick, "Hit", 0, 0, null, null, Music, null, null));
            slots.Add(new ClockSlotDto(0, 17, ClockSlotKind.Fill, "Musique", 0, 0, null, null, Music, null, null));
            await UseClock(svc, slots.ToArray());
        });
        await using var _ = writer;
        AirAt(store, T0.AddMinutes(7));
        var now = T0.AddMinutes(7).AddSeconds(5);
        var pending = store.Playlist.Snapshot().Where(e => e.LogHourUtc == T0 && e.IsPending).ToList();
        var stop = pending[5];
        Retouch(store, stop);
        var stopBefore = StartOf(store, stop.Id, now);
        var before = Ids(store);
        var res = await Regen(loader, _stationId, store, T0, now, true, seed);
        Dump(store, now, $"graine {seed} : {(res.Applied ? "remplacée" : res.Refusal)}");
        if (res.Applied)
        {
            res.UntilUtc.Should().Be(stopBefore);
            (StartOf(store, stop.Id, now) - stopBefore).Duration().Should().BeLessThan(TimeSpan.FromSeconds(15), "la ligne gardée garde son heure");
        }
        else
        {
            res.Refusal.Should().Contain("rien n'a été remplacé").And.Contain(stop.Title);
            Ids(store).Should().Be(before, "un refus ne touche à rien");
        }
    }

    // ---------------------------------------------------------------- P2 : une ligne de l'heure suivante deplacee au milieu de l'heure

    /// <summary>Un titre de l'heure suivante glisse au milieu de l'heure : la suite s'arrete devant lui, la fin de l'heure et ses reperes ne bougent pas.</summary>
    [Fact]
    public async Task A_line_of_the_next_hour_moved_into_the_middle_stops_the_rest_and_the_hour_keeps_its_end()
    {
        var (store, loader, writer) = await OnAirAsync();
        await using var _ = writer;
        AirAt(store, T0.AddMinutes(7));
        var now = T0.AddMinutes(7).AddSeconds(5);
        var list = store.Playlist.Snapshot().ToList();
        var nextHourLine = list.First(e => e.LogHourUtc == T0.AddHours(1) && e.Kind == ItemKind.Music);
        var pending = list.Where(e => e.LogHourUtc == T0 && e.IsPending).ToList();
        store.Playlist.Move(nextHourLine.Id, list.FindIndex(e => e.Id == pending[6].Id)).Should().BeTrue();
        var endBefore = ProjectedEnd(store, T0, now);
        int jinglesBefore = store.Playlist.Snapshot().Count(e => e.LogHourUtc == T0 && e.Kind == ItemKind.Jingle && e.IsPending);
        var moved = StartOf(store, nextHourLine.Id, now);

        var res = await Regen(loader, _stationId, store, T0, now, true);
        Dump(store, now, "après");
        res.Applied.Should().BeTrue(res.Refusal);
        res.UntilUtc.Should().Be(moved, "la suite s'arrête devant le titre de l'heure suivante");
        (ProjectedEnd(store, T0, now) - endBefore).Duration().Should().BeLessThan(TimeSpan.FromSeconds(15), "la fin de l'heure ne bouge pas");
        store.Playlist.Snapshot().Count(e => e.LogHourUtc == T0 && e.Kind == ItemKind.Jingle && e.IsPending).Should().Be(jinglesBefore, "pas de repère tiré deux fois");
    }

    // ---------------------------------------------------------------- P3 : une ligne deja passee au milieu des lignes a venir

    /// <summary>
    /// Une commande a heure fixe executee a son heure alors que les lignes devant elle attendaient encore : la suite s'arrete a la premiere ligne a
    /// venir apres elle ; la fin de l'heure ne bouge pas.
    /// </summary>
    [Fact]
    public async Task A_line_already_done_in_the_middle_stops_the_rest_and_the_hour_keeps_its_end()
    {
        var (store, loader, writer) = await OnAirAsync();
        await using var _ = writer;
        AirAt(store, T0.AddMinutes(7));
        var now = T0.AddMinutes(7).AddSeconds(5);
        var pending = store.Playlist.Snapshot().Where(e => e.LogHourUtc == T0 && e.IsPending).ToList();
        int at = store.Playlist.With(l => l.FindIndex(e => e.Id == pending[6].Id));
        store.Playlist.Mutate(l => l.Insert(at, new PlaylistEntry
        {
            Id = 77_777,
            Kind = ItemKind.Command,
            Title = "Commande",
            FilePath = "command:SET X",
            Status = EntryStatus.Played,
            Origin = EntryOrigin.Log,
            LogHourUtc = T0,
            StartedAtUtc = now,
            EndedAtUtc = now,
            Cues = new CuePointsDto(0, 0, null, null, 0, null, null, 0),
            Timing = EntryTiming.Hard,
            FixedTimeUtc = now,
        }));
        var endBefore = ProjectedEnd(store, T0, now);
        var stopAt = StartOf(store, pending[6].Id, now);

        var res = await Regen(loader, _stationId, store, T0, now, true);
        Dump(store, now, "après");
        res.Applied.Should().BeTrue(res.Refusal);
        res.UntilUtc.Should().Be(stopAt, "la suite s'arrête à la première ligne à venir après la ligne déjà passée");
        (ProjectedEnd(store, T0, now) - endBefore).Duration().Should().BeLessThan(TimeSpan.FromSeconds(15));
        store.Playlist.Snapshot().Should().Contain(e => e.Id == 77_777 && e.Status == EntryStatus.Played, "la ligne déjà passée reste");
    }

    // ---------------------------------------------------------------- P4 : spot remplace, ligne gardee juste apres lui, heure en avance

    /// <summary>
    /// L'heure a 70 s d'avance, une annonce est ajoutee a la main juste apres le spot : le spot fait partie de la suite remplacee ; il est replace
    /// avant l'annonce, une seule fois, ou bien rien n'est remplace.
    /// </summary>
    [Theory]
    [InlineData(1)]
    [InlineData(2)]
    [InlineData(3)]
    [InlineData(4)]
    [InlineData(5)]
    public async Task A_replaced_spot_followed_by_a_kept_line_airs_once_or_nothing_is_replaced(int seed)
    {
        var (store, loader, writer) = await OnAirAsync(svc => UseClock(svc,
            new(0, 0, ClockSlotKind.Marker, null, 0, 1, null, null, None, null, null),
            new(0, 1, ClockSlotKind.Item, "Jingle", 0, 0, _jingle, null, None, null, null),
            new(0, 2, ClockSlotKind.Fill, "Musique", 0, 0, null, null, Music, null, null),
            new(0, 3, ClockSlotKind.Item, "Pub", 0, 0, _spot, null, None, null, null),
            new(0, 4, ClockSlotKind.Marker, null, 20 * 60_000, 2, null, null, None, null, null),
            new(0, 5, ClockSlotKind.Item, "Jingle", 0, 0, _jingle, null, None, null, null),
            new(0, 6, ClockSlotKind.Fill, "Musique", 0, 0, null, null, Music, null, null)));
        await using var _ = writer;
        AirAt(store, T0.AddMinutes(10), early: TimeSpan.FromSeconds(70));
        var now = T0.AddMinutes(10).AddSeconds(5);
        var list = store.Playlist.Snapshot().ToList();
        var spot = list.Single(e => e.LogHourUtc == T0 && e.MediaItemId == _spot);
        spot.IsPending.Should().BeTrue();
        var annonce = store.Playlist.Insert(list.FindIndex(e => e.Id == spot.Id) + 1, new PlaylistEntry
        {
            MediaItemId = _jingle,
            Kind = ItemKind.Jingle,
            Title = "Annonce",
            Artist = "",
            FilePath = "/j/0.wav",
            DurationMs = 15_000,
            Cues = new CuePointsDto(0, 15_000, null, null, null, null, null, 0),
            FadeOutMs = 0,
            Origin = EntryOrigin.Manual,
        });
        var annonceAt = StartOf(store, annonce.Id, now);
        var before = Ids(store);

        var res = await Regen(loader, _stationId, store, T0, now, true, seed);
        Dump(store, now, $"graine {seed} : {(res.Applied ? "remplacée" : res.Refusal)}");
        if (res.Applied)
        {
            res.Replaced.Should().Contain(r => r.PlaylistEntryId == spot.Id, "le spot fait partie de la suite remplacée");
            store.Playlist.Snapshot().Count(e => e.LogHourUtc == T0 && e.MediaItemId == _spot).Should().Be(1, "le spot réservé passe une fois");
            (StartOf(store, annonce.Id, now) - annonceAt).Duration().Should().BeLessThan(TimeSpan.FromSeconds(15), "l'annonce garde son heure");
        }
        else
        {
            res.Refusal.Should().Contain("rien n'a été remplacé");
            Ids(store).Should().Be(before);
        }
    }

    // ---------------------------------------------------------------- P5 : heure en avance, spot deja diffuse avant son heure prevue

    /// <summary>L'heure a 6 minutes d'avance : le spot est deja passe, son heure prevue est apres la reprise ; il ne revient pas dans la suite.</summary>
    [Theory]
    [InlineData(1)]
    [InlineData(2)]
    public async Task A_spot_aired_ahead_of_its_planned_time_is_never_drawn_again(int seed)
    {
        var (store, loader, writer) = await OnAirAsync(svc => UseClock(svc,
            new(0, 0, ClockSlotKind.Marker, null, 0, 1, null, null, None, null, null),
            new(0, 1, ClockSlotKind.Item, "Jingle", 0, 0, _jingle, null, None, null, null),
            new(0, 2, ClockSlotKind.Fill, "Bloc 1", 0, 0, null, null, Music, 15 * 60_000, null),
            new(0, 3, ClockSlotKind.Item, "Pub", 0, 0, _spot, null, None, null, null),
            new(0, 4, ClockSlotKind.Fill, "Bloc 2", 0, 0, null, null, Music, null, null)));
        await using var _ = writer;
        var spot = store.Playlist.Snapshot().Single(e => e.LogHourUtc == T0 && e.MediaItemId == _spot);
        var playing = AirAt(store, spot.ScheduledAtUtc!.Value + spot.AirLength + TimeSpan.FromSeconds(1), early: TimeSpan.FromMinutes(6));
        var now = playing.StartedAtUtc!.Value.AddSeconds(5);
        store.Playlist.Snapshot().Single(e => e.Id == spot.Id).Status.Should().Be(EntryStatus.Played);

        var res = await Regen(loader, _stationId, store, T0, now, true, seed);
        Dump(store, now, $"graine {seed}");
        res.Applied.Should().BeTrue(res.Refusal);
        store.Playlist.Snapshot().Count(e => e.LogHourUtc == T0 && e.MediaItemId == _spot).Should().Be(1, "le spot déjà diffusé ne repasse pas");
    }

    // ---------------------------------------------------------------- P7 : heure chargee « en suivant » et deja a l'antenne, avant son heure

    /// <summary>
    /// A 10:14, l'heure de 13:00 chargee « en suivant » (sans ses heures fixes) joue deja : la regenerer la ramenerait a son top a heure fixe et a ses
    /// reperes (l'antenne attendrait 13:00). Refus clair, rien ne bouge.
    /// </summary>
    [Fact]
    public async Task An_hour_playing_ahead_of_its_time_is_refused_and_nothing_moves()
    {
        var svc = new SchedulingService(Db);
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(4), new GenerationOptions(Seed: 1));
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(Db, scheduling: svc);
        await loader.LoadDueHoursAsync(_stationId, store, T0, TimeSpan.FromMinutes(5));
        AirAt(store, T0.AddMinutes(7));
        var later = T0.AddHours(3);
        var load = await loader.LoadHourAsync(_stationId, store, later, T0.AddMinutes(7), atCurrentTime: false);
        load.Ok.Should().BeTrue(load.Refusal);
        DateTime now = T0.AddMinutes(10).AddSeconds(30);
        store.Playlist.Mutate(l =>
        {
            foreach (var e in l.Where(e => e.Status == EntryStatus.Playing)) { e.Status = EntryStatus.Played; e.EndedAtUtc = now.AddSeconds(-20); }
            var first = l.First(e => e.LogHourUtc == later && e.IsPending);
            first.Status = EntryStatus.Playing; first.StartedAtUtc = now.AddSeconds(-20);
        });
        var before = Ids(store);

        var preview = await Regen(loader, _stationId, store, later, now, false);
        preview.Refusal.Should().Contain("avant son heure").And.Contain("rien n'a été remplacé");
        var res = await Regen(loader, _stationId, store, later, now, true);
        res.Applied.Should().BeFalse();
        res.Refusal.Should().Be(preview.Refusal);
        Ids(store).Should().Be(before, "un refus ne touche à rien");
        store.Playlist.Snapshot().Where(e => e.LogHourUtc == later && e.IsPending).Should().OnlyContain(e => e.Timing == EntryTiming.Normal);
    }

    // ---------------------------------------------------------------- points mineurs de la seconde relecture

    /// <summary>L'horloge est enregistree entre l'apercu et la confirmation : l'apercu n'est plus le bon, rien n'est tire.</summary>
    [Fact]
    public async Task A_clock_saved_between_the_preview_and_the_confirmation_makes_the_preview_stale()
    {
        var (store, loader, writer) = await OnAirAsync();
        await using var _ = writer;
        AirAt(store, T0.AddMinutes(7));
        var now = T0.AddMinutes(7).AddSeconds(5);
        var preview = await Regen(loader, _stationId, store, T0, now, false);
        preview.PreviewToken.Should().NotBeNull(preview.Refusal);
        var svc = new SchedulingService(Db);
        foreach (var clock in await svc.GetClocksAsync(_stationId)) await svc.SaveClockAsync(clock); // memes creneaux, enregistres a nouveau
        var before = Ids(store);
        var res = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => now, true, preview.PreviewToken, "steven");
        res.Applied.Should().BeFalse();
        res.Refusal.Should().Be(LoadedHourRegeneration.PreviewChanged);
        Ids(store).Should().Be(before);
    }

    /// <summary>Un abonne de la playlist qui leve juste apres le remplacement n'empeche ni l'ecriture du log ni la reponse.</summary>
    [Fact]
    public async Task A_playlist_subscriber_that_throws_after_the_replacement_does_not_stop_the_log()
    {
        var (store, loader, writer) = await OnAirAsync();
        await using var _ = writer;
        AirAt(store, T0.AddMinutes(7));
        int version;
        using (var db = Db()) version = (await db.LogHours.SingleAsync(h => h.StationId == _stationId && h.LogListId == 0 && h.HourStartUtc == T0)).Version;
        store.Playlist.Changed += () => throw new InvalidOperationException("abonné en panne");
        var res = await Regen(loader, _stationId, store, T0, T0.AddMinutes(7).AddSeconds(5), true);
        res.Applied.Should().BeTrue(res.Refusal);
        res.Message.Should().NotContain("pas pu être enregistré");
        using (var db = Db()) (await db.LogHours.SingleAsync(h => h.StationId == _stationId && h.LogListId == 0 && h.HourStartUtc == T0)).Version.Should().Be(version + 1);
    }

    /// <summary>Un studio local prend l'antenne pendant le tirage : le remplacement est refuse, rien ne bouge.</summary>
    [Fact]
    public async Task A_studio_taking_the_air_during_the_draw_is_seen_at_the_replacement()
    {
        var (store, loader, writer) = await OnAirAsync();
        await using var _ = writer;
        AirAt(store, T0.AddMinutes(7));
        int calls = 0;
        var before = Ids(store);
        var res = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => T0.AddMinutes(7).AddSeconds(5), true, null, "steven",
            airHeldBy: _ => Task.FromResult(++calls == 1 ? null : "Studio 1"));
        calls.Should().Be(2, "avant le tirage, puis au remplacement");
        res.Applied.Should().BeFalse();
        res.Refusal.Should().Be(LogLoader.StudioHoldsTheAir("Studio 1"));
        Ids(store).Should().Be(before);
    }
}

/// <summary>
/// « Régénérer la suite » : ecran insere par son evenement, pas encore parti, entre la reprise et la ligne gardee (seconde relecture, sonde P6). L'arret
/// est une projection de la playlist qui ne compte pas encore l'ecran : la suite tiree remplit ce temps-la, sans retirer l'ecran une seconde fois.
/// </summary>
public sealed class RegenerateLoadedHourEventScreenTests : IDisposable
{
    private readonly ITestOutputHelper _out;
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly int _stationId;
    private readonly long _jingleId;

    public RegenerateLoadedHourEventScreenTests(ITestOutputHelper output)
    {
        _out = output;
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
        var mus = new Category { StationId = st.Id, Code = "MUS", Name = "Musique", Kind = ItemKind.Music };
        var jin = new Category { StationId = st.Id, Code = "JIN", Name = "Jingles", Kind = ItemKind.Jingle };
        var pub = new Category { StationId = st.Id, Code = "PUB", Name = "Spots", Kind = ItemKind.Ad };
        db.Categories.AddRange(mus, jin, pub);
        db.SaveChanges();
        void Add(int cat, ItemKind kind, string prefix, int i, int ms, string artist)
        {
            string path = $"/{prefix}/{i:D5}.wav";
            db.MediaItems.Add(new MediaItem
            {
                StationId = st.Id,
                CategoryId = cat,
                Kind = kind,
                FilePath = path,
                FilePathHash = RadioDbContext.HashPath(path),
                Title = $"{prefix} {i:D4}",
                Artist = artist,
                Album = kind == ItemKind.Music ? $"Album {i / 12}" : null,
                Energy = 1 + i % 10,
                DurationMs = ms,
                AutoCueOutMs = ms,
                AutoSegueMs = kind == ItemKind.Music ? ms - 4000 : null,
                SearchText = "x",
            });
        }
        for (int i = 0; i < 300; i++) Add(mus.Id, ItemKind.Music, "m", i, (180 + (i * 7) % 61) * 1000, $"Artiste {i % 40:D3}");
        for (int i = 0; i < 3; i++) Add(jin.Id, ItemKind.Jingle, "j", i, 3000, "");
        for (int i = 0; i < 12; i++) Add(pub.Id, ItemKind.Ad, "p", i, (20 + i * 3 % 16) * 1000, "");
        db.SaveChanges();
        _jingleId = db.MediaItems.First(m => m.Kind == ItemKind.Jingle).Id;
    }

    public void Dispose() => _database.Dispose();
    private RadioDbContext Db() => new(_options);

    [Theory]
    [InlineData(2, 3)]
    [InlineData(3, 3)]
    [InlineData(3, 4)]
    [InlineData(3, 5)]
    [InlineData(2, 6)]
    public async Task An_event_screen_still_to_come_inside_the_rest_is_not_taken_off_twice(int playingIndex, int seed)
    {
        var svc = new SchedulingService(Db);
        await svc.CreateDefaultProgrammingAsync(_stationId);
        var none = new PickSourceDto(null, null, null, null, null, null, null, null);
        int pubCat;
        using (var db = Db()) pubCat = db.Categories.Single(c => c.Code == "PUB").Id;
        var list = await svc.SaveListAsync(new LogListDto(0, _stationId, "PUB15", "Écran pub H15", 15, 15, 95_000));
        var clock = await svc.SaveClockAsync(new ClockDto(0, _stationId, "EPUB15", "Écran PUB15", "#E74C3C", null, new[]
        {
            new ClockSlotDto(0, 0, ClockSlotKind.Item, "DECRO", 0, 0, _jingleId, null, none, null, null),
            new ClockSlotDto(0, 1, ClockSlotKind.Fill, "Spots", 0, 0, null, null, new PickSourceDto(pubCat, null, null, null, null, null, null, null), null, null),
            new ClockSlotDto(0, 2, ClockSlotKind.Item, "RACCRO", 0, 0, _jingleId, null, none, null, null),
        }, list.Id));
        await svc.SetGridAsync(_stationId, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, clock.Id, "default", list.Id))).ToList());
        await new Radio.Server.Core.Actions.EventService(Db).SaveEventAsync(new EventDto(0, _stationId, "Écran PUB15", true, Radio.Automation.Actions.EventSchedule.Hourly("15").ToDto(),
            new Radio.Automation.Actions.ActionList("Écran PUB15", new Radio.Automation.Actions.PlayoutAction[] { new Radio.Automation.Actions.InsertListAction("PUB15") }).ToXml(), null, null));
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 3, AllLists: true));

        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(Db, scheduling: svc);
        await loader.LoadDueHoursAsync(_stationId, store, T0, TimeSpan.FromMinutes(5));
        store.Playlist.Snapshot().Should().NotContain(e => e.Screen != null, "écran inséré par son événement, pas encore parti");
        DateTime now = default;
        store.Playlist.Mutate(l =>
        {
            var hour = l.Where(e => e.LogHourUtc == T0).ToList();
            for (int i = 0; i < playingIndex; i++) { hour[i].Status = EntryStatus.Played; hour[i].StartedAtUtc = hour[i].ScheduledAtUtc; hour[i].EndedAtUtc = hour[i].ScheduledAtUtc + hour[i].AirLength; }
            hour[playingIndex].Status = EntryStatus.Playing;
            hour[playingIndex].StartedAtUtc = hour[playingIndex].ScheduledAtUtc;
            now = hour[playingIndex].ScheduledAtUtc!.Value.AddSeconds(5);
        });
        // Ligne gardee vers :19 (avant le jingle souple de :20) : l'ecran de :15 tombe dans la suite.
        var stop = store.Playlist.Snapshot().Where(e => e.LogHourUtc == T0 && e.IsPending && e.ScheduledAtUtc < T0.AddMinutes(20)).Last();
        store.Playlist.UpdateCues(stop.Id, stop.Cues with { CueInMs = stop.Cues.CueInMs + 200 }).Should().BeTrue();

        var res = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => now, confirmed: true, requestedBy: "steven", seed: seed);
        res.Applied.Should().BeTrue(res.Refusal);
        var after = store.Playlist.Snapshot().ToList();
        var gap = res.UntilUtc!.Value - res.FromUtc!.Value;
        var fresh = TimeSpan.FromMilliseconds(after.Where(e => res.Added.Any(a => a.PlaylistEntryId == e.Id)).Sum(e => e.AirLength.TotalMilliseconds));
        _out.WriteLine($"de {res.FromUtc:HH:mm:ss} à {res.UntilUtc:HH:mm:ss} ({gap}) ; suite tirée {fresh}");
        (gap - fresh).Duration().Should().BeLessThan(TimeSpan.FromSeconds(15), "la suite remplit le temps jusqu'à l'arrêt, que la projection compte sans l'écran");
    }
}

/// <summary>Generateur : avant un arret (projection de la playlist, sans les ecrans a venir), un ecran a venir n'est pas retire du temps a remplir.</summary>
public sealed class RegenerateLoadedHourStopGeneratorTests
{
    private readonly ITestOutputHelper _out;
    public RegenerateLoadedHourStopGeneratorTests(ITestOutputHelper output) => _out = output;

    /// <summary>
    /// Meme tirage avec et sans l'ecran a venir de :15 (graine fixe) : avant un arret, l'ecran ne change rien au temps a remplir. (Sans titre assez court
    /// pour finir pres de l'arret, le tirage s'arrete avant lui ; LogLoader refuse alors le remplacement.)
    /// </summary>
    [Theory]
    [InlineData(ScreenPlacement.AfterNext, 12)]
    [InlineData(ScreenPlacement.AfterNext, 13)]
    [InlineData(ScreenPlacement.AtTime, 12)]
    [InlineData(ScreenPlacement.AtTime, 8)]
    public void Before_a_stop_a_screen_to_come_is_not_taken_off_the_time_to_fill(ScreenPlacement placement, int atMin)
    {
        int at = atMin * 60_000, until = 17 * 60_000 + 5_000;
        List<PlannedEntry> Draw(bool screen)
        {
            var lib = Library(300); // une mediatheque neuve par tirage : le tirage note les passages sur les candidats
            lib.Add(Cand(9000, "", "Jingle", seconds: 8, category: 3, kind: ItemKind.Jingle));
            return new LogGenerator(Context(lib)).GenerateHour(T0, StandardClock(9000, Src()),
                screens: screen ? new[] { new ScreenBreak(7, "PUB15", "Écran", 15 * 60_000, 93_000, placement) } : null, resume: new ResumePoint(at, null, null, until)).Entries;
        }
        var with = Draw(true);
        var without = Draw(false);
        foreach (var e in with) _out.WriteLine($"{e.ScheduledAtUtc:HH:mm:ss} {e.AirLengthMs / 1000} s {e.Kind} {e.Title}");
        _out.WriteLine($"{placement} reprise {atMin}:00, arrêt 17:05 : tiré {TimeSpan.FromMilliseconds(with.Sum(e => (long)e.AirLengthMs))} pour {TimeSpan.FromMilliseconds(until - at)}");
        with.Select(e => (e.MediaItemId, e.AirLengthMs)).Should().Equal(without.Select(e => (e.MediaItemId, e.AirLengthMs)), "l'arrêt est une projection de la playlist, sans l'écran à venir");
        with.Sum(e => (long)e.AirLengthMs).Should().BeLessThanOrEqualTo(until - at + 10_000, "rien ne déborde l'arrêt de plus de 10 s");
    }
}
