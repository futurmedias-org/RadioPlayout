using System.Collections.Concurrent;
using System.Net;
using System.Text.Json;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.Input.Raw;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Generation longue (contrat 1.27, complement ADR-0011 du 2026-11-09). Le 09/11 a 12:28, sur 22 jours et trois listes, le poste a ecrit
/// en rouge « Génération refusée : The request was canceled due to the configured HttpClient.Timeout of 15 seconds elapsing. » alors que le serveur
/// generait 1545 heures en 64 s. Ici, devant un faux serveur : le poste ne dit jamais « refusée » quand le serveur travaille peut-etre ; avec un serveur
/// 1.27 il suit la generation heure par heure jusqu'au rapport, survit a une coupure du reseau, retrouve une generation apres fermeture, suit celle d'un
/// autre poste au lieu d'en lancer une seconde ; avec un serveur 1.26 il garde l'ancienne route avec un delai long et dit « peut-être » quand la
/// reponse ne vient pas.
/// </summary>
public sealed class LongGenerationTests
{
    private static readonly DateTime From = new(2026, 11, 8, 23, 0, 0, DateTimeKind.Utc); // lundi 09/11 00:00 a Paris
    private static readonly TimeZoneInfo Paris = TimeZoneInfo.FindSystemTimeZoneById("Europe/Paris");
    private const string Log = "/api/stations/RADIO/log";

    private static readonly LogListDto[] Lists = { LogListDto.Main(1), new(1, 1, "PUB15", "Écran pub H15", 15, 1), new(2, 1, "PUB45", "Écran pub H45", 45, 2) };

    private static GenerationPreviewDto Preview() => new(1, 0, From, From.AddDays(1),
        Enumerable.Range(0, 24).Select(h => new GenerationPreviewHourDto(From.AddHours(h), 1, "Standard", true, 0, false, null)).ToList());

    private static GenerationReportDto Report(int perList = 24) => new(1, From, From.AddDays(1), perList * 3, 0, perList * 40,
        new[] { new ScheduleConflictDto(ScheduleConflictKind.EmptySource, ConflictSeverity.Error, From, 3, "Source vide", null, null) }, 4.2,
        new[] { new GenerationListReportDto(0, "MAIN", "Liste principale", perList, 0, perList * 34), new GenerationListReportDto(1, "PUB15", "Écran pub H15", perList, 0, perList * 3), new GenerationListReportDto(2, "PUB45", "Écran pub H45", perList, 0, perList * 3) });

    private static GenerationJobDto Job(string id, GenerationJobState state, int done, string by = "julie", GenerationReportDto? report = null, string? error = null, int index = 3)
        => new(id, 1, state, by, "10.0.0.5", DateTime.UtcNow.AddSeconds(-20), state == GenerationJobState.Running ? null : DateTime.UtcNow,
            new GenerationRequestDto(From, From.AddDays(1), AllLists: true, JobToken: "jeton"), state == GenerationJobState.Succeeded ? GenerationStep.Done : GenerationStep.Generating,
            72, done, index switch { 1 => "Écran pub H15", 2 => "Écran pub H45", _ => "Liste principale" }, index, 3, From.AddHours(done % 24), report, error);

    private static HttpResponseMessage Busy(string detail) => FakeApiServer.Ok(new ApiErrorDto("génération en cours", detail, null, ApiErrorCodes.GenerationBusy), HttpStatusCode.Conflict);

    /// <summary>Faux serveur : apercu, puis les routes donnees ; contrat annonce a la connexion.</summary>
    private static async Task<(GenerateViewModel Vm, ApiLogStore Store, FakeApiServer Server, ApiClient Api)> OpenAsync(string contract,
        Func<HttpMethod, string, string?, HttpResponseMessage?> routes, TimeSpan? ordinaryDelay = null, Func<ApiClient, ApiLogStore>? makeStore = null)
    {
        var server = FakeApiServer.Modern((m, p, b) => m == HttpMethod.Get && p.StartsWith(Log + "/generate/preview", StringComparison.Ordinal) ? FakeApiServer.Ok(Preview()) : routes(m, p, b), contract);
        var api = new ApiClient(new Uri("http://serveur.test/"), timeout: ordinaryDelay, handler: server);
        await api.LoginAsync("julie", "secret");
        var store = makeStore?.Invoke(api) ?? new ApiLogStore(api, "RADIO") { GenerationPollInterval = TimeSpan.Zero };
        var vm = new GenerateViewModel(store, 1, Paris, Lists, 0, new DateOnly(2026, 11, 9)) { Overwrite = true };
        await vm.PreviewCommand.ExecuteAsync(null);
        vm.HasPreview.Should().BeTrue();
        vm.IsAllLists.Should().BeTrue("toutes les listes, comme le 09/11");
        return (vm, store, server, api);
    }

