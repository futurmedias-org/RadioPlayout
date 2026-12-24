using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Station de test pour la generation suivie : une mediatheque, la programmation par defaut et deux ecrans pub (trois listes, comme la station du
/// rapport « toutes les listes », 1545 heures pour 515 heures demandees).
/// </summary>
internal sealed class GenerationStation : IDisposable
{
    public readonly TestDatabase Database = new();
    public int StationId { get; private set; }
    public Station Station { get; private set; } = null!;
    public RadioDbContext Db() => Database.Db();

    public static async Task<GenerationStation> CreateAsync(int titles = 300)
    {
        var s = new GenerationStation();
        using (var db = s.Db())
        {
            var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            s.StationId = st.Id;
            s.Station = st;
            var mus = new Category { StationId = st.Id, Code = "MUS", Name = "Musique", Kind = ItemKind.Music };
            var jin = new Category { StationId = st.Id, Code = "JIN", Name = "Jingles", Kind = ItemKind.Jingle };
            db.Categories.AddRange(mus, jin);
            await db.SaveChangesAsync();
            for (int i = 0; i < titles; i++)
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
                    Artist = $"Artiste {i % 40:D3}",
                    Album = $"Album {i / 12}",
                    Energy = 1 + i % 10,
                    DurationMs = sec * 1000,
                    AutoCueOutMs = sec * 1000,
                    AutoSegueMs = sec * 1000 - 4000,
                    SearchText = "x",
                });
            }
            for (int j = 0; j < 3; j++)
            {
                string path = $"/j/{j}.wav";
                db.MediaItems.Add(new MediaItem { StationId = st.Id, CategoryId = jin.Id, Kind = ItemKind.Jingle, FilePath = path, FilePathHash = RadioDbContext.HashPath(path), Title = $"Jingle {j}", Artist = "", DurationMs = 8000, SearchText = "j" });
            }
            await db.SaveChangesAsync();
        }
        var svc = new SchedulingService(s.Db);
        await svc.CreateDefaultProgrammingAsync(s.StationId);
        long jingle;
        using (var db = s.Db()) jingle = await db.MediaItems.Where(m => m.Kind == ItemKind.Jingle).Select(m => m.Id).FirstAsync();
        foreach (var (code, name, offset) in new[] { ("pub15", "Écran pub H15", 15), ("pub45", "Écran pub H45", 45) })
        {
            var list = await svc.SaveListAsync(new LogListDto(0, s.StationId, code, name, offset, offset));
            var clock = await svc.SaveClockAsync(new ClockDto(0, s.StationId, code.ToUpperInvariant(), name, null, null, new[]
            {
                new ClockSlotDto(0, 0, ClockSlotKind.Item, "spot", offset * 60_000, 1, jingle, null, new PickSourceDto(null, null, null, null, null, null, null, null), null, null),
            }, list.Id));
            await svc.SetGridAsync(s.StationId, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, clock.Id, "default", list.Id))).ToList());
        }
        return s;
    }

    public void Dispose() => Database.Dispose();
}

/// <summary>
/// Generation suivie en tache de fond (contrat 1.27, complement ADR-0011 du 2026-11-09) cote service : avancement heure par heure dans
/// l'ordre des listes, refus immediat et explicite d'une seconde generation, jeton du poste, generation jamais arretee par la requete qui l'a lancee,
/// audit a la fin, arret du serveur en pleine generation (ce qui est ecrit, ce qui ne l'est pas).
/// </summary>
public sealed class GenerationJobsTests : IAsyncLifetime
{
    private static readonly DateTime From = new(2026, 11, 9, 23, 0, 0, DateTimeKind.Utc); // mardi 10/11 00:00 a Paris
    private GenerationStation _st = null!;

    public async Task InitializeAsync() => _st = await GenerationStation.CreateAsync();
    public Task DisposeAsync() { _st.Dispose(); return Task.CompletedTask; }

    private GenerationJobs Jobs() => new(_st.Db, new AuditService(_st.Db));

    private readonly Xunit.Abstractions.ITestOutputHelper _out;
    public GenerationJobsTests(Xunit.Abstractions.ITestOutputHelper output) => _out = output;

