using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// LOG modifiable sur une heure chargee et « Recharger l'heure » (contrat 1.34). Programmation › LOG : face a un serveur 1.34, les
/// lignes d'une heure chargee se modifient (la phrase d'aide le dit), l'heure modifiee porte « LOG MODIFIÉ » et « Recharger l'heure » demande l'apercu,
/// confirme avec les phrases du serveur et renvoie le jeton ; face a un serveur plus ancien, lecture seule comme avant, ni puce ni bouton. Antenne :
/// l'en-tete d'une heure dont le LOG a change porte la puce et « RECHARGER… », qui confirme puis recharge ; sans reponse, « peut-être », jamais « refusé ».
/// </summary>
public sealed class ReloadLoadedHourTests
{
    private static DateTime NextHourUtc()
    {
        var now = DateTime.UtcNow;
        return new DateTime(now.Year, now.Month, now.Day, now.Hour, 0, 0, DateTimeKind.Utc).AddHours(1);
    }

    private static (ProgrammingScreenViewModel Prog, DemoLogStore Demo, DateTime Hour) OpenLoadedHour(DemoPost post, Action<DemoLogStore>? setup = null)
    {
        var demo = (DemoLogStore)post.Session.Log;
        setup?.Invoke(demo);
        var hour = NextHourUtc();
        demo.MarkLoaded(hour);
        var prog = ProgrammingTests.Open(post);
        post.Wait(prog.Log.GoToEntryAsync(hour, -1));
        ProgrammingTests.Settle(post);
        prog.Log.SelectedHour!.IsLoaded.Should().BeTrue();
        return (prog, demo, hour);
    }

