using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Automation;
using Radio.Automation.Actions;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Actions;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Actions;

/// <summary>
/// Hote serveur et assemblage complet : service d'antenne reel (horloge logicielle, aucun fichier lu), base SQLite,
/// moteur d'actions pilote par une horloge manuelle. Verifie ce qui arrive dans la playlist, pas le son.
/// </summary>
public sealed class ServerActionHostTests : IAsyncDisposable
{
    // Demain 10:00 UTC : les heures fixes posees par les actions sont dans le futur, sinon l'automation (horloge reelle)
    // saute les heures fixes perimees et la position « premier element en attente » bouge sous les pieds du test.
    private static readonly DateTime T0 = DateTime.UtcNow.Date.AddDays(1).AddHours(10);
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string? _ffmpeg = FfmpegDecoderFactory.Locate();
    private readonly int _stationId;
    private readonly int _musicCat;
    private readonly int _jingleCat;
    private readonly long _jingleId;
    private AudioEngine? _audio;
    private DurableWriter? _writer;
    private StationPlayoutService? _service;

    public ServerActionHostTests()
    {
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "ACT", Name = "Actions", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
        var mus = new Category { StationId = st.Id, Code = "MUS", Name = "Musique" };
        var classiques = new Category { StationId = st.Id, Code = "CLASSIQUES", Name = "Classiques", Parent = mus };
        var jin = new Category { StationId = st.Id, Code = "JIN", Name = "Jingles", Kind = ItemKind.Jingle };
        db.Categories.AddRange(mus, classiques, jin);
        db.SaveChanges();
        _musicCat = mus.Id;
        _jingleCat = jin.Id;
        for (int i = 0; i < 30; i++)
        {
            string path = $"/m/{i:D3}.flac";
            db.MediaItems.Add(new MediaItem { StationId = st.Id, CategoryId = i % 2 == 0 ? mus.Id : classiques.Id, Kind = ItemKind.Music, FilePath = path, FilePathHash = RadioDbContext.HashPath(path), Title = "Titre " + i, Artist = "Artiste " + i, DurationMs = 200_000, SearchText = "x", LastPlayedAt = T0.AddHours(-i) });
        }
        var jingle = new MediaItem { StationId = st.Id, CategoryId = jin.Id, Kind = ItemKind.Jingle, FilePath = "/j/top.wav", FilePathHash = RadioDbContext.HashPath("/j/top.wav"), Title = "Top horaire", Artist = "", DurationMs = 5000, SearchText = "j" };
        db.MediaItems.Add(jingle);
        db.SaveChanges();
        _jingleId = jingle.Id;
    }

    private RadioDbContext Db() => new(_options);