    [Fact]
    public async Task Stopping_the_server_in_the_middle_of_a_long_list_stops_at_the_next_hour_and_releases_the_lock_at_once()
    {
        // Relecture du 2026-11-09 : une heure nouvelle ne touche pas la base avant l'ecriture de la liste ; l'arret n'etait vu qu'a la fin de la liste,
        // apres l'attente d'arret, generation « en cours » et verrou tenu pour une heure. Ici : 120 heures de la liste principale, arret a la cinquieme.
        var jobs = Jobs();
        using var hold = new SemaphoreSlim(0);
        using var entered = new SemaphoreSlim(0);
        int blocked = 0;
        var drawn = new System.Collections.Concurrent.ConcurrentQueue<int>();
        jobs.ProgressHookForTests = j =>
        {
            if (j.Step != GenerationStep.Generating) return;
            drawn.Enqueue(j.HoursDone);
            if (j.HoursDone == 5 && Interlocked.Exchange(ref blocked, 1) == 0) { entered.Release(); hold.Wait(TimeSpan.FromSeconds(30)); }
        };
        var job = (await jobs.StartAsync(_st.Station, new GenerationRequestDto(From, From.AddDays(5), Seed: 1, LogListId: LogListDto.MainId, AllLists: false), "prog", null)).Job!;
        job.HoursTotal.Should().Be(120);
        (await entered.WaitAsync(TimeSpan.FromSeconds(30))).Should().BeTrue("la boucle des heures est atteinte");

        var sw = System.Diagnostics.Stopwatch.StartNew();
        var stopping = jobs.DisposeAsync();
        hold.Release();
        await stopping;
        sw.Stop();
        _out.WriteLine($"arrêt du serveur en pleine liste : {sw.Elapsed.TotalMilliseconds:F0} ms");
        sw.Elapsed.Should().BeLessThan(TimeSpan.FromSeconds(1), "l'arrêt est vu à l'heure suivante, pas à la fin de la liste");
        drawn.Max().Should().Be(5, "aucune heure n'est tirée après l'ordre d'arrêt");
        var done = await jobs.WaitAsync(job.Id).WaitAsync(TimeSpan.FromSeconds(5));
        done.State.Should().Be(GenerationJobState.Failed);
        done.Error.Should().Be("génération interrompue par l'arrêt du serveur ; rien n'a été écrit (« Liste principale » n'a pas été modifiée).");
        using var db = _st.Db();
        (await db.ServerSettings.CountAsync(s => s.Key == GenerationLock.Key(_st.StationId))).Should().Be(0, "le verrou est rendu avant la fin de l'attente d'arrêt");
        (await db.LogHours.CountAsync(h => h.StationId == _st.StationId)).Should().Be(0, "la transaction de la liste n'est pas validée");
        (await db.Audit.SingleAsync(a => a.Action == "log.generate")).Success.Should().BeFalse();
    }

    [Fact]
    public async Task The_same_token_with_another_request_is_never_taken_for_the_first_generation()
    {
        await using var jobs = Jobs();
        var first = (await jobs.StartAsync(_st.Station, new GenerationRequestDto(From, From.AddHours(2), Seed: 1, AllLists: true, JobToken: "jeton"), "prog", null)).Job!;
        (await jobs.WaitAsync(first.Id).WaitAsync(TimeSpan.FromSeconds(30))).State.Should().Be(GenerationJobState.Succeeded);
        var other = await jobs.StartAsync(_st.Station, new GenerationRequestDto(From.AddHours(2), From.AddHours(4), Seed: 1, AllLists: true, JobToken: "jeton"), "prog", null);
        other.Existing.Should().BeFalse("même jeton, autre demande : une autre génération");
        other.Job!.Id.Should().NotBe(first.Id);
        other.Job.Request.FromUtc.Should().Be(From.AddHours(2));
        (await jobs.WaitAsync(other.Job.Id).WaitAsync(TimeSpan.FromSeconds(30))).State.Should().Be(GenerationJobState.Succeeded);
        var replay = await jobs.StartAsync(_st.Station, new GenerationRequestDto(From.AddHours(2), From.AddHours(4), Seed: 1, AllLists: true, JobToken: "jeton"), "prog", null);
        (replay.Existing, replay.Job!.Id).Should().Be((true, other.Job.Id), "même jeton, même demande : la même génération");
    }

