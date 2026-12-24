using System.Net;
using System.Net.Http.Headers;
using System.Net.Http.Json;
using FluentAssertions;
using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Radio.Server.Tests.Scheduling;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>
/// Generation longue (contrat 1.27) sur un vrai Kestrel : POST S/log/generate/jobs rend la main tout de suite (202), l'etat se relit
/// heure par heure jusqu'au rapport ; une seconde generation, l'ancienne route et « Régénérer l'heure » sont refuses tout de suite (409
/// generation_busy, qui et depuis quand) ; un poste 1.26 garde l'ancienne route et son rapport ; un poste qui coupe (delai de 15 s, mandataire) ne
/// coupe pas la generation, qui va au bout et ecrit son audit ; une generation inconnue (serveur redemarre) repond 404 « génération inconnue ».
/// </summary>
public sealed class GenerationJobsApiTests : IAsyncLifetime
{
    private static readonly DateTime From = new(2026, 11, 9, 23, 0, 0, DateTimeKind.Utc);
    private const string S = "/api/stations/RADIO";
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-genjobs-api-" + Guid.NewGuid().ToString("N"));
    private GenerationStation _st = null!;
    private ApiServer _api = null!;
    private readonly Xunit.Abstractions.ITestOutputHelper _out;
    public GenerationJobsApiTests(Xunit.Abstractions.ITestOutputHelper output) => _out = output;