    [AvaloniaFact]
    public async Task On_a_1_35_server_the_log_of_a_loaded_hour_is_editable_and_reload_confirms_then_clears_the_chip()
    {
        await using var post = new DemoPost(1600, 900);
        var (prog, demo, _) = OpenLoadedHour(post);
        var log = prog.Log;
        log.SelectedHour!.IsLogEditable.Should().BeTrue("serveur 1.34, liste principale, heure à venir");
        log.SelectedHourHint.Should().Contain("son LOG se modifie ici").And.Contain("« Recharger l'heure »");
        log.SelectedHour.IsLogChanged.Should().BeFalse();
        log.ShowReloadHour.Should().BeFalse("rien n'a changé depuis le chargement");

        log.SelectedEntry = log.Entries.Last(e => !e.IsInScreen);
        log.RemoveSelectedCommand.CanExecute(null).Should().BeTrue();
        post.AnswerNextDialog(confirm: true);
        log.RemoveSelectedCommand.Execute(null);
        ProgrammingTests.Settle(post, 6);
        log.SelectedHour!.IsLogChanged.Should().BeTrue($"le LOG a changé depuis le chargement ({log.Status} ; v{log.SelectedHour.Dto?.Version} jouée v{log.SelectedHour.Dto?.LoadedVersion} état {log.SelectedHour.Dto?.State})");
        log.SelectedHourHint.Should().StartWith("Heure chargée, LOG modifié");
        post.Find<Button>("ReloadHourButton")!.IsEffectivelyVisible.Should().BeTrue();
        log.RegenerateHourCommand.CanExecute(null).Should().BeFalse("« Régénérer la suite » écraserait les retouches du LOG");
        log.RegenerateHourHint.Should().StartWith("Le LOG de cette heure a été modifié depuis son chargement");
        post.Shot3("log-heure-chargee-modifiee-1600x900");

        log.ReloadHourCommand.Execute(null);
        ProgrammingTests.Settle(post);
        var ask = post.Dialogs.Current;
        ask.Should().NotBeNull();
        ask!.Question.Should().StartWith("Recharger l'heure ");
        ask.Verb.Should().Be(LoadedHourReload.Label);
        ask.SafeChoice.Should().Be("Garder la playlist");
        ask.IsDestructive.Should().BeFalse("aucun spot ne sort");
        demo.ReloadCalls.Should().Be(1, "l'aperçu seulement");
        ask.ConfirmCommand.Execute(null);
        ProgrammingTests.Settle(post, 6);
        demo.ReloadCalls.Should().Be(2);
        demo.LastReloadToken.Should().StartWith("demo-reload-", "la confirmation renvoie le jeton de l'aperçu");
        log.Status.Should().Contain("rechargée");
        log.SelectedHour!.IsLogChanged.Should().BeFalse("la playlist suit le LOG");
        log.ShowReloadHour.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task Facing_an_older_server_a_loaded_hour_stays_read_only_without_chip_or_reload()
    {
        await using var post = new DemoPost(1600, 900);
        var (prog, demo, _) = OpenLoadedHour(post, d => d.EditsLoaded = false);
        var log = prog.Log;
        log.SelectedHour!.IsLogEditable.Should().BeFalse();
        log.SelectedHourHint.Should().NotContain("son LOG se modifie ici");
        log.SelectedEntry = log.Entries.Last(e => !e.IsInScreen);
        log.RemoveSelectedCommand.CanExecute(null).Should().BeFalse("lecture seule, comme avant");
        log.ShowReloadHour.Should().BeFalse();
        post.Find<Button>("ReloadHourButton")!.IsEffectivelyVisible.Should().BeFalse();
        demo.ReloadCalls.Should().Be(0);
    }

    [AvaloniaFact]
    public async Task On_a_1_35_server_titles_from_the_library_enter_the_log_of_a_loaded_hour()
    {
        await using var post = new DemoPost(1600, 900);
        var (prog, _, _) = OpenLoadedHour(post);
        prog.Log.MediaInsertRefusal(prog.Log.SelectedHour).Should().BeNull("le LOG d'une heure chargée se modifie face à un serveur 1.35");
        prog.Log.HourInsertTarget.CanInsert.Should().BeTrue();
    }

    /// <summary>Antenne avec un faux serveur : la premiere heure de la playlist de demonstration a son LOG modifie.</summary>
    private static (List<(DateTime Hour, bool Confirmed, string? Token)> Calls, DateTime Hour) Wire(DemoPost post, Func<bool, LoadedHourReloadDto>? answer = null, Exception? onConfirm = null)
    {
        var main = post.Main;
        var hour = main.Playlist.First(p => p.LogHourUtc is not null).LogHourUtc!.Value;
        int loaded = 3;
        var calls = new List<(DateTime, bool, string?)>();
        main.ReloadsHours = () => true;
        main.LogHoursSource = (from, to, ct) => Task.FromResult<IReadOnlyList<LogHourDto>>(new[]
        {
            new LogHourDto(1, hour, null, "Standard", null, 0, 0, 1, Array.Empty<LogEntryDto>(), Array.Empty<ScheduleConflictDto>(), Version: 4, LoadedVersion: loaded),
        });
        main.ReloadHourSource = (h, confirmed, token, ct) =>
        {
            calls.Add((h, confirmed, token));
            if (confirmed && onConfirm is not null) throw onConfirm;
            var none = Array.Empty<LoadedHourLineDto>();
            var dto = answer?.Invoke(confirmed) ?? (confirmed
                ? new LoadedHourReloadDto(h, true, null, null, 2, none, none, none, none, none, none, Array.Empty<string>(), "heure rechargée")
                : new LoadedHourReloadDto(h, false, null, null, 2, none, new[] { new LoadedHourLineDto(9, ItemKind.Ad, "Spot", "Annonceur", null, 30000) }, none, none, none, none,
                    Array.Empty<string>(), null, "Recharger l'heure 12:00 ?", "Sort : spot « Annonceur — Spot ».", "jeton-1"));
            if (confirmed) loaded = 4;
            return Task.FromResult(dto);
        };
        return (calls, hour);
    }

    [AvaloniaFact]
    public async Task On_air_the_hour_header_shows_the_chip_and_reload_confirms_in_red_when_a_spot_leaves()
    {
        await using var post = new DemoPost(1600, 900);
        post.Tick(25);
        var (calls, hour) = Wire(post);
        await post.Main.RefreshLogChangedAsync();
        post.Tick(3);
        var header = post.Main.Playlist.First(p => p.HasHourHeader && p.LogHourUtc == hour);
        header.HourLogChanged.Should().BeTrue();
        post.Main.LastInfo.Should().Contain("modifié").And.Contain("RECHARGER");
        var button = post.Window.GetVisualDescendants().OfType<Button>().First(b => b.Classes.Contains("hourreload") && b.IsEffectivelyVisible);
        button.Command.Should().BeSameAs(post.Main.ReloadHourCommand);
        post.Shot3("antenne-log-modifie-1600x900");

        string? detail = null;
        bool destructive = false;
        post.Dialogs.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(post.Dialogs.Current) && post.Dialogs.Current is { } d) { detail = d.Detail; destructive = d.IsDestructive; } };
        post.AnswerNextDialog(confirm: true);
        post.Wait(post.Main.ReloadHourCommand.ExecuteAsync(header));
        destructive.Should().BeTrue("un spot sort de la playlist");
        detail.Should().Contain("Spot");
        post.Tick(3);
        calls.Select(c => (c.Confirmed, c.Token)).Should().Equal((false, null), (true, "jeton-1"));
        post.Main.LastInfo.Should().Be("heure rechargée");
        header.HourLogChanged.Should().BeFalse("le LOG relu suit la playlist");
    }

    [AvaloniaFact]
    public async Task Without_an_answer_the_reload_says_maybe_and_reads_again_never_refused()
    {
        await using var post = new DemoPost(1600, 900);
        post.Tick(25);
        var (calls, hour) = Wire(post, onConfirm: new GenerationOutcomeUnknownException(GenerationOutcome.ReloadUnknown));
        await post.Main.RefreshLogChangedAsync();
        var header = post.Main.Playlist.First(p => p.HasHourHeader && p.LogHourUtc == hour);
        post.AnswerNextDialog(confirm: true);
        post.Wait(post.Main.ReloadHourCommand.ExecuteAsync(header));
        calls.Should().HaveCount(2);
        post.Main.LastInfo.Should().Contain("peut-être").And.NotContain("refus");
    }

    [AvaloniaFact]
    public async Task Facing_an_older_server_the_antenna_shows_no_chip()
    {
        await using var post = new DemoPost(1600, 900);
        post.Tick(25);
        var (calls, _) = Wire(post);
        post.Main.ReloadsHours = () => false;
        await post.Main.RefreshLogChangedAsync();
        post.Main.Playlist.Should().NotContain(p => p.HourLogChanged);
        post.Main.ReloadHourCommand.CanExecute(post.Main.Playlist.First(p => p.HasHourHeader)).Should().BeFalse();
        calls.Should().BeEmpty();
    }

    // ------------------------------------------------------------------ le magasin de l'API devant un faux serveur

    private static readonly DateTime Hour = new(2026, 11, 17, 13, 0, 0, DateTimeKind.Utc);

    [Fact]
    public async Task Through_the_api_reload_posts_to_the_route_of_1_35_and_a_confirmation_without_answer_is_maybe()
    {
        var none = Array.Empty<LoadedHourLineDto>();
        var server = FakeApiServer.Modern((m, p, _) => p.EndsWith("/reload", StringComparison.Ordinal)
            ? FakeApiServer.Ok(new LoadedHourReloadDto(Hour, false, null, null, 0, none, none, none, none, none, none, Array.Empty<string>(), PreviewToken: "t")) : null, "1.35");
        using var api = new Radio.Client.Core.Api.ApiClient(new Uri("http://serveur.test/"), handler: server);
        await api.LoginAsync("julie", "secret");
        var store = new Radio.Client.Core.Api.ApiLogStore(api, "RADIO");
        store.EditsLoadedHours.Should().BeTrue();
        (await store.ReloadLoadedHourAsync(1, Hour, confirmed: false)).PreviewToken.Should().Be("t");
        var post = server.Requests.Single(r => r.Method == HttpMethod.Post && r.PathAndQuery.EndsWith("/reload", StringComparison.Ordinal));
        post.PathAndQuery.Should().Be("/api/stations/RADIO/log/hours/2026-11-17T13:00:00.0000000Z/reload");
        post.Body.Should().Contain("\"confirmed\":false");

        var silent = FakeApiServer.Modern((m, p, _) => p.EndsWith("/reload", StringComparison.Ordinal) ? new HttpResponseMessage(System.Net.HttpStatusCode.GatewayTimeout) : null, "1.35");
        using var api2 = new Radio.Client.Core.Api.ApiClient(new Uri("http://serveur.test/"), handler: silent);
        await api2.LoginAsync("julie", "secret");
        var store2 = new Radio.Client.Core.Api.ApiLogStore(api2, "RADIO");
        (await Assert.ThrowsAsync<GenerationOutcomeUnknownException>(() => store2.ReloadLoadedHourAsync(1, Hour, confirmed: true, "t"))).Message.Should().Be(GenerationOutcome.ReloadUnknown);
    }

    [Fact]
    public async Task A_server_older_than_1_35_is_never_asked_and_a_missing_route_reads_as_too_old()
    {
        var old = FakeApiServer.Modern(contract: "1.34");
        using (var api = new Radio.Client.Core.Api.ApiClient(new Uri("http://serveur.test/"), handler: old))
        {
            await api.LoginAsync("julie", "secret");
            var store = new Radio.Client.Core.Api.ApiLogStore(api, "RADIO");
            store.EditsLoadedHours.Should().BeFalse();
            (await Assert.ThrowsAsync<NotSupportedException>(() => store.ReloadLoadedHourAsync(1, Hour, false))).Message.Should().Be(LoadedHourReload.TooOld);
            old.Requests.Should().NotContain(r => r.PathAndQuery.Contains("/reload", StringComparison.Ordinal));
        }
        var missing = FakeApiServer.Modern((m, p, _) => p.EndsWith("/reload", StringComparison.Ordinal) ? new HttpResponseMessage(System.Net.HttpStatusCode.NotFound) : null, "1.35");
        using var api2 = new Radio.Client.Core.Api.ApiClient(new Uri("http://serveur.test/"), handler: missing);
        await api2.LoginAsync("julie", "secret");
        var store2 = new Radio.Client.Core.Api.ApiLogStore(api2, "RADIO");
        (await Assert.ThrowsAsync<NotSupportedException>(() => store2.ReloadLoadedHourAsync(1, Hour, true, "t"))).Message.Should().Be(LoadedHourReload.TooOld);
    }


    [AvaloniaFact]
    public async Task On_a_loaded_hour_only_what_the_log_knows_for_sure_is_greyed_the_server_judges_the_rest()
    {
        await using var post = new DemoPost(1600, 900);
        var demo = (DemoLogStore)post.Session.Log;
        var now = DateTime.UtcNow;
        var hour = new DateTime(now.Year, now.Month, now.Day, now.Hour, 0, 0, DateTimeKind.Utc);
        demo.MarkLoaded(hour);
        var prog = ProgrammingTests.Open(post);
        post.Wait(prog.Log.GoToEntryAsync(hour, -1));
        ProgrammingTests.Settle(post);
        var log = prog.Log;
        log.SelectedHour!.IsLogEditable.Should().BeTrue();
        // La ligne prevue maintenant d'apres le LOG : l'antenne peut etre en retard ou en avance, le poste ne la grise pas, le serveur juge.
        var plannedNow = log.Entries.Last(e => !e.IsInScreen && e.Dto.Kind != ItemKind.Voicetrack && e.Dto.Overlay is null && e.Dto.ScheduledAtUtc <= DateTime.UtcNow);
        log.SelectedEntry = plannedNow;
        log.SelectedEntryBlock.Should().BeEmpty();
        log.RemoveSelectedCommand.CanExecute(null).Should().BeTrue();
        // Ce que le LOG sait : une voix ne se modifie plus dans le LOG d'une heure chargee ; la raison est ecrite.
        var voice = log.Entries.FirstOrDefault(e => e.Dto.Kind == ItemKind.Voicetrack || e.Dto.Overlay is not null);
        if (voice is not null)
        {
            log.SelectedEntry = voice;
            log.SelectedEntryBlock.Should().Contain("voix");
            log.RemoveSelectedCommand.CanExecute(null).Should().BeFalse();
            log.CanDragEntry(voice).Should().BeFalse();
            post.Find<TextBlock>("SelectedEntryBlock")!.IsEffectivelyVisible.Should().BeTrue("la raison est écrite");
        }
    }

    [AvaloniaFact]
    public async Task Crossing_reads_of_the_modified_hours_keep_only_the_latest_answer()
    {
        await using var post = new DemoPost(1600, 900);
        post.Tick(25);
        var main = post.Main;
        var hour = main.Playlist.First(p => p.LogHourUtc is not null).LogHourUtc!.Value;
        var slow = new TaskCompletionSource<IReadOnlyList<LogHourDto>>();
        int calls = 0;
        main.ReloadsHours = () => true;
        main.ReloadHourSource = (h, c, t, ct) => throw new InvalidOperationException("pas d'appel");
        LogHourDto Dto(int loaded) => new(1, hour, null, "Standard", null, 0, 0, 1, Array.Empty<LogEntryDto>(), Array.Empty<ScheduleConflictDto>(), Version: 4, LoadedVersion: loaded);
        main.LogHoursSource = (from, to, ct) => ++calls == 1 ? slow.Task : Task.FromResult<IReadOnlyList<LogHourDto>>(new[] { Dto(4) });
        var first = main.RefreshLogChangedAsync();   // ancienne lecture : LOG modifié, réponse tardive
        await main.RefreshLogChangedAsync();         // lecture plus récente : à jour
        slow.SetResult(new[] { Dto(3) });
        await first;
        main.Playlist.Should().NotContain(p => p.HourLogChanged, "la réponse la plus ancienne n'écrase pas la plus récente");
    }
}