    private sealed class Sync<T> : IProgress<T>
    {
        public readonly List<T> Seen = new();
        public void Report(T value) { lock (Seen) Seen.Add(value); }
    }

    [Fact]
    public async Task Generation_reports_every_hour_in_list_order_up_to_the_total()
    {
        var progress = new Sync<GenerationStepReport>();
        var report = await new SchedulingService(_st.Db).GenerateHeldAsync(_st.StationId, From, From.AddHours(6),
            new GenerationOptions(Seed: 1, AllLists: true, Progress: progress));

        report.HoursGenerated.Should().Be(18, "trois listes de six heures");
        var seen = progress.Seen;
        seen.Should().OnlyContain(r => r.HoursTotal == 18 && r.ListCount == 3);
        seen.Select(r => r.HoursDone).Should().BeInAscendingOrder("l'avancement ne recule jamais");
        seen.Select(r => r.ListName).Distinct().Where(n => n is not null).Should().Equal("Écran pub H15", "Écran pub H45", "Liste principale");
        var generating = seen.Where(r => r.Step == GenerationStep.Generating).ToList();
        generating.Should().HaveCount(18, "une fois par heure tiree");
        generating.Where(r => r.ListIndex == 3).Select(r => r.HourUtc).Should().Equal(Enumerable.Range(0, 6).Select(h => (DateTime?)From.AddHours(h)));
        seen.Count(r => r.Step == GenerationStep.Preparing).Should().Be(3);
        seen.Count(r => r.Step == GenerationStep.Saving).Should().Be(3, "une ecriture par liste");
        seen.Where(r => r.Step == GenerationStep.Saving).Select(r => r.HoursDone).Should().Equal(6, 12, 18);
        seen.Where(r => r.ListIndex == 2).Should().OnlyContain(r => r.ListsWritten == 1, "le premier ecran est ecrit quand le second commence");
        seen.Last().Step.Should().Be(GenerationStep.Finishing);
        seen.Last().ListsWritten.Should().Be(3);
    }

    [Fact]
    public async Task A_tracked_generation_runs_on_after_the_request_and_ends_with_its_report_and_one_audit_line()
    {
        await using var jobs = Jobs();
        using var hold = new SemaphoreSlim(0);
        var seen = new List<GenerationJobDto>();
        jobs.ProgressHookForTests = j =>
        {
            lock (seen) seen.Add(j);
            if (j is { Step: GenerationStep.Generating, ListIndex: 3, HoursDone: 14 }) hold.Wait(TimeSpan.FromSeconds(30));
        };
        using var request = new CancellationTokenSource();
        var start = await jobs.StartAsync(_st.Station, new GenerationRequestDto(From, From.AddHours(6), Overwrite: true, KeepManual: true, Seed: 1, AllLists: true), "prog", "10.1.2.3", request.Token);
        // Le poste coupe (delai, mandataire, reseau) juste apres le lancement : la generation n'en depend pas.
        request.Cancel();
        start.Refusal.Should().BeNull();
        var job = start.Job!;
        job.State.Should().Be(GenerationJobState.Running);
        job.HoursTotal.Should().Be(18);
        job.RequestedBy.Should().Be("prog");

        await WaitUntil(() => jobs.Current(_st.StationId) is { HoursDone: 14 }, "la generation atteint la liste principale");
        var running = jobs.Get(_st.StationId, job.Id)!;
        running.State.Should().Be(GenerationJobState.Running);
        running.ListName.Should().Be("Liste principale");
        (running.ListIndex, running.ListCount).Should().Be((3, 3));
        TrackedGeneration.Progress(running, GridResolver.FindTimeZone("Europe/Paris")).Should().Be("Liste principale (3/3) : 14 heures sur 18 · mar. 10/11 01:00");

        hold.Release();
        var done = await jobs.WaitAsync(job.Id).WaitAsync(TimeSpan.FromSeconds(30));
        done.State.Should().Be(GenerationJobState.Succeeded);
        done.Report!.HoursGenerated.Should().Be(18);
        done.Report.Lists!.Select(l => l.Name).Should().Equal("Liste principale", "Écran pub H15", "Écran pub H45");
        (done.HoursDone, done.Step).Should().Be((18, GenerationStep.Done));
        done.FinishedUtc.Should().NotBeNull();
        jobs.Current(_st.StationId)!.Id.Should().Be(job.Id, "la derniere generation reste lisible (poste qui revient)");
        jobs.Running(_st.StationId).Should().BeNull();
        using var db = _st.Db();
        (await db.LogHours.CountAsync(h => h.StationId == _st.StationId)).Should().Be(18);
        var audit = await db.Audit.Where(a => a.Action == "log.generate").ToListAsync();
        audit.Should().ContainSingle().Which.Should().Match<AuditRow>(a => a.User == "prog" && a.Success && a.RemoteAddress == "10.1.2.3"
            && a.Details!.StartsWith("toutes les listes 2026-11-09 23:00:00Z -> 2026-11-10 05:00:00Z : 18 h, "));
        (await db.ServerSettings.CountAsync(s => s.Key == GenerationLock.Key(_st.StationId))).Should().Be(0, "le verrou est rendu");
    }