    public async Task InitializeAsync()
    {
        _st = await GenerationStation.CreateAsync();
        var users = new UserService(_st.Db);
        await users.UpsertAsync(new UserUpsertRequest("prog", "Programmateur", "motdepasse6", UserRole.Programmer, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("mael", "Maël", "motdepasse7", UserRole.Programmer, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("visiteur", "Visiteur", "motdepasse3", UserRole.Observer, true, null));
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"), new ApiContext { Db = _st.Db, VoiceTrackRoot = Path.Combine(_dir, "vt"), ServerVersion = "test" });
    }

    public async Task DisposeAsync()
    {
        await _api.DisposeAsync();
        _st.Dispose();
        SqliteConnection.ClearAllPools();
        try { Directory.Delete(_dir, true); } catch (Exception) { }
    }

    private async Task<ApiClient> LoginAsync(string user, string password)
    {
        var client = new ApiClient(_api.BaseAddress);
        await client.LoginAsync(user, password, "test");
        return client;
    }

    /// <summary>Un poste qui parle un contrat donne (« 1.26 » : poste d'avant la generation suivie) avec le jeton d'une session, et son propre delai.</summary>
    private async Task<HttpClient> RawAsync(string user, string password, string contract, TimeSpan? timeout = null)
    {
        using var api = await LoginAsync(user, password);
        var http = new HttpClient { BaseAddress = _api.BaseAddress, Timeout = timeout ?? TimeSpan.FromSeconds(100) };
        http.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", api.Token);
        http.DefaultRequestHeaders.Add("X-Radio-Contract", contract);
        return http;
    }

    private static async Task<GenerationJobDto> PollAsync(ApiClient api, string id)
    {
        var sw = System.Diagnostics.Stopwatch.StartNew();
        while (true)
        {
            var job = await api.GetAsync<GenerationJobDto>($"{S}/log/generate/jobs/{id}");
            if (job.State != GenerationJobState.Running) return job;
            if (sw.Elapsed > TimeSpan.FromSeconds(60)) throw new TimeoutException("la generation ne finit pas");
            await Task.Delay(20);
        }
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

    [Fact]
    public async Task A_tracked_generation_answers_at_once_then_reads_hour_by_hour_up_to_its_report()
    {
        ContractVersion.Minor.Should().BeGreaterThanOrEqualTo(TrackedGeneration.FirstContractMinor);
        using var prog = await LoginAsync("prog", "motdepasse6");
        var seen = new List<int>();
        _api.Generations.ProgressHookForTests = j => { lock (seen) seen.Add(j.HoursDone); Thread.Sleep(5); };
        var request = new GenerationRequestDto(From, From.AddDays(1), Overwrite: true, KeepManual: true, Seed: 3, AllLists: true, JobToken: "poste-1");
        using var http = await RawAsync("prog", "motdepasse6", ContractVersion.Full);
        using var response = await http.PostAsJsonAsync($"{S}/log/generate/jobs", request, ApiClient.Json);
        response.StatusCode.Should().Be(HttpStatusCode.Accepted, "la requete rend la main sans attendre la fin");
        var started = (await response.Content.ReadFromJsonAsync<GenerationJobDto>(ApiClient.Json))!;
        started.State.Should().Be(GenerationJobState.Running);
        (started.HoursTotal, started.ListCount).Should().Be((72, 3));
        started.Request.JobToken.Should().Be("poste-1");
        started.Request.AllLists.Should().BeTrue();

        // Le meme jeton une seconde fois (reponse perdue) : la meme generation, 200.
        var replay = await prog.PostAsync<GenerationJobDto>($"{S}/log/generate/jobs", request);
        replay.Id.Should().Be(started.Id);

        var done = await PollAsync(prog, started.Id);
        done.State.Should().Be(GenerationJobState.Succeeded);
        done.Report!.HoursGenerated.Should().Be(72);
        done.HoursDone.Should().Be(72);
        lock (seen) seen.Should().BeInAscendingOrder().And.Contain(72);
        var current = await prog.GetAsync<GenerationJobDto>($"{S}/log/generate/jobs/current");
        (current.Id, current.State).Should().Be((started.Id, GenerationJobState.Succeeded));
        using var visiteur = await LoginAsync("visiteur", "motdepasse3");
        (await visiteur.GetAsync<GenerationJobDto>($"{S}/log/generate/jobs/{started.Id}")).State.Should().Be(GenerationJobState.Succeeded, "lire l'etat demande seulement de voir la programmation");
        using var db = _st.Db();
        (await db.Audit.CountAsync(a => a.Action == "log.generate" && a.User == "prog" && a.Success)).Should().Be(1, "l'audit est ecrit une fois, par la generation");
    }

    [Fact]
    public async Task While_a_generation_runs_every_other_generation_is_refused_at_once_with_the_stable_code()
    {
        using var hold = new SemaphoreSlim(0);
        // Retenue entre deux listes, hors transaction : la base SQLite des tests n'a qu'un ecrivain a la fois (MariaDB n'a pas cette limite).
        _api.Generations.ProgressHookForTests = j => { if (j is { Step: GenerationStep.Preparing, ListIndex: 2 }) hold.Wait(TimeSpan.FromSeconds(30)); };
        using var prog = await LoginAsync("prog", "motdepasse6");
        using var mael = await LoginAsync("mael", "motdepasse7");
        var started = await prog.PostAsync<GenerationJobDto>($"{S}/log/generate/jobs", new GenerationRequestDto(From, From.AddDays(1), Seed: 1, AllLists: true));
        await WaitUntil(() => _api.Generations.Current(_st.StationId) is { Step: GenerationStep.Preparing, ListIndex: 2 }, "generation retenue");
        try
        {
            var running = await mael.GetAsync<GenerationJobDto>($"{S}/log/generate/jobs/current");
            (running.Id, running.State, running.HoursDone, running.RequestedBy).Should().Be((started.Id, GenerationJobState.Running, 24, "prog"));

            async Task<ApiErrorDto> Refused(Func<Task> call)
            {
                var sw = System.Diagnostics.Stopwatch.StartNew();
                var ex = (await call.Should().ThrowAsync<ApiException>()).Which;
                sw.Elapsed.Should().BeLessThan(TimeSpan.FromSeconds(3), "le refus arrive bien avant le delai d'un poste");
                ex.Status.Should().Be(HttpStatusCode.Conflict);
                ex.Error!.Code.Should().Be(ApiErrorCodes.GenerationBusy);
                ex.Error!.Detail.Should().StartWith("Une génération est déjà en cours pour cette station : lancée par prog (").And.Contain("24 heures sur 72");
                return ex.Error;
            }
            await Refused(() => mael.PostAsync<GenerationJobDto>($"{S}/log/generate/jobs", new GenerationRequestDto(From, From.AddDays(1), AllLists: true)));
            await Refused(() => mael.PostAsync<GenerationReportDto>($"{S}/log/generate", new GenerationRequestDto(From, From.AddDays(1), AllLists: true)));
            await Refused(() => mael.PostAsync<GenerationReportDto>($"{S}/log/hours/{From.AddHours(5):O}/regenerate?list=0", new { }));
        }
        finally { hold.Release(); }
        (await PollAsync(prog, started.Id)).State.Should().Be(GenerationJobState.Succeeded);
    }

    [Fact]
    public async Task A_1_26_post_keeps_the_old_route_and_its_report()
    {
        using var old = await RawAsync("prog", "motdepasse6", "1.26");
        using var response = await old.PostAsJsonAsync($"{S}/log/generate", new GenerationRequestDto(From, From.AddHours(4), Seed: 2, AllLists: true), ApiClient.Json);
        response.StatusCode.Should().Be(HttpStatusCode.OK);
        var report = (await response.Content.ReadFromJsonAsync<GenerationReportDto>(ApiClient.Json))!;
        report.HoursGenerated.Should().Be(12);
        report.Lists.Should().HaveCount(3);
        using var db = _st.Db();
        (await db.Audit.SingleAsync(a => a.Action == "log.generate")).Details.Should().StartWith("toutes les listes 2026-11-09 23:00:00Z -> 2026-11-10 03:00:00Z : 12 h, ");
    }

    [Fact]
    public async Task A_post_that_gives_up_after_its_delay_does_not_stop_the_generation_which_ends_and_writes_its_audit()
    {
        // Le cas du 09/11 : le poste abandonne au bout de son delai (ici 300 ms au lieu de 15 s), la generation, elle, tourne encore.
        using var hold = new SemaphoreSlim(0);
        _api.Generations.ProgressHookForTests = j => { if (j is { Step: GenerationStep.Generating, HoursDone: 10 }) hold.Wait(TimeSpan.FromSeconds(30)); };
        using var old = await RawAsync("prog", "motdepasse6", "1.26", TimeSpan.FromMilliseconds(300));
        var cut = () => old.PostAsJsonAsync($"{S}/log/generate", new GenerationRequestDto(From, From.AddDays(1), Seed: 2, AllLists: true), ApiClient.Json);
        await cut.Should().ThrowAsync<TaskCanceledException>("le poste a abandonne");
        hold.Release();
        await WaitUntil(() => _api.Generations.Current(_st.StationId) is { State: not GenerationJobState.Running }, "la generation va au bout");
        _api.Generations.Current(_st.StationId)!.State.Should().Be(GenerationJobState.Succeeded);
        using var db = _st.Db();
        (await db.LogHours.CountAsync(h => h.StationId == _st.StationId)).Should().Be(72, "toutes les heures sont ecrites");
        (await db.Audit.SingleAsync(a => a.Action == "log.generate")).Success.Should().BeTrue();
    }

    [Fact]
    public async Task An_unknown_generation_is_a_written_404_and_no_generation_is_a_204()
    {
        using var prog = await LoginAsync("prog", "motdepasse6");
        using var http = await RawAsync("prog", "motdepasse6", ContractVersion.Full);
        using (var none = await http.GetAsync($"{S}/log/generate/jobs/current")) none.StatusCode.Should().Be(HttpStatusCode.NoContent);
        var ex = (await FluentActions.Awaiting(() => prog.GetAsync<GenerationJobDto>($"{S}/log/generate/jobs/0123456789abcdef")).Should().ThrowAsync<ApiException>()).Which;
        ex.Status.Should().Be(HttpStatusCode.NotFound);
        ex.Error!.Error.Should().Be("génération inconnue", "un 404 avec un message : la route existe, la generation non (serveur redemarre)");
    }

    [Fact]
    public async Task Stopping_the_server_during_a_generation_takes_well_under_a_second_and_leaves_no_lock()
    {
        // L'arret du serveur passe avant celui de l'antenne dans la marge de Kubernetes (30 s) : une generation en cours, et un poste 1.26 qui l'attend
        // dans sa requete, ne doivent pas le retenir.
        var api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"), new ApiContext { Db = _st.Db, VoiceTrackRoot = Path.Combine(_dir, "vt2"), ServerVersion = "test" });
        using var hold = new SemaphoreSlim(0);
        using var entered = new SemaphoreSlim(0);
        int blocked = 0;
        api.Generations.ProgressHookForTests = j =>
        {
            if (j is { Step: GenerationStep.Generating, ListIndex: 3 } && Interlocked.Exchange(ref blocked, 1) == 0) { entered.Release(); hold.Wait(TimeSpan.FromSeconds(30)); }
        };
        using var login = new ApiClient(api.BaseAddress);
        await login.LoginAsync("prog", "motdepasse6", "test");
        using var old = new HttpClient { BaseAddress = api.BaseAddress, Timeout = TimeSpan.FromSeconds(60) };
        old.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", login.Token);
        old.DefaultRequestHeaders.Add("X-Radio-Contract", "1.26");
        var waiting = old.PostAsJsonAsync($"{S}/log/generate", new GenerationRequestDto(From, From.AddDays(3), Seed: 2, AllLists: true), ApiClient.Json);
        (await entered.WaitAsync(TimeSpan.FromSeconds(30))).Should().BeTrue("la liste principale est en cours");

        var sw = System.Diagnostics.Stopwatch.StartNew();
        var stopping = api.DisposeAsync().AsTask();
        hold.Release();
        await stopping;
        sw.Stop();
        _out.WriteLine($"arrêt complet de l'API, génération en cours et poste 1.26 en attente : {sw.Elapsed.TotalMilliseconds:F0} ms");
        sw.Elapsed.Should().BeLessThan(TimeSpan.FromSeconds(1), $"arrêt complet de l'API en {sw.Elapsed.TotalMilliseconds:F0} ms");
        using (var db = _st.Db())
        {
            (await db.ServerSettings.CountAsync(s => s.Key == GenerationLock.Key(_st.StationId))).Should().Be(0, "le verrou est rendu : la nuit et le chargement des heures vides pourront générer");
            (await db.LogHours.CountAsync(h => h.StationId == _st.StationId && h.LogListId == LogListDto.MainId)).Should().Be(0, "la liste en cours n'est pas écrite");
        }
        try
        {
            using var answer = await waiting;
            answer.StatusCode.Should().Be(HttpStatusCode.InternalServerError, "le poste qui attendait apprend que la génération s'est arrêtée");
        }
        catch (HttpRequestException) { } // ou la liaison est fermee par l'arret
    }

    [Fact]
    public async Task More_than_62_days_is_a_written_400_on_both_routes()
    {
        using var prog = await LoginAsync("prog", "motdepasse6");
        foreach (string route in new[] { $"{S}/log/generate/jobs", $"{S}/log/generate" })
        {
            var ex = (await FluentActions.Awaiting(() => prog.PostAsync<GenerationJobDto>(route, new GenerationRequestDto(From, From.AddDays(70), AllLists: true))).Should().ThrowAsync<ApiException>()).Which;
            ex.Status.Should().Be(HttpStatusCode.BadRequest, route);
            ex.Error!.Detail.Should().Be(TrackedGeneration.TooLong);
        }
        _api.Generations.Current(_st.StationId).Should().BeNull("rien n'est lancé");
    }

    [Fact]
    public async Task Starting_a_generation_needs_the_right_to_generate()
    {
        using var visiteur = await LoginAsync("visiteur", "motdepasse3");
        var ex = (await FluentActions.Awaiting(() => visiteur.PostAsync<GenerationJobDto>($"{S}/log/generate/jobs", new GenerationRequestDto(From, From.AddHours(1)))).Should().ThrowAsync<ApiException>()).Which;
        ex.Status.Should().Be(HttpStatusCode.Forbidden);
        ex.Error!.Code.Should().Be(ApiErrorCodes.PermissionDenied);
    }
}