    // ------------------------------------------------------------------ le defaut du 09/11, et un serveur 1.26

    [Fact]
    public async Task A_generation_answered_after_the_ordinary_delay_is_never_reported_as_refused()
    {
        // Le delai ordinaire du poste (15 s) est ramene a 200 ms ; le serveur 1.26 met 800 ms (64 s le 09/11) et genere tout. Avant le correctif :
        // « Génération refusée : The request was canceled due to the configured HttpClient.Timeout of 0,2 seconds elapsing. »
        var (vm, store, server, api) = await OpenAsync("1.26", (m, p, _) => m == HttpMethod.Post && p == Log + "/generate" ? FakeApiServer.Ok(Report()) : null, TimeSpan.FromMilliseconds(200));
        using var _ = api;
        server.Latency = p => p == Log + "/generate" ? TimeSpan.FromMilliseconds(800) : TimeSpan.Zero;
        store.TracksGenerations.Should().BeFalse();
        await vm.RunCommand.ExecuteAsync(null);

        vm.Status.Should().NotContain("refusée", "le serveur a tout généré : le poste ne doit jamais dire « refusée »");
        vm.HasReport.Should().BeTrue("le poste attend la fin et affiche le vrai résultat");
        vm.ReportText.Should().StartWith("72 heures générées (Liste principale 24 · Écran pub H15 24 · Écran pub H45 24)");
        vm.Groups.Should().ContainSingle(g => g.IsError);
        server.Requests.Should().NotContain(r => r.PathAndQuery.Contains("/generate/jobs", StringComparison.Ordinal), "un serveur 1.26 ne connaît pas la génération suivie");
        server.Requests.Single(r => r.Method == HttpMethod.Post && r.PathAndQuery == Log + "/generate").Body.Should().NotContain("jobToken\":\"", "l'ancienne route ne reçoit pas de jeton");
    }

    [Fact]
    public async Task A_server_announcing_1_27_without_the_tracked_route_generates_whole_days_through_the_old_route_but_never_an_hour_window()
    {
        // Copie du serveur gardee dans ce depot (tests d'integration) : contrat 1.27 annonce, routes /generate/jobs absentes (404 du routage, sans corps).
        // Rien n'a demarre : l'ancienne route fait la generation. Une plage d'heures, elle, n'y passe jamais : l'ancienne route l'ignorerait.
        var (vm, store, server, api) = await OpenAsync("1.27", (m, p, _) => m == HttpMethod.Post && p == Log + "/generate" ? FakeApiServer.Ok(Report()) : null);
        using var _ = api;
        store.TracksGenerations.Should().BeTrue();
        (await store.CurrentGenerationAsync(1)).Should().BeNull("route absente : aucune génération suivie à retrouver");
        await vm.RunCommand.ExecuteAsync(null);

        vm.HasReport.Should().BeTrue("l'ancienne route a tout généré");
        vm.ReportText.Should().StartWith("72 heures générées");
        server.Requests.Should().Contain(r => r.Method == HttpMethod.Post && r.PathAndQuery == Log + "/generate/jobs");
        server.Requests.Single(r => r.Method == HttpMethod.Post && r.PathAndQuery == Log + "/generate").Body.Should().NotContain("jobToken\":\"");

        int legacyBefore = server.Requests.Count(r => r.Method == HttpMethod.Post && r.PathAndQuery == Log + "/generate");
        vm.HourFrom = 6;
        vm.HourTo = 9;
        await vm.PreviewCommand.ExecuteAsync(null);
        await vm.RunCommand.ExecuteAsync(null);
        server.Requests.Count(r => r.Method == HttpMethod.Post && r.PathAndQuery == Log + "/generate").Should().Be(legacyBefore, "une plage d'heures ne passe jamais par l'ancienne route sur ce serveur");
    }