    [Fact]
    public async Task A_second_generation_is_refused_at_once_with_who_since_when_and_where_the_first_is()
    {
        await using var jobs = Jobs();
        using var hold = new SemaphoreSlim(0);
        jobs.ProgressHookForTests = j => { if (j is { Step: GenerationStep.Generating, HoursDone: 4 }) hold.Wait(TimeSpan.FromSeconds(30)); };
        var first = (await jobs.StartAsync(_st.Station, new GenerationRequestDto(From, From.AddHours(6), Seed: 1, AllLists: true, JobToken: "poste-a"), "prog", "10.1.2.3")).Job!;
        await WaitUntil(() => jobs.Current(_st.StationId) is { HoursDone: 4 }, "la premiere generation tourne");

        var sw = System.Diagnostics.Stopwatch.StartNew();
        var second = await jobs.StartAsync(_st.Station, new GenerationRequestDto(From, From.AddHours(6), AllLists: true, JobToken: "poste-b"), "mael", "10.9.9.9");
        sw.Elapsed.Should().BeLessThan(TimeSpan.FromSeconds(2), "le refus est immediat");
        second.Job.Should().BeNull();
        second.Running!.Id.Should().Be(first.Id);
        second.Refusal.Should().StartWith("Une génération est déjà en cours pour cette station : lancée par prog (10.1.2.3) à ")
            .And.Contain(", 4 heures sur 18 (Écran pub H15). Attendez qu'elle se termine");
        // Meme demande, meme jeton (reponse perdue, rejeu) : la meme generation, pas un refus.
        var again = await jobs.StartAsync(_st.Station, new GenerationRequestDto(From, From.AddHours(6), Seed: 1, AllLists: true, JobToken: "poste-a"), "prog", "10.1.2.3");
        (again.Job!.Id, again.Existing).Should().Be((first.Id, true));
        // Les autres generations (nuit, ligne de commande, « Régénérer l'heure ») trouvent le verrou tenu.
        var regenerate = () => new SchedulingService(_st.Db).RegenerateHourAsync(_st.StationId, From, lockWait: TimeSpan.FromMilliseconds(300));
        (await regenerate.Should().ThrowAsync<GenerationBusyException>()).Which.Message.Should().Contain("prog (10.1.2.3) depuis");
        jobs.BusyText(_st.Station).Should().StartWith("Une génération est déjà en cours pour cette station : lancée par prog (10.1.2.3)");

        hold.Release();
        (await jobs.WaitAsync(first.Id).WaitAsync(TimeSpan.FromSeconds(30))).State.Should().Be(GenerationJobState.Succeeded);
        jobs.BusyText(_st.Station).Should().BeNull();
        var third = await jobs.StartAsync(_st.Station, new GenerationRequestDto(From, From.AddHours(1), Seed: 2, AllLists: true), "mael", null);
        third.Job.Should().NotBeNull("une fois la premiere finie, la suivante part");
        (await jobs.WaitAsync(third.Job!.Id).WaitAsync(TimeSpan.FromSeconds(30))).State.Should().Be(GenerationJobState.Succeeded);
    }