    private async Task<StationPlayoutService> ServiceAsync()
    {
        Skip.If(_ffmpeg is null, "ffmpeg introuvable");
        var fmt = new AudioFormat(48000, 2);
        _audio = new AudioEngine(fmt, new NullAudioBackend(), new FfmpegDecoderFactory(_ffmpeg!), new AudioEngineOptions(PlayerRingSeconds: 1));
        var bus = _audio.CreateBus("ON AIR");
        _audio.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, fmt, 20));
        _writer = new DurableWriter(Db);
        // Un studio fictif tient l'antenne : le serveur reste en veille, son automation ne lit aucun fichier (les chemins
        // de test n'existent pas), la playlist n'est modifiee que par les actions. Deterministe sur toutes les machines.
        var locks = new AirLockService(Db);
        (await locks.TryAcquireAsync(_stationId, "studio-test", "Studio test", LockHolderKind.Client, TimeSpan.FromHours(1))).Granted.Should().BeTrue();
        // Les chemins de test n'existent pas : on desactive le controle d'existence des fichiers (sinon l'automation les saute).
        _service = new StationPlayoutService(_stationId, "ACT", Db, _audio, bus, locks, _writer, options: new StationPlayoutOptions(Automation: new AutomationOptions(CheckFilesExist: false)));
        await _service.StartAsync();
        // Ce test verifie ce que les actions ecrivent dans la playlist, pas l'automation : on arrete sa boucle (auto float,
        // controle des fichiers, heures fixes) pour que l'ordre observe soit exactement celui produit par les actions.
        _service.Engine.Stop();
        return _service;
    }

    public async ValueTask DisposeAsync()
    {
        if (_service is not null) await _service.DisposeAsync();
        if (_writer is not null) await _writer.DisposeAsync();
        _audio?.Dispose();
        _database.Dispose();
    }

    [SkippableFact]
    public async Task A_source_category_also_draws_the_titles_that_are_in_it_as_secondary()
    {
        // Categories secondaires : une categorie qui ne range aucun titre en tire quand meme ceux qui y sont en secondaire.
        var service = await ServiceAsync();
        int danse;
        List<long> also;
        using (var db = Db())
        {
            var cat = new Category { StationId = _stationId, Code = "DANSE", Name = "Danse" };
            db.Categories.Add(cat);
            db.SaveChanges();
            danse = cat.Id;
            also = await db.MediaItems.Where(m => m.Kind == ItemKind.Music).OrderBy(m => m.Id).Take(2).Select(m => m.Id).ToListAsync();
            foreach (long id in also) db.MediaItemCategories.Add(new MediaItemCategory { MediaItemId = id, CategoryId = danse });
            db.SaveChanges();
        }
        var host = new ServerActionHost(service, Db);
        (await host.InsertFromSourceAsync(danse, null, 5, InsertPosition.End, EntryTiming.Normal, null, CancellationToken.None)).Should().Be(2);
        service.Store.Playlist.Snapshot().Select(e => e.MediaItemId!.Value).Should().BeEquivalentTo(also);
    }

    [SkippableFact]
    public async Task Insert_positions_fixed_times_source_picks_and_errors_behave_as_specified()
    {
        var service = await ServiceAsync();
        var host = new ServerActionHost(service, Db);
        // Playlist de depart : trois titres en attente.
        using (var db = Db()) service.Store.AppendMedia(await db.MediaItems.Where(m => m.Kind == ItemKind.Music).OrderBy(m => m.Id).Take(3).ToListAsync());
        var initial = service.Store.Playlist.Snapshot().Select(e => e.Title).ToList();

        await host.InsertMediaAsync(_jingleId, null, InsertPosition.Top, EntryTiming.Hard, T0.AddMinutes(5), CancellationToken.None);
        await host.InsertMediaAsync(null, "/m/010.flac", InsertPosition.Next, EntryTiming.Normal, null, CancellationToken.None);
        await host.InsertMediaAsync(null, "/srv/hors-base/promo.wav", InsertPosition.End, EntryTiming.Soft, T0.AddMinutes(30), CancellationToken.None);
        var snap = service.Store.Playlist.Snapshot();
        snap.Select(e => e.Title).Should().Equal("Top horaire", "Titre 10", initial[0], initial[1], initial[2], "promo");
        snap[0].Timing.Should().Be(EntryTiming.Hard);
        snap[0].FixedTimeUtc.Should().Be(T0.AddMinutes(5));
        snap[0].Kind.Should().Be(ItemKind.Jingle);
        snap[5].Timing.Should().Be(EntryTiming.Soft);
        snap[5].Kind.Should().Be(ItemKind.Other);
        snap.Should().OnlyContain(e => e.Note == "action" || initial.Contains(e.Title));

        int n = await host.InsertFromSourceAsync(_musicCat, null, 3, InsertPosition.End, EntryTiming.Normal, null, CancellationToken.None);
        n.Should().Be(3);
        var added = service.Store.Playlist.Snapshot().TakeLast(3).ToList();
        added.Should().OnlyContain(e => e.Kind == ItemKind.Music && e.Note == "action");
        added.Select(e => e.MediaItemId).Should().OnlyHaveUniqueItems();
        added.Select(e => e.MediaItemId).Should().NotIntersectWith(snap.Where(e => e.MediaItemId != null).Select(e => e.MediaItemId), "pas de doublon avec ce qui attend deja");
        (await host.InsertFromSourceAsync(_jingleCat, null, 5, InsertPosition.End, EntryTiming.Normal, null, CancellationToken.None)).Should().Be(0, "le seul jingle est deja en attente dans la playlist");
        (await host.InsertFromSourceAsync(9999, null, 1, InsertPosition.End, EntryTiming.Normal, null, CancellationToken.None)).Should().Be(0);

        var unknown = () => host.InsertMediaAsync(123456, null, InsertPosition.Next, EntryTiming.Normal, null, CancellationToken.None);
        await unknown.Should().ThrowAsync<InvalidOperationException>().WithMessage("*introuvable*");

        var incidents = new List<IncidentDto>();
        service.IncidentRaised += incidents.Add;
        host.Log("Warning", "attention");
        host.Log("Info", "simple info");
        incidents.Should().ContainSingle(i => i.Kind == "action" && i.Message == "attention");
        host.SetMode(PlayoutMode.Assist);
        service.Engine.Mode.Should().Be(PlayoutMode.Assist);
    }

    [SkippableFact]
    public async Task Runner_loads_definitions_fires_a_timed_event_and_the_startup_trigger()
    {
        var service = await ServiceAsync();
        var events = new EventService(Db);
        await events.SaveListAsync(new ActionListDto(0, _stationId, "Top", ActionList.ParseText($"InsertMedia id={_jingleId} position=Top timing=Hard; InsertFromSource category={_musicCat} count=2").ToXml()));
        await events.SaveEventAsync(new EventDto(0, _stationId, "Top horaire", true, EventSchedule.Hourly("0", leadSeconds: 120).ToDto(), ActionList.ParseText("RunList name=Top").ToXml(), null, null));
        await events.SaveBindingAsync(new TriggerBindingDto(0, _stationId, TriggerKind.Startup, "*", "Démarrage", true, ActionList.ParseText("SetMode mode=Auto; Log level=Info message=démarré").ToXml()));

        var clock = new ManualClock(T0.AddMinutes(30));
        await using var runner = new StationActionsRunner(service, events, new ServerActionHost(service, Db), TimeZoneInfo.Utc, clock, options: new ActionEngineOptions(Poll: TimeSpan.FromHours(1)));
        var results = new List<ActionRunResult>();
        runner.Engine.Executed += results.Add;
        await runner.StartAsync();
        results.Should().ContainSingle(r => r.Context.Trigger == TriggerKind.Startup && r.Executed == 2);
        runner.Engine.Upcoming().Should().ContainSingle().Which.FireUtc.Should().Be(T0.AddMinutes(58), "avance de 2 min sur 11:00");

        clock.Set(T0.AddMinutes(58));
        (await runner.Engine.TickAsync()).Should().Be(1);
        var snap = service.Store.Playlist.Snapshot();
        snap.Should().HaveCount(3);
        snap[0].Title.Should().Be("Top horaire");
        snap[0].FixedTimeUtc.Should().Be(T0.AddHours(1), "heure nominale, pas heure de tir");
        snap.Skip(1).Should().OnlyContain(e => e.Kind == ItemKind.Music);

        (await _writer!.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();
        (await events.GetEventsAsync(_stationId)).Single().LastFiredUtc.Should().Be(T0.AddHours(1));
    }

    [SkippableFact]
    public async Task InsertList_loads_the_planned_hour_of_a_separate_list_once_and_links_playlist_ids()
    {
        var service = await ServiceAsync();
        var host = new ServerActionHost(service, Db);
        using (var db = Db()) service.Store.AppendMedia(await db.MediaItems.Where(m => m.Kind == ItemKind.Music).OrderBy(m => m.Id).Take(2).ToListAsync());
        long hourId;
        using (var db = Db())
        {
            var list = new LogList { StationId = _stationId, Code = "PUB15", Name = "Écran pub H15", InsertOffsetMin = 15 };
            db.LogLists.Add(list);
            await db.SaveChangesAsync();
            var hour = new LogHourRow { StationId = _stationId, LogListId = list.Id, HourStartUtc = T0, ClockName = "Pub", State = 0 };
            var jingle = await db.MediaItems.FirstAsync(m => m.Id == _jingleId);
            for (int i = 0; i < 2; i++) hour.Entries.Add(new LogEntryRow { StationId = _stationId, Position = i, MediaItemId = jingle.Id, Kind = ItemKind.Jingle, Title = "Spot " + (i + 1), Artist = "", FilePath = jingle.FilePath, DurationMs = 5000, CueOutMs = 5000, AirLengthMs = 5000, ScheduledAtUtc = T0.AddMinutes(15).AddSeconds(5 * i), SourceLabel = "PUB15" });
            db.LogHours.Add(hour);
            await db.SaveChangesAsync();
            hourId = hour.Id;
        }

        int n = await host.InsertListAsync("pub15", InsertPosition.Next, EntryTiming.Hard, T0.AddMinutes(15), T0.AddMinutes(15), CancellationToken.None);
        n.Should().Be(2);
        var snap = service.Store.Playlist.Snapshot();
        snap.Select(e => e.Title).Should().Equal(snap[0].Title, "Spot 1", "Spot 2", snap[3].Title);
        snap[1].Timing.Should().Be(EntryTiming.Hard);
        snap[1].FixedTimeUtc.Should().Be(T0.AddMinutes(15));
        snap[2].Timing.Should().Be(EntryTiming.Normal);
        snap[1].Note.Should().Be("PUB15");
        using (var db = Db())
        {
            var hour = await db.LogHours.Include(h => h.Entries).FirstAsync(h => h.Id == hourId);
            hour.State.Should().Be(1, "inseree : ne sera pas rejouee");
            hour.Entries.Should().OnlyContain(e => e.PlaylistEntryId != null && e.PlaylistEntryId > 0, "l'as-run remonte a la liste d'origine");
            hour.Entries.Select(e => e.PlaylistEntryId!.Value).Should().BeEquivalentTo(snap.Skip(1).Take(2).Select(e => e.Id), "les identifiants de la playlist, pas ceux des copies avant insertion");
        }
        (await host.InsertListAsync("PUB15", InsertPosition.Next, EntryTiming.Normal, null, T0.AddMinutes(15), CancellationToken.None)).Should().Be(0, "deja inseree");
        (await host.InsertListAsync("INCONNUE", InsertPosition.Next, EntryTiming.Normal, null, T0, CancellationToken.None)).Should().Be(0);
    }

    [SkippableFact]
    public async Task InsertList_does_not_insert_a_screen_integrated_in_the_main_hour_twice()
    {
        // Ecrans dans l'heure (complement ADR-0011 du 2026-09-30) : l'heure principale porte deja les lignes de PUB15 (creneau Ecran), l'heure
        // de l'ecran est integree ; l'evenement de :15 ne l'insere pas une seconde fois et ce n'est pas une erreur. PUB45, sans copie : insere.
        var service = await ServiceAsync();
        var host = new ServerActionHost(service, Db);
        using (var db = Db()) service.Store.AppendMedia(await db.MediaItems.Where(m => m.Kind == ItemKind.Music).OrderBy(m => m.Id).Take(2).ToListAsync());
        int pub15, pub45;
        using (var db = Db())
        {
            var l15 = new LogList { StationId = _stationId, Code = "PUB15", Name = "Ecran pub H15", InsertOffsetMin = 15 };
            var l45 = new LogList { StationId = _stationId, Code = "PUB45", Name = "Ecran pub H45", InsertOffsetMin = 45 };
            db.LogLists.AddRange(l15, l45);
            await db.SaveChangesAsync();
            (pub15, pub45) = (l15.Id, l45.Id);
            var jingle = await db.MediaItems.FirstAsync(m => m.Id == _jingleId);
            LogEntryRow Row(int i, string title, int? screen = null) => new()
            {
                StationId = _stationId,
                Position = i,
                MediaItemId = jingle.Id,
                Kind = ItemKind.Jingle,
                Title = title,
                Artist = "",
                FilePath = jingle.FilePath,
                DurationMs = 5000,
                CueOutMs = 5000,
                AirLengthMs = 5000,
                ScheduledAtUtc = T0.AddMinutes(15).AddSeconds(5 * i),
                ScreenListId = screen,
                ScreenName = screen is null ? null : "Ecran pub H15"
            };
            var main = new LogHourRow { StationId = _stationId, LogListId = 0, HourStartUtc = T0, ClockName = "FLUX", State = 1 };
            main.Entries.Add(Row(0, "Titre avant"));
            main.Entries.Add(Row(1, "Spot 1", pub15));
            main.Entries.Add(Row(2, "Spot 2", pub15));
            var h15 = new LogHourRow { StationId = _stationId, LogListId = pub15, HourStartUtc = T0, ClockName = "Pub", State = ScreenIntegration.IntegratedState };
            h15.Entries.Add(Row(0, "Spot 1"));
            h15.Entries.Add(Row(1, "Spot 2"));
            var h45 = new LogHourRow { StationId = _stationId, LogListId = pub45, HourStartUtc = T0, ClockName = "Pub", State = ScreenIntegration.IntegratedState }; // integree sans copie (incoherent)
            h45.Entries.Add(Row(0, "Spot H45"));
            db.LogHours.AddRange(main, h15, h45);
            await db.SaveChangesAsync();
        }
        int before = service.Store.Playlist.Snapshot().Count;

        (await host.InsertListAsync("PUB15", InsertPosition.Next, EntryTiming.Normal, null, T0.AddMinutes(15), CancellationToken.None)).Should().Be(2, "les deux lignes deja dans l'heure principale : pas une erreur");
        service.Store.Playlist.Snapshot().Should().HaveCount(before, "aucune seconde insertion");
        using (var db = Db()) (await db.LogHours.SingleAsync(h => h.LogListId == pub15)).State.Should().Be(ScreenIntegration.IntegratedState);

        // Etat integre sans copie dans l'heure principale : l'ecran passe quand meme par son evenement, groupe au poste.
        (await host.InsertListAsync("PUB45", InsertPosition.Next, EntryTiming.Normal, null, T0.AddMinutes(45), CancellationToken.None)).Should().Be(1);
        var inserted = service.Store.Playlist.Snapshot().Single(e => e.Title == "Spot H45");
        inserted.Screen.Should().Be("Ecran pub H45");
        inserted.Note.Should().Be("PUB45");

        // ActionEngine : le retour > 0 n'est pas une erreur « liste inconnue ou sans heure planifiee ».
        var engine = new ActionEngine(host, new ManualClock(T0.AddMinutes(15)));
        var result = await engine.RunAsync(new ActionList("Écran PUB15", new PlayoutAction[] { new InsertListAction("PUB15") }), new ActionContext(TriggerKind.Time, "test", T0.AddMinutes(15), T0.AddMinutes(15), null));
        result.Errors.Should().BeEmpty();
    }

    [SkippableFact]
    public async Task InsertList_inserts_nothing_once_the_screen_is_removed_from_its_hour()
    {
        // « Retirer l'écran de cette heure » (contrat 1.29) : l'heure de l'ecran est videe dans sa liste ; son evenement passe et
        // n'insere rien. Vider seulement des copies dans l'heure principale l'aurait rendu a son evenement, qui l'aurait reinsere.
        var service = await ServiceAsync();
        var host = new ServerActionHost(service, Db);
        using (var db = Db()) service.Store.AppendMedia(await db.MediaItems.Where(m => m.Kind == ItemKind.Music).OrderBy(m => m.Id).Take(2).ToListAsync());
        int pub15;
        using (var db = Db())
        {
            var l15 = new LogList { StationId = _stationId, Code = "PUB15", Name = "Ecran pub H15", InsertOffsetMin = 15 };
            db.LogLists.Add(l15);
            await db.SaveChangesAsync();
            pub15 = l15.Id;
            var jingle = await db.MediaItems.FirstAsync(m => m.Id == _jingleId);
            LogEntryRow Row(int i, string title, int? screen = null) => new()
            {
                StationId = _stationId,
                Position = i,
                MediaItemId = jingle.Id,
                Kind = ItemKind.Jingle,
                Title = title,
                Artist = "",
                FilePath = jingle.FilePath,
                DurationMs = 5000,
                CueOutMs = 5000,
                AirLengthMs = 5000,
                ScheduledAtUtc = T0.AddMinutes(15).AddSeconds(5 * i),
                ScreenListId = screen,
                ScreenName = screen is null ? null : "Ecran pub H15"
            };
            var main = new LogHourRow { StationId = _stationId, LogListId = 0, HourStartUtc = T0, ClockName = "FLUX", State = 0 };
            main.Entries.Add(Row(0, "Titre avant"));
            main.Entries.Add(Row(1, "Spot 1", pub15));
            main.Entries.Add(Row(2, "Spot 2", pub15));
            var h15 = new LogHourRow { StationId = _stationId, LogListId = pub15, HourStartUtc = T0, ClockName = "Pub", State = ScreenIntegration.IntegratedState };
            h15.Entries.Add(Row(0, "Spot 1"));
            h15.Entries.Add(Row(1, "Spot 2"));
            db.LogHours.AddRange(main, h15);
            await db.SaveChangesAsync();
        }
        // Un spot retire depuis l'heure : une copie reste, l'evenement ne fait toujours qu'une seule insertion (aucune ici).
        long first;
        using (var db = Db()) first = await db.LogEntries.Where(e => e.ScreenListId == pub15 && e.LogHour!.LogListId == 0).OrderBy(e => e.Position).Select(e => e.Id).FirstAsync();
        await new SchedulingService(Db).RemoveScreenLineFromHourAsync(_stationId, T0, pub15, first, T0.AddHours(-1), "test");
        int before = service.Store.Playlist.Snapshot().Count;
        (await host.InsertListAsync("PUB15", InsertPosition.Next, EntryTiming.Normal, null, T0.AddMinutes(15), CancellationToken.None)).Should().Be(1, "la copie restante est dans l'heure : pas de seconde insertion");
        service.Store.Playlist.Snapshot().Should().HaveCount(before);

        var removal = await new SchedulingService(Db).RemoveScreenFromHourAsync(_stationId, T0, pub15, T0.AddHours(-1), "test");
        removal.Removed.Should().Equal("Spot 2");
        (await host.InsertListAsync("PUB15", InsertPosition.Next, EntryTiming.Normal, null, T0.AddMinutes(15), CancellationToken.None)).Should().Be(0, "l'ecran retire n'est pas reinsere");
        service.Store.Playlist.Snapshot().Should().HaveCount(before);
    }

    [SkippableFact]
    public async Task Operator_insertions_are_manual_and_actions_are_not()
    {
        var service = await ServiceAsync();
        var host = new ServerActionHost(service, Db);
        long music;
        using (var db = Db()) music = await db.MediaItems.Where(m => m.Kind == ItemKind.Music).OrderBy(m => m.Id).Select(m => m.Id).FirstAsync();
        await host.InsertMediaAsync(music, null, InsertPosition.End, EntryTiming.Normal, null, CancellationToken.None);          // action / evenement
        await host.InsertMediaAsync(music, null, InsertPosition.End, EntryTiming.Normal, null, EntryOrigin.Manual, CancellationToken.None); // commande Insert d'un poste
        await host.InsertMediaAtAsync(music, 99, CancellationToken.None);                                                          // glisser-deposer d'un poste
        var recycled = service.Store.Playlist.Snapshot()[0];
        service.Store.Playlist.With(list => { list[0].Status = EntryStatus.Played; return 0; });
        service.Store.Playlist.Recycle(recycled.Id);
        service.Store.Playlist.Snapshot().Select(e => e.Origin).Should().Equal(EntryOrigin.Other, EntryOrigin.Manual, EntryOrigin.Manual, EntryOrigin.Manual);
    }

    [SkippableFact]
    public async Task An_operator_insertion_reads_the_air_state_after_the_database_and_just_before_inserting()
    {
        // Complement ADR-0008 du 2026-11-15 : le contexte est lu une fois, apres la lecture de l'element en base, juste avant l'insertion.
        // Ici, la ligne en tete devient « engagee » pendant la lecture en base : l'insertion la respecte.
        var service = await ServiceAsync();
        var host = new ServerActionHost(service, Db);
        long music;
        using (var db = Db()) music = await db.MediaItems.Where(m => m.Kind == ItemKind.Music).OrderBy(m => m.Id).Select(m => m.Id).FirstAsync();
        var playlist = service.Store.Playlist;
        playlist.Clear();
        var cues = new CuePointsDto(0, 180_000, null, null, null, null, null, 0);
        var next = playlist.Append(new PlaylistEntry { Title = "Suivant", Artist = "A", FilePath = "/m/s.flac", DurationMs = 180_000, Cues = cues });
        playlist.Append(new PlaylistEntry { Title = "Après", Artist = "A", FilePath = "/m/a.flac", DurationMs = 180_000, Cues = cues });
        int reads = 0;
        int linesWhenRead = -1;
        PlaylistEditContext Context()
        {
            reads++;
            linesWhenRead = playlist.Snapshot().Count;
            return new PlaylistEditContext(DateTime.UtcNow, null, AutoChain: false, HardTimesFire: false, IsCommitted: id => id == next.Id);
        }
        var verdict = await host.InsertByOperatorAsync(music, null, 0, InsertPosition.Next, Context, CancellationToken.None);
        reads.Should().Be(1, "le contexte est lu une seule fois");
        linesWhenRead.Should().Be(2, "il est lu avant que la ligne entre, après la lecture en base");
        verdict.Moved.Should().Be("placé après « Suivant », qui est déjà en train de partir à l'antenne");
        var lines = playlist.Snapshot();
        lines.Should().HaveCount(3);
        (lines[0].Title, lines[1].MediaItemId, lines[2].Title).Should().Be(("Suivant", (long?)music, "Après"));
    }

    [SkippableFact]
    public async Task Server_safety_actions_fill_gaps_and_silences_with_music_only_even_with_a_jingle_emergency_category()
    {
        // Assemblage du serveur (complement ADR-0011 / ADR-0015 du 2026-09-29) : bouche-trou et secours passent par AirFillService ;
        // une categorie de secours de jingles (--emergency-category) ne donne jamais un jingle : la musique prend le relais.
        var service = await ServiceAsync();
        var fill = new Radio.Server.Core.Health.AirFillService(_stationId, "ACT", service.Store.Playlist, Db, new Radio.Server.Core.Health.AirFillOptions(_jingleCat, Seed: 3));
        var safety = new Radio.Server.Core.Health.ServerAirSafetyActions(service, fill, null);

        var top = T0.AddHours(1);
        var gap = await safety.PickGapFillerAsync(new GapFillRequest(TimeSpan.FromSeconds(30), top.AddSeconds(-30), top), CancellationToken.None);
        gap.Should().NotBeNull();
        gap!.Entries.Should().ContainSingle();
        gap.Entries[0].Kind.Should().Be(ItemKind.Music);
        gap.Entries[0].MediaItemId.Should().NotBe(_jingleId);
        gap.Entries[0].AirLength.Should().BeGreaterThanOrEqualTo(TimeSpan.FromSeconds(30), "le plus court qui couvre le trou");
        gap.Source.Should().Be("toute la musique");
        service.Store.Playlist.Snapshot().Should().BeEmpty("le bouche-trou est rendu a l'automation, qui l'insere elle-meme devant l'heure fixe");

        (await safety.EmergencyFillAsync(3, CancellationToken.None)).Should().Be(3);
        service.Store.Playlist.Snapshot().Should().HaveCount(3).And.OnlyContain(e => e.Kind == ItemKind.Music && e.Note == "secours : toute la musique");
    }
    /// <summary>
    /// Heure libre a l'antenne (complement ADR-0011 du 2026-11-17) : l'assemblage de la station passe les evenements par la garde. Un evenement tire
    /// a son heure insere sans heure fixe (il ne coupe pas) et ses coupures sont sautees, avec un incident ; une liaison (bouton, demarrage) passe telle quelle.
    /// </summary>
    [SkippableFact]
    public async Task Runner_with_a_free_hour_on_air_shifts_a_timed_event_and_never_runs_its_cut()
    {
        var service = await ServiceAsync();
        var incidents = new List<IncidentDto>();
        service.IncidentRaised += incidents.Add;
        var events = new EventService(Db);
        await events.SaveEventAsync(new EventDto(0, _stationId, "Top horaire", true, EventSchedule.Hourly("0", leadSeconds: 120).ToDto(),
            ActionList.ParseText($"InsertMedia id={_jingleId} position=Top timing=Hard; PlayNext").ToXml(), null, null));
        await events.SaveBindingAsync(new TriggerBindingDto(0, _stationId, TriggerKind.Startup, "*", "Démarrage", true, ActionList.ParseText("SetMode mode=Assist").ToXml()));
        int asked = 0;
        var clock = new ManualClock(T0.AddMinutes(30));
        await using var runner = new StationActionsRunner(service, events, new ServerActionHost(service, Db), TimeZoneInfo.Utc, clock, options: new ActionEngineOptions(Poll: TimeSpan.FromHours(1)),
            freeHourOnAir: _ => { asked++; return Task.FromResult<DateTime?>(T0); });
        await runner.StartAsync();
        service.Engine.Mode.Should().Be(PlayoutMode.Assist, "une liaison passe telle quelle");
        asked.Should().Be(0, "la question ne se pose que pour une action d'événement qui couperait");

        clock.Set(T0.AddMinutes(58));
        (await runner.Engine.TickAsync()).Should().Be(1);
        var top = service.Store.Playlist.Snapshot().Single(e => e.Title == "Top horaire");
        top.Timing.Should().Be(EntryTiming.Normal, "inséré sans heure fixe : il ne coupe pas l'heure libre");
        top.FixedTimeUtc.Should().BeNull();
        asked.Should().Be(2, "l'insertion à heure fixe et PlayNext");
        incidents.Select(i => i.Message).Should().Contain(m => m.Contains("Événement « Top horaire » de 11:00 pendant l'heure libre de 10 h") && m.Contains("passe sans heure fixe"))
            .And.Contain(m => m.Contains("« PlayNext » n'est pas exécuté"));
    }
}