    [Fact]
    public async Task A_1_26_server_that_never_answers_or_a_cutting_proxy_is_written_as_maybe_still_running_and_the_hours_are_read_again()
    {
        var (vm, _, server, api) = await OpenAsync("1.26", (m, p, _) => m == HttpMethod.Post && p == Log + "/generate" ? FakeApiServer.Ok(Report()) : null,
            makeStore: a => new ApiLogStore(a, "RADIO") { LegacyGenerationLimit = TimeSpan.FromMilliseconds(300) });
        using var _ = api;
        server.Latency = p => p == Log + "/generate" ? TimeSpan.FromSeconds(5) : TimeSpan.Zero;
        int completed = 0;
        vm.Completed += () => completed++;
        int previewsBefore = server.Requests.Count(r => r.PathAndQuery.StartsWith(Log + "/generate/preview", StringComparison.Ordinal));
        await vm.RunCommand.ExecuteAsync(null);

        vm.Status.Should().Be(TrackedGeneration.Unknown).And.NotContain("refusée");
        vm.IsUncertain.Should().BeTrue("orange : à vérifier, pas une erreur");
        vm.HasError.Should().BeFalse();
        vm.HasReport.Should().BeFalse();
        completed.Should().Be(1, "l'éditeur relit ses heures");
        await WaitUntil(() => server.Requests.Count(r => r.PathAndQuery.StartsWith(Log + "/generate/preview", StringComparison.Ordinal)) > previewsBefore, "l'aperçu se relit tout seul");
        vm.Status.Should().Be(TrackedGeneration.Unknown, "la relecture ne remplace pas le message");

        // Un mandataire qui coupe (504) : pareil.
        server.Latency = null;
        var inner = server.Respond;
        server.Respond = (m, p, b) => m == HttpMethod.Post && p == Log + "/generate" ? new HttpResponseMessage(HttpStatusCode.GatewayTimeout) { Content = new StringContent("<html>504</html>") } : inner(m, p, b);
        await WaitUntil(() => vm.RunCommand.CanExecute(null), "relancer est possible");
        await vm.RunCommand.ExecuteAsync(null);
        vm.Status.Should().Be(TrackedGeneration.Unknown);
    }

    [Fact]
    public async Task A_1_26_conflict_is_a_true_refusal()
    {
        var (vm, _, _, api) = await OpenAsync("1.26", (m, p, _) => m == HttpMethod.Post && p == Log + "/generate"
            ? FakeApiServer.Error(HttpStatusCode.Conflict, "génération en cours", "Une génération est déjà en cours pour cette station (génération automatique depuis 03:30:02 UTC) : réessayez quand elle sera terminée.") : null);
        using var _ = api;
        await vm.RunCommand.ExecuteAsync(null);
        vm.Status.Should().Be("Génération refusée : Une génération est déjà en cours pour cette station (génération automatique depuis 03:30:02 UTC) : réessayez quand elle sera terminée.");
        vm.HasError.Should().BeTrue();
        vm.IsUncertain.Should().BeFalse();
    }

    // ------------------------------------------------------------------ serveur 1.27 : generation suivie