    [Fact]
    public async Task A_lock_held_elsewhere_refuses_the_start_with_its_holder_and_nothing_runs()
    {
        await using var jobs = Jobs();
        await using (await GenerationLock.AcquireAsync(_st.Db, _st.StationId, "génération automatique", TimeSpan.Zero))
        {
            var start = await jobs.StartAsync(_st.Station, new GenerationRequestDto(From, From.AddHours(2), AllLists: true), "prog", null);
            start.Job.Should().BeNull();
            start.Running.Should().BeNull("ce n'est pas une generation suivie");
            start.Refusal.Should().StartWith("Une génération est déjà en cours pour cette station (génération automatique depuis ");
        }
        jobs.Current(_st.StationId).Should().BeNull();
        using var db = _st.Db();
        (await db.LogHours.CountAsync()).Should().Be(0);
    }

    [Fact]
    public async Task Stopping_the_server_mid_way_keeps_the_written_lists_and_says_which()
    {
        var jobs = Jobs();
        using var hold = new SemaphoreSlim(0);
        using var entered = new SemaphoreSlim(0);
        int blocked = 0;
        // Retenue une seule fois, dans la boucle de la liste principale : l'arret tombe en pleine liste.
        jobs.ProgressHookForTests = j =>
        {
            if (j is { Step: GenerationStep.Generating, ListIndex: 3 } && Interlocked.Exchange(ref blocked, 1) == 0) { entered.Release(); hold.Wait(TimeSpan.FromSeconds(30)); }
        };
        var job = (await jobs.StartAsync(_st.Station, new GenerationRequestDto(From, From.AddHours(3), Seed: 1, AllLists: true), "prog", null)).Job!;
        (await entered.WaitAsync(TimeSpan.FromSeconds(30))).Should().BeTrue("la liste principale commence");
        var stopping = jobs.DisposeAsync();
        hold.Release();
        await stopping;
        var done = await jobs.WaitAsync(job.Id).WaitAsync(TimeSpan.FromSeconds(30));
        done.State.Should().Be(GenerationJobState.Failed);
        done.Error.Should().Be("génération interrompue par l'arrêt du serveur ; « Écran pub H15 », « Écran pub H45 » ont été écrites, « Liste principale » n'a pas été modifiée.");
        using var db = _st.Db();
        (await db.LogHours.Where(h => h.StationId == _st.StationId).GroupBy(h => h.LogListId).Select(g => g.Count()).ToListAsync()).Should().Equal(3, 3);
        (await db.LogHours.CountAsync(h => h.LogListId == LogListDto.MainId)).Should().Be(0, "la transaction de la liste en cours n'est pas validee");
        (await db.Audit.SingleAsync(a => a.Action == "log.generate")).Success.Should().BeFalse();
        (await db.ServerSettings.CountAsync(s => s.Key == GenerationLock.Key(_st.StationId))).Should().Be(0, "le verrou est rendu, la nuit pourra generer");
    }

    [Fact]
    public async Task A_generation_that_does_not_stop_in_time_is_said_interrupted_and_its_lock_is_released_anyway()
    {
        // Ceinture : quoi qu'il arrive a la generation, l'arret du serveur ne laisse jamais le verrou pour une heure.
        var jobs = new GenerationJobs(_st.Db, new AuditService(_st.Db)) { StopWait = TimeSpan.FromMilliseconds(200) };
        using var hold = new SemaphoreSlim(0);
        using var entered = new SemaphoreSlim(0);
        jobs.ProgressHookForTests = j => { if (j.Step == GenerationStep.Preparing) { entered.Release(); hold.Wait(TimeSpan.FromSeconds(30)); } };
        var job = (await jobs.StartAsync(_st.Station, new GenerationRequestDto(From, From.AddHours(3), Seed: 1, AllLists: true), "prog", null)).Job!;
        (await entered.WaitAsync(TimeSpan.FromSeconds(30))).Should().BeTrue();
        try
        {
            var sw = System.Diagnostics.Stopwatch.StartNew();
            await jobs.DisposeAsync();
            sw.Elapsed.Should().BeLessThan(TimeSpan.FromSeconds(2));
            var done = await jobs.WaitAsync(job.Id).WaitAsync(TimeSpan.FromSeconds(1));
            done.State.Should().Be(GenerationJobState.Failed);
            done.Error.Should().StartWith("génération interrompue par l'arrêt du serveur ; rien n'a été écrit");
            using var db = _st.Db();
            (await db.ServerSettings.CountAsync(s => s.Key == GenerationLock.Key(_st.StationId))).Should().Be(0, "le verrou est rendu même si la génération tarde");
        }
        finally { hold.Release(int.MaxValue); }
        await WaitUntil(() => jobs.Get(_st.StationId, job.Id) is { State: GenerationJobState.Failed }, "l'état final ne bouge plus");
    }

    [Fact]
    public async Task An_hour_window_is_one_generation_over_all_the_days_and_nothing_outside_is_touched()
    {
        await using var jobs = Jobs();
        var start = await jobs.StartAsync(_st.Station, new GenerationRequestDto(From, From.AddDays(3), Seed: 4, AllLists: true, HourFrom: 6, HourTo: 9), "prog", null);
        start.Job!.HoursTotal.Should().Be(4 * 3 * 3, "4 heures par jour, 3 jours, 3 listes");
        (start.Job.Request.HourFrom, start.Job.Request.HourTo).Should().Be((6, 9));
        var done = await jobs.WaitAsync(start.Job.Id).WaitAsync(TimeSpan.FromSeconds(30));
        done.State.Should().Be(GenerationJobState.Succeeded);
        done.Report!.HoursGenerated.Should().Be(36);
        var paris = GridResolver.FindTimeZone("Europe/Paris");
        using var db = _st.Db();
        var hours = await db.LogHours.Where(h => h.StationId == _st.StationId).Select(h => h.HourStartUtc).ToListAsync();
        hours.Should().HaveCount(36).And.OnlyContain(h => TimeZoneInfo.ConvertTimeFromUtc(h, paris).Hour >= 6 && TimeZoneInfo.ConvertTimeFromUtc(h, paris).Hour <= 9);
        (await db.Audit.SingleAsync(a => a.Action == "log.generate")).Details.Should().Contain(", de 06:00 à 10:00 chaque jour");
    }

    [Fact]
    public async Task A_period_over_62_days_or_a_broken_hour_window_is_refused_before_anything_runs()
    {
        await using var jobs = Jobs();
        var tooLong = () => jobs.StartAsync(_st.Station, new GenerationRequestDto(From, From.AddDays(63), AllLists: true), "prog", null);
        (await tooLong.Should().ThrowAsync<ArgumentException>()).Which.Message.Should().Be(TrackedGeneration.TooLong);
        var window = () => jobs.StartAsync(_st.Station, new GenerationRequestDto(From, From.AddDays(1), AllLists: true, HourFrom: 9, HourTo: 6), "prog", null);
        await window.Should().ThrowAsync<ArgumentException>();
        jobs.Current(_st.StationId).Should().BeNull();
        // 62 jours passent (un changement d'heure au milieu compte une heure de plus).
        var max = await jobs.StartAsync(_st.Station, new GenerationRequestDto(From, From.AddDays(62).AddHours(1), Overwrite: false, AllLists: true, LogListId: 0), "prog", null);
        max.Job.Should().NotBeNull("l'arrêt du serveur, à la fin du test, l'interrompt en moins d'une seconde");
    }

    private static async Task WaitUntil(Func<bool> condition, string what)
    {
        var sw = System.Diagnostics.Stopwatch.StartNew();
        while (!condition())
        {
            if (sw.Elapsed > TimeSpan.FromSeconds(30)) throw new TimeoutException(what);
            await Task.Delay(10);
        }
    }
}