    [Fact]
    public async Task With_a_1_27_server_the_post_follows_the_generation_hour_by_hour_up_to_the_real_report()
    {
        int reads = 0;
        string? token = null;
        var (vm, store, server, api) = await OpenAsync("1.27", (m, p, b) =>
        {
            if (m == HttpMethod.Post && p == Log + "/generate/jobs")
            {
                token = JsonDocument.Parse(b!).RootElement.GetProperty("jobToken").GetString();
                return FakeApiServer.Ok(Job("g1", GenerationJobState.Running, 0, index: 1), HttpStatusCode.Accepted);
            }
            if (m == HttpMethod.Get && p == Log + "/generate/jobs/g1")
                return FakeApiServer.Ok(++reads switch
                {
                    1 => Job("g1", GenerationJobState.Running, 12, index: 1),
                    2 => Job("g1", GenerationJobState.Running, 36, index: 2),
                    3 => Job("g1", GenerationJobState.Running, 60),
                    _ => Job("g1", GenerationJobState.Succeeded, 72, report: Report()),
                });
            return null;
        });
        using var _ = api;
        store.TracksGenerations.Should().BeTrue();
        var texts = new ConcurrentQueue<string>();
        var fractions = new ConcurrentQueue<double>();
        var measured = new ConcurrentQueue<bool>();
        vm.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName == nameof(GenerateViewModel.ProgressText) && vm.ProgressText.Length > 0) { texts.Enqueue(vm.ProgressText); measured.Enqueue(!vm.IsProgressIndeterminate); }
            if (e.PropertyName == nameof(GenerateViewModel.ProgressFraction)) fractions.Enqueue(vm.ProgressFraction);
        };
        int completed = 0;
        vm.Completed += () => completed++;
        await vm.RunCommand.ExecuteAsync(null);

        token.Should().NotBeNullOrEmpty("un jeton par demande : renvoyée, elle retrouve la même génération");
        measured.Should().OnlyContain(m => m, "le serveur dit où il en est : la barre est mesurée");
        texts.Should().Contain("Écran pub H15 (1/3) : 12 heures sur 72 · lun. 09/11 12:00");
        texts.Should().Contain("Liste principale (3/3) : 60 heures sur 72 · lun. 09/11 12:00");
        fractions.Should().BeInAscendingOrder().And.Contain(f => f > 0.8 && f < 1);
        vm.Status.Should().StartWith("72 heures générées");
        vm.HasReport.Should().BeTrue();
        vm.ReportText.Should().StartWith("72 heures générées (Liste principale 24 · Écran pub H15 24 · Écran pub H45 24)");
        vm.IsRunning.Should().BeFalse();
        vm.IsBusy.Should().BeFalse();
        completed.Should().Be(1, "l'éditeur relit les heures");
        server.Requests.Should().NotContain(r => r.Method == HttpMethod.Post && r.PathAndQuery == Log + "/generate", "un serveur 1.27 : jamais l'ancienne route");
        server.Requests.Count(r => r.PathAndQuery == Log + "/generate/jobs/g1").Should().Be(4);
    }

    [Fact]
    public async Task A_network_loss_while_following_reconnects_without_stopping_anything_and_a_vanished_generation_is_never_refused()
    {
        int reads = 0;
        var (vm, _, server, api) = await OpenAsync("1.27", (m, p, _) =>
        {
            if (m == HttpMethod.Post && p == Log + "/generate/jobs") return FakeApiServer.Ok(Job("g2", GenerationJobState.Running, 0), HttpStatusCode.Accepted);
            if (m == HttpMethod.Get && p == Log + "/generate/jobs/g2")
            {
                reads++;
                if (reads is 2 or 3) throw new HttpRequestException("réseau coupé");
                if (reads == 4) return new HttpResponseMessage(HttpStatusCode.BadGateway);
                return FakeApiServer.Ok(reads < 5 ? Job("g2", GenerationJobState.Running, 30) : Job("g2", GenerationJobState.Succeeded, 72, report: Report()));
            }
            return null;
        });
        using var _ = api;
        var texts = new ConcurrentQueue<string>();
        vm.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(GenerateViewModel.ProgressText) && vm.ProgressText.Length > 0) texts.Enqueue(vm.ProgressText); };
        await vm.RunCommand.ExecuteAsync(null);
        texts.Should().Contain(t => t.StartsWith(TrackedGeneration.Reconnecting, StringComparison.Ordinal), "le poste dit qu'il reprend la liaison, la génération continue");
        vm.HasReport.Should().BeTrue("la liaison revient : le vrai rapport");
        vm.Status.Should().StartWith("72 heures générées");

        // Serveur redemarre entre-temps : il ne connait plus la generation (404 ecrit).
        var (lost, _, _, api2) = await OpenAsync("1.27", (m, p, _) =>
            m == HttpMethod.Post && p == Log + "/generate/jobs" ? FakeApiServer.Ok(Job("g3", GenerationJobState.Running, 5), HttpStatusCode.Accepted)
            : m == HttpMethod.Get && p == Log + "/generate/jobs/g3" ? FakeApiServer.Error(HttpStatusCode.NotFound, "génération inconnue", "ce serveur ne connaît pas (ou plus) cette génération") : null);
        using var __ = api2;
        await lost.RunCommand.ExecuteAsync(null);
        lost.Status.Should().Be(TrackedGeneration.Lost).And.NotContain("refusée");
        lost.IsUncertain.Should().BeTrue();

        // Liaison perdue trop longtemps : le poste dit qu'il ne sait pas, toujours sans « refusée ».
        var (cut, _, _, api3) = await OpenAsync("1.27", (m, p, _) =>
            m == HttpMethod.Post && p == Log + "/generate/jobs" ? FakeApiServer.Ok(Job("g4", GenerationJobState.Running, 5), HttpStatusCode.Accepted)
            : m == HttpMethod.Get && p == Log + "/generate/jobs/g4" ? throw new HttpRequestException("réseau coupé") : null,
            makeStore: a => new ApiLogStore(a, "RADIO") { GenerationPollInterval = TimeSpan.FromMilliseconds(10), GenerationLostLimit = TimeSpan.FromMilliseconds(150) });
        using var ___ = api3;
        await cut.RunCommand.ExecuteAsync(null);
        cut.Status.Should().Be(TrackedGeneration.Unknown);
        cut.IsUncertain.Should().BeTrue();
    }

    [Fact]
    public async Task A_lost_start_answer_is_sent_again_with_the_same_token_and_finds_the_same_generation()
    {
        var tokens = new List<string?>();
        var (vm, _, server, api) = await OpenAsync("1.27", (m, p, b) =>
        {
            if (m == HttpMethod.Post && p == Log + "/generate/jobs")
            {
                tokens.Add(JsonDocument.Parse(b!).RootElement.GetProperty("jobToken").GetString());
                if (tokens.Count == 1) throw new HttpRequestException("réponse perdue");
                return FakeApiServer.Ok(Job("g5", GenerationJobState.Running, 40));
            }
            return m == HttpMethod.Get && p == Log + "/generate/jobs/g5" ? FakeApiServer.Ok(Job("g5", GenerationJobState.Succeeded, 72, report: Report())) : null;
        });
        using var _ = api;
        await vm.RunCommand.ExecuteAsync(null);
        tokens.Should().HaveCount(2);
        tokens[1].Should().Be(tokens[0], "la même demande, le même jeton : le serveur rend la même génération au lieu d'en lancer une seconde");
        vm.HasReport.Should().BeTrue();
    }

    [Fact]
    public async Task A_second_generation_is_refused_by_the_server_and_the_post_follows_the_one_running_instead()
    {
        int reads = 0;
        var running = Job("g6", GenerationJobState.Running, 30, by: "mael");
        var (vm, _, server, api) = await OpenAsync("1.27", (m, p, _) =>
            m == HttpMethod.Post && p == Log + "/generate/jobs" ? Busy("Une génération est déjà en cours pour cette station : lancée par mael (10.0.0.5) à 12:28:03, 30 heures sur 72 (Liste principale). Attendez qu'elle se termine : elle se suit dans Programmation › Générer.")
            : m == HttpMethod.Get && p == Log + "/generate/jobs/current" ? FakeApiServer.Ok(running)
            : m == HttpMethod.Get && p == Log + "/generate/jobs/g6" ? FakeApiServer.Ok(++reads < 2 ? Job("g6", GenerationJobState.Running, 50, by: "mael") : Job("g6", GenerationJobState.Succeeded, 72, by: "mael", report: Report()))
            : null);
        using var _ = api;
        var texts = new ConcurrentQueue<string>();
        vm.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(GenerateViewModel.ProgressText) && vm.ProgressText.Length > 0) texts.Enqueue(vm.ProgressText); };
        await vm.RunCommand.ExecuteAsync(null);
        server.Requests.Count(r => r.Method == HttpMethod.Post && r.PathAndQuery.StartsWith(Log, StringComparison.Ordinal)).Should().Be(1, "rien n'est relancé");
        texts.Should().Contain(t => t.StartsWith("Génération lancée par mael (10.0.0.5) ", StringComparison.Ordinal) && t.Contains("50 heures sur 72"));
        // Relecture : la demande de l'utilisateur n'a jamais ete lancee ; le rapport de l'autre generation n'est pas presente comme le sien.
        vm.HasReport.Should().BeFalse("ce n'est pas la génération demandée ici");
        vm.Status.Should().StartWith("Votre génération n'a pas été lancée (une autre était en cours) : relancez-la si besoin.")
            .And.Contain("Génération lancée par mael (10.0.0.5) ").And.Contain("terminée : 72 heures générées");
        vm.HasError.Should().BeFalse();
        await WaitUntil(() => vm.HasPreview, "l'aperçu est recalculé : on voit ce qui reste à faire");
        vm.RunCommand.CanExecute(null).Should().BeTrue("on peut relancer sa génération");
    }

    [Fact]
    public async Task A_refusal_while_following_is_never_a_refused_generation()
    {
        // Relecture : un 403 pendant le suivi (code du telephone redemande, droit retire) n'a rien refuse : la generation tourne sur le serveur.
        var (vm, _, _, api) = await OpenAsync("1.27", (m, p, _) =>
            m == HttpMethod.Post && p == Log + "/generate/jobs" ? FakeApiServer.Ok(Job("g9", GenerationJobState.Running, 3), HttpStatusCode.Accepted)
            : m == HttpMethod.Get && p == Log + "/generate/jobs/g9"
                ? FakeApiServer.Ok(new ApiErrorDto("code requis", "redonnez le code à 6 chiffres de votre appli", null, ApiErrorCodes.TotpSessionRequired), HttpStatusCode.Forbidden)
            : null);
        using var _ = api;
        await vm.RunCommand.ExecuteAsync(null);
        vm.Status.Should().NotContain("refusée");
        vm.Status.Should().StartWith("Le serveur ne laisse plus ce poste suivre la génération (code requis : redonnez le code à 6 chiffres de votre appli)");
        vm.IsUncertain.Should().BeTrue("orange : la génération continue peut-être");
        vm.HasError.Should().BeFalse();
    }

    [Fact]
    public async Task An_hour_window_over_several_days_is_one_generation_on_a_1_27_server()
    {
        // Relecture : une plage d'heures faisait une generation par jour, et les jours suivants se lancaient encore la fenetre fermee.
        var bodies = new List<string>();
        var (vm, _, server, api) = await OpenAsync("1.27", (m, p, b) =>
        {
            if (m == HttpMethod.Post && p == Log + "/generate/jobs") { bodies.Add(b!); return FakeApiServer.Ok(Job("g10", GenerationJobState.Running, 0), HttpStatusCode.Accepted); }
            return m == HttpMethod.Get && p == Log + "/generate/jobs/g10" ? FakeApiServer.Ok(Job("g10", GenerationJobState.Succeeded, 36, report: Report(12))) : null;
        });
        using var _ = api;
        vm.ToDate = vm.FromDate.AddDays(2);
        vm.HourFrom = 6;
        vm.HourTo = 9;
        await vm.PreviewCommand.ExecuteAsync(null);
        await vm.RunCommand.ExecuteAsync(null);
        bodies.Should().ContainSingle("une seule génération pour les trois jours");
        using var doc = JsonDocument.Parse(bodies[0]);
        doc.RootElement.GetProperty("hourFrom").GetInt32().Should().Be(6);
        doc.RootElement.GetProperty("hourTo").GetInt32().Should().Be(9);
        doc.RootElement.GetProperty("fromUtc").GetDateTime().Should().Be(From, "lundi 00:00 à Paris");
        doc.RootElement.GetProperty("toUtc").GetDateTime().Should().Be(From.AddDays(3));
        vm.HasReport.Should().BeTrue();
    }

    [Fact]
    public async Task On_a_1_26_server_closing_the_dialog_during_a_day_by_day_generation_launches_no_further_day_and_says_so()
    {
        // Serveur ancien : une plage d'heures se genere jour par jour. Fenetre fermee : le jour en cours va au bout, les suivants ne partent pas, c'est ecrit.
        var (vm, _, server, api) = await OpenAsync("1.26", (m, p, _) => m == HttpMethod.Post && p == Log + "/generate" ? FakeApiServer.Ok(Report(4)) : null);
        using var _ = api;
        server.Latency = p => p == Log + "/generate" ? TimeSpan.FromMilliseconds(300) : TimeSpan.Zero;
        vm.ToDate = vm.FromDate.AddDays(2);
        vm.HourFrom = 6;
        vm.HourTo = 9;
        await vm.PreviewCommand.ExecuteAsync(null);
        var run = vm.RunCommand.ExecuteAsync(null);
        await WaitUntil(() => server.Requests.Any(r => r.Method == HttpMethod.Post && r.PathAndQuery == Log + "/generate"), "le premier jour est lancé");
        vm.Detach().Should().Be("Génération : jour 1 sur 3 en cours sur le serveur (il va au bout) ; les jours suivants ne seront pas lancés, la fenêtre est fermée. Rouvrez « Régénérer… » pour les relancer.");
        await run;
        server.Requests.Count(r => r.Method == HttpMethod.Post && r.PathAndQuery == Log + "/generate").Should().Be(1, "aucun jour de plus ne part la fenêtre fermée");
        vm.ReportText.Should().StartWith("Génération arrêtée après le jour 1 sur 3 (fenêtre fermée ; les jours suivants n'ont pas été lancés) : 12 heures générées");
    }

    [Fact]
    public async Task A_period_over_62_days_is_not_offered()
    {
        var (vm, _, _, api) = await OpenAsync("1.27", (_, _, _) => null);
        using var _ = api;
        vm.ToDate = vm.FromDate.AddDays(70);
        vm.PreviewCommand.CanExecute(null).Should().BeFalse("62 jours au plus : le serveur refuserait");
        vm.PreviewStateText.Should().Be("62 jours au plus par génération : découpez la période.");
        vm.RunCommand.CanExecute(null).Should().BeFalse();
        vm.ToDate = vm.FromDate.AddDays(61);
        vm.PreviewCommand.CanExecute(null).Should().BeTrue("62 jours passent");
    }

    [Fact]
    public async Task A_demo_generation_that_fails_is_never_left_running()
    {
        var demo = new DemoLogStore(seed: 1) { GenerationHourDelay = TimeSpan.FromMilliseconds(50) };
        using var cancel = new CancellationTokenSource(TimeSpan.FromMilliseconds(120));
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => demo.RunGenerationAsync(1, new GenerationRequestDto(From, From.AddHours(6), AllLists: true), null, cancel.Token));
        var last = await demo.CurrentGenerationAsync(1);
        last.Should().NotBeNull();
        last!.State.Should().Be(GenerationJobState.Failed, "une génération de démonstration arrêtée en route n'est jamais « en cours » pour toujours");
        (await demo.RunGenerationAsync(1, new GenerationRequestDto(From, From.AddHours(1)))).HoursGenerated.Should().BeGreaterThanOrEqualTo(0, "la suivante part");
    }

    [Fact]
    public async Task A_lock_held_by_the_night_is_a_written_refusal_and_a_generation_stopped_on_the_server_says_what_is_written()
    {
        var (night, _, _, api) = await OpenAsync("1.27", (m, p, _) =>
            m == HttpMethod.Post && p == Log + "/generate/jobs" ? Busy("Une génération est déjà en cours pour cette station (génération automatique depuis 03:30:02 UTC) : réessayez quand elle sera terminée.")
            : m == HttpMethod.Get && p == Log + "/generate/jobs/current" ? new HttpResponseMessage(HttpStatusCode.NoContent) : null);
        using var _ = api;
        await night.RunCommand.ExecuteAsync(null);
        night.Status.Should().Be("Génération refusée : Une génération est déjà en cours pour cette station (génération automatique depuis 03:30:02 UTC) : réessayez quand elle sera terminée.");
        night.HasError.Should().BeTrue();

        const string error = "génération interrompue par l'arrêt du serveur ; « Écran pub H15 », « Écran pub H45 » ont été écrites, « Liste principale » n'a pas été modifiée.";
        var (stopped, _, _, api2) = await OpenAsync("1.27", (m, p, _) =>
            m == HttpMethod.Post && p == Log + "/generate/jobs" ? FakeApiServer.Ok(Job("g7", GenerationJobState.Running, 10), HttpStatusCode.Accepted)
            : m == HttpMethod.Get && p == Log + "/generate/jobs/g7" ? FakeApiServer.Ok(Job("g7", GenerationJobState.Failed, 50, error: error)) : null);
        using var __ = api2;
        int completed = 0;
        stopped.Completed += () => completed++;
        await stopped.RunCommand.ExecuteAsync(null);
        stopped.Status.Should().Be("Génération interrompue sur le serveur : " + error);
        stopped.HasError.Should().BeTrue();
        completed.Should().Be(1, "une partie est écrite : l'éditeur relit ses heures");
    }

    [Fact]
    public async Task Reopening_the_dialog_finds_the_generation_still_running_or_recalls_the_last_one()
    {
        int reads = 0;
        var (vm, _, server, api) = await OpenAsync("1.27", (m, p, _) =>
            m == HttpMethod.Get && p == Log + "/generate/jobs/current" ? FakeApiServer.Ok(Job("g8", GenerationJobState.Running, 20, by: "julie"))
            : m == HttpMethod.Get && p == Log + "/generate/jobs/g8" ? FakeApiServer.Ok(++reads < 2 ? Job("g8", GenerationJobState.Running, 40) : Job("g8", GenerationJobState.Succeeded, 72, report: Report()))
            : null);
        using var _ = api;
        await vm.OpenAsync();
        server.Requests.Should().NotContain(r => r.Method == HttpMethod.Post && r.PathAndQuery.StartsWith(Log, StringComparison.Ordinal), "rouvrir ne relance rien");
        vm.HasReport.Should().BeTrue("la génération lancée avant la fermeture est suivie jusqu'à son rapport");
        vm.ReportText.Should().StartWith("Génération lancée par julie (10.0.0.5) ");

        var (again, _, _, api2) = await OpenAsync("1.27", (m, p, _) =>
            m == HttpMethod.Get && p == Log + "/generate/jobs/current" ? FakeApiServer.Ok(Job("g8", GenerationJobState.Succeeded, 72, report: Report())) : null);
        using var __ = api2;
        await again.OpenAsync();
        again.HasLastRun.Should().BeTrue();
        again.LastRunText.Should().StartWith("Dernière génération, lancée par julie (10.0.0.5) ").And.Contain("terminée à ").And.Contain("72 heures générées");
        again.HasPreview.Should().BeTrue("l'aperçu se calcule comme d'habitude");
        again.Status.Should().Be("Aperçu calculé : rien n'est encore écrit");
    }

    // ------------------------------------------------------------------ les autres generations du LOG

    [Fact]
    public async Task Regenerating_an_hour_without_answer_reads_the_hour_again_instead_of_failing()
    {
        var server = FakeApiServer.Modern((m, p, _) => m == HttpMethod.Post && p.Contains("/regenerate?list=0", StringComparison.Ordinal) ? FakeApiServer.Ok(Report(1)) : null, "1.27");
        server.Latency = p => p.Contains("/regenerate", StringComparison.Ordinal) ? TimeSpan.FromSeconds(2) : TimeSpan.Zero;
        using var api = new ApiClient(new Uri("http://serveur.test/"), timeout: TimeSpan.FromMilliseconds(150), handler: server);
        await api.LoginAsync("julie", "secret");
        var store = new ApiLogStore(api, "RADIO");
        var ex = await Assert.ThrowsAsync<GenerationOutcomeUnknownException>(() => store.RegenerateHourAsync(1, From, 0));
        ex.Message.Should().Be(GenerationOutcome.HourUnknown).And.NotContain("refusée");
        // Le refus immediat du serveur (une generation tient la station) reste un refus ecrit.
        server.Latency = null;
        var inner = server.Respond;
        server.Respond = (m, p, b) => p.Contains("/regenerate", StringComparison.Ordinal) ? Busy("Une génération est déjà en cours pour cette station : lancée par mael (10.0.0.5) à 12:28:03, 30 heures sur 72.") : inner(m, p, b);
        var busy = await Assert.ThrowsAsync<ApiException>(() => store.RegenerateHourAsync(1, From, 0));
        busy.Code.Should().Be(ApiErrorCodes.GenerationBusy);
        busy.Message.Should().StartWith("génération en cours : Une génération est déjà en cours");
    }

    [Fact]
    public async Task A_slow_upload_outlasts_the_ordinary_delay()
    {
        // Un voice track de quelques minutes monte lentement : le delai ordinaire (ici 150 ms) ne le coupe pas.
        var server = FakeApiServer.Modern((m, p, _) =>
            p == "/api/stations/RADIO/voicetracks" ? FakeApiServer.Ok(new { track = (object?)null, hour = (object?)null }) : null, "1.27");
        server.Latency = p => p.EndsWith("/voicetracks", StringComparison.Ordinal) ? TimeSpan.FromMilliseconds(500) : TimeSpan.Zero;
        using var api = new ApiClient(new Uri("http://serveur.test/"), timeout: TimeSpan.FromMilliseconds(150), handler: server);
        await api.LoginAsync("julie", "secret");
        using var wav = new MemoryStream(new byte[4096]);
        await api.PostMultipartAsync<JsonElement>("/api/stations/RADIO/voicetracks", "{}", "prise.wav", wav);
        ApiClient.MultipartLimit.Should().Be(TimeSpan.FromMinutes(10));
    }

    // ------------------------------------------------------------------ le dialogue, headless

    [AvaloniaFact]
    public async Task The_dialog_shows_a_measured_bar_can_be_closed_while_the_generation_goes_on_and_the_log_gets_the_report()
    {
        await using var post = new DemoPost(1600, 900);
        var demo = (DemoLogStore)post.Session.Log;
        demo.GenerationHourDelay = TimeSpan.FromMilliseconds(15);
        var prog = ProgrammingTests.Open(post);
        post.Window.KeyPress(Key.G, RawInputModifiers.Control | RawInputModifiers.Shift, PhysicalKey.None, null);
        ProgrammingTests.Settle(post);
        var gen = prog.Generate!;
        gen.HasPreview.Should().BeTrue();
        gen.Overwrite = true;
        var run = gen.RunCommand.ExecuteAsync(null);
        for (int i = 0; i < 200 && !gen.ProgressText.Contains("heures sur", StringComparison.Ordinal); i++) { post.Wait(Task.Delay(10)); post.Tick(); }
        gen.IsRunning.Should().BeTrue();
        gen.ProgressText.Should().Contain("heures sur 72");
        var bar = post.Find<Grid>("Progress")!.GetVisualDescendants().OfType<ProgressBar>().Single();
        bar.IsIndeterminate.Should().BeFalse("le poste sait où en est la génération");
        bar.Value.Should().BeGreaterThan(0).And.BeLessThan(1);
        post.Shot3("generer-avancement-1600x900");

        post.Window.KeyPress(Key.Escape, RawInputModifiers.None, PhysicalKey.None, null);
        post.Tick(2);
        prog.IsGenerateOpen.Should().BeFalse("fermer ne bloque pas : la génération continue");
        prog.Log.Status.Should().StartWith("Génération en cours sur le serveur : elle continue.");
        // Rouvert pendant qu'elle tourne : le meme dialogue, la meme boucle d'interrogation (relecture : chaque reouverture en ajoutait une).
        post.Window.KeyPress(Key.G, RawInputModifiers.Control | RawInputModifiers.Shift, PhysicalKey.None, null);
        ProgrammingTests.Settle(post);
        prog.Generate.Should().BeSameAs(gen, "la génération en cours se retrouve dans le même dialogue");
        gen.IsRunning.Should().BeTrue();
        post.Window.KeyPress(Key.Escape, RawInputModifiers.None, PhysicalKey.None, null);
        post.Tick(2);
        for (int i = 0; i < 1000 && !run.IsCompleted; i++) { post.Wait(Task.Delay(10)); post.Tick(); }
        run.IsCompleted.Should().BeTrue("le dialogue fermé suit la génération jusqu'au bout");
        ProgrammingTests.Settle(post, 6);
        gen.HasReport.Should().BeTrue();
        prog.Log.Status.Should().Be(gen.ReportText, "à la fin, le LOG est relu et dit le résultat").And.MatchRegex(@"^\d+ heures? générées? \(Liste principale");

        // Rouvert : la derniere generation est rappelee.
        post.Window.KeyPress(Key.G, RawInputModifiers.Control | RawInputModifiers.Shift, PhysicalKey.None, null);
        ProgrammingTests.Settle(post);
        prog.Generate!.LastRunText.Should().StartWith("Dernière génération, lancée par ");
        post.Find<TextBlock>("LastRunText")!.IsEffectivelyVisible.Should().BeTrue();
    }

    private static async Task WaitUntil(Func<bool> condition, string what)
    {
        var sw = System.Diagnostics.Stopwatch.StartNew();
        while (!condition())
        {
            if (sw.Elapsed > TimeSpan.FromSeconds(10)) throw new TimeoutException(what);
            await Task.Delay(10);
        }
    }
}
