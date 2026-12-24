using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using FluentAssertions;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.Services;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Programmation › LOG : « Régénérer la suite » d'une heure chargee dans la playlist d'antenne (contrat 1.26, complement ADR-0011 du
/// 2026-11-08). Le bouton de l'heure change de nom, demande l'apercu, confirme en rouge dans la fenetre avec les phrases du serveur, renvoie le jeton de
/// l'apercu, puis relit l'heure ; grise avec la raison face a un serveur de moins de 1.26, sans le droit « Générer » ou sans celui de charger les heures.
/// Demonstration en conditions reelles headless (l'heure suivante est chargee dans la playlist de demonstration) ; le magasin de l'API est joue devant un
/// faux serveur.
/// </summary>
public sealed class RegenerateLoadedHourTests
{
    /// <summary>L'heure suivante : jamais a quelques secondes de sa fin, quelle que soit l'heure du test.</summary>
    private static DateTime NextHourUtc()
    {
        var now = DateTime.UtcNow;
        return new DateTime(now.Year, now.Month, now.Day, now.Hour, 0, 0, DateTimeKind.Utc).AddHours(1);
    }

    /// <summary>Programmation › LOG sur l'heure suivante, chargee dans la playlist de demonstration.</summary>
    private static (ProgrammingScreenViewModel Prog, DemoLogStore Demo, DateTime Hour) OpenLoadedHour(DemoPost post, Action<DemoLogStore>? setup = null)
    {
        var demo = (DemoLogStore)post.Session.Log;
        setup?.Invoke(demo);
        var hour = NextHourUtc();
        demo.MarkLoaded(hour);
        var prog = ProgrammingTests.Open(post);
        post.Wait(prog.Log.GoToEntryAsync(hour, -1));
        ProgrammingTests.Settle(post);
        prog.Log.SelectedHour!.HourStartUtc.Should().Be(hour);
        prog.Log.SelectedHour.IsLoaded.Should().BeTrue();
        return (prog, demo, hour);
    }

    [AvaloniaFact]
    public async Task On_a_loaded_hour_the_button_regenerates_the_rest_after_a_red_confirmation_and_the_hour_is_read_again()
    {
        await using var post = new DemoPost(1600, 900);
        var (prog, demo, hour) = OpenLoadedHour(post);
        var button = post.Find<Button>("RegenerateHourButton")!;
        button.IsEffectivelyEnabled.Should().BeTrue("une heure chargée, pas finie, avec le droit de générer");
        post.Find<TextBlock>("RegenerateHourText")!.Text.Should().Be("Régénérer la suite");
        ToolTip.GetTip(button).Should().Be(prog.Log.RegenerateHourHint);
        prog.Log.SelectedHourHint.Should().Contain("« Régénérer la suite »");
        var hint = post.Find<TextBlock>("SelectedHourHint")!;
        hint.IsEffectivelyVisible.Should().BeTrue();
        hint.DesiredSize.Width.Should().BeLessThanOrEqualTo(((Control)hint.Parent!).Bounds.Width + 0.5, "le rappel passe à la ligne au lieu d'être coupé");
        var before = prog.Log.Entries.Select(e => e.Id).ToList();

        prog.Log.RegenerateHourCommand.Execute(null);
        ProgrammingTests.Settle(post);
        var ask = post.Dialogs.Current;
        ask.Should().NotBeNull("la confirmation s'affiche dans la fenêtre");
        ask!.Question.Should().StartWith("Régénérer la suite de l'heure ");
        ask.Detail.Should().StartWith("À partir de").And.Contain("Les heures suivantes ne bougent pas");
        ask.Verb.Should().Be("Régénérer la suite");
        ask.SafeChoice.Should().Be("Garder la playlist");
        ask.IsDestructive.Should().BeTrue();
        demo.LoadedRegenerationCalls.Should().Be(1, "l'aperçu seulement");
        post.Shot3("log-regenerer-la-suite-1600x900");

        ask.ConfirmCommand.Execute(null);
        ProgrammingTests.Settle(post, 6);
        demo.LoadedRegenerationCalls.Should().Be(2);
        demo.LastPreviewToken.Should().StartWith("demo-", "la confirmation renvoie le jeton de l'aperçu");
        post.Dialogs.Current.Should().BeNull();
        prog.Log.Status.Should().StartWith("Suite de l'heure ").And.Contain("régénérée");
        prog.Log.SelectedHour!.HourStartUtc.Should().Be(hour, "l'heure reste choisie, relue");
        prog.Log.SelectedHour.AuditText.Should().Contain("modifiée par");
        prog.Log.Entries.Select(e => e.Id).Should().NotEqual(before, "les titres à venir sont tirés à nouveau");
        prog.Log.Entries.Should().Contain(e => e.Note == "régénéré");
    }

    [AvaloniaFact]
    public async Task Keeping_the_playlist_changes_nothing()
    {
        await using var post = new DemoPost(1280, 720);
        var (prog, demo, _) = OpenLoadedHour(post);
        var hint = post.Find<TextBlock>("SelectedHourHint")!;
        hint.DesiredSize.Width.Should().BeLessThanOrEqualTo(((Control)hint.Parent!).Bounds.Width + 0.5, "à 1280 px aussi, le rappel passe à la ligne");
        post.Shot3("log-heure-chargee-1280x720");
        var before = prog.Log.Entries.Select(e => e.Id).ToList();
        post.AnswerNextDialog(confirm: false);
        prog.Log.RegenerateHourCommand.Execute(null);
        ProgrammingTests.Settle(post, 6);
        demo.LoadedRegenerationCalls.Should().Be(1);
        prog.Log.Entries.Select(e => e.Id).Should().Equal(before);
    }

    [AvaloniaFact]
    public async Task A_server_older_than_1_26_greys_the_button_and_says_why()
    {
        await using var post = new DemoPost(1600, 900);
        var (prog, demo, _) = OpenLoadedHour(post, d => d.RegeneratesLoaded = false);
        var button = post.Find<Button>("RegenerateHourButton")!;
        button.IsEffectivelyEnabled.Should().BeFalse();
        post.Find<TextBlock>("RegenerateHourText")!.Text.Should().Be("Régénérer la suite");
        ToolTip.GetTip(button).Should().Be("Ce serveur est trop ancien pour régénérer une heure chargée (contrat 1.26 requis) : mettez-le à jour.");
        demo.LoadedRegenerationCalls.Should().Be(0);
    }

    [AvaloniaFact]
    public async Task Without_the_right_to_generate_the_button_is_greyed_with_the_reason()
    {
        var access = new AccountAccess(true, false, new[] { Perm.AntenneVoir, Perm.ProgrammationVoir, Perm.ProgrammationLog }.Select(c => new PermissionRuleDto(c)).ToList());
        await using var post = new DemoPost(1600, 900, access: access);
        var (prog, _, _) = OpenLoadedHour(post);
        prog.Log.CanGenerate.Should().BeFalse();
        var button = post.Find<Button>("RegenerateHourButton")!;
        button.IsEffectivelyEnabled.Should().BeFalse();
        ToolTip.GetTip(button).Should().Be($"Votre compte n'a pas le droit « {PermissionCatalog.LabelOf(Perm.ProgrammationGenerer)} » sur cette station.");
    }

    [AvaloniaFact]
    public async Task Without_the_right_to_load_hours_the_rest_is_greyed_with_the_missing_right()
    {
        var access = new AccountAccess(true, false, new[] { Perm.AntenneVoir, Perm.ProgrammationVoir, Perm.ProgrammationLog, Perm.ProgrammationGenerer }.Select(c => new PermissionRuleDto(c)).ToList());
        await using var post = new DemoPost(1600, 900, access: access);
        var (prog, demo, _) = OpenLoadedHour(post);
        prog.Log.CanGenerate.Should().BeTrue();
        prog.Log.CanLoadHours.Should().BeFalse();
        var button = post.Find<Button>("RegenerateHourButton")!;
        button.IsEffectivelyEnabled.Should().BeFalse("la suite entre dans la playlist d'antenne : il faut aussi charger les heures");
        ToolTip.GetTip(button).Should().Be($"Votre compte n'a pas le droit « {PermissionCatalog.LabelOf(Perm.AntenneHeures)} » sur cette station : la suite régénérée entre dans la playlist d'antenne.");
        demo.LoadedRegenerationCalls.Should().Be(0);
    }

    // ------------------------------------------------------------------ le magasin de l'API devant un faux serveur

    private static readonly DateTime Hour = new(2026, 11, 8, 13, 0, 0, DateTimeKind.Utc);

    [Fact]
    public async Task Through_the_api_the_preview_then_the_confirmation_post_to_the_route_of_1_26()
    {
        var answer = new LoadedHourRegenerationDto(Hour, false, null, Hour.AddMinutes(23), "Standard", null, 4, Array.Empty<LoadedHourLineDto>(), Array.Empty<LoadedHourLineDto>(),
            Array.Empty<LoadedHourLineDto>(), Array.Empty<ScheduleConflictDto>(), null, "Régénérer la suite de l'heure 14:00 ?", "À partir de 14:23:10…", PreviewToken: "jeton-14");
        var server = FakeApiServer.Modern((m, p, _) => m == HttpMethod.Post && p.EndsWith("/regenerate-loaded", StringComparison.Ordinal) ? FakeApiServer.Ok(answer) : null, "1.26");
        using var api = new ApiClient(new Uri("http://serveur.test/"), handler: server);
        await api.LoginAsync("julie", "secret");
        var store = new ApiLogStore(api, "RADIO");
        store.RegeneratesLoadedHours.Should().BeTrue();

        var preview = await store.RegenerateLoadedHourAsync(1, Hour, confirmed: false);
        preview.ConfirmQuestion.Should().Be("Régénérer la suite de l'heure 14:00 ?");
        preview.Done.Should().Be(4);
        preview.PreviewToken.Should().Be("jeton-14");
        await store.RegenerateLoadedHourAsync(1, Hour, confirmed: true, preview.PreviewToken);
        var calls = server.Requests.Where(r => r.PathAndQuery.EndsWith("/regenerate-loaded", StringComparison.Ordinal)).ToList();
        calls.Should().HaveCount(2);
        calls.Should().OnlyContain(r => r.Method == HttpMethod.Post && r.PathAndQuery == "/api/stations/RADIO/log/hours/2026-11-08T13:00:00.0000000Z/regenerate-loaded");
        calls[0].Body.Should().Contain("\"confirmed\":false");
        calls[1].Body.Should().Contain("\"confirmed\":true").And.Contain("\"previewToken\":\"jeton-14\"", "le jeton de l'aperçu repart avec la confirmation");
    }

    [Fact]
    public async Task A_server_older_than_1_26_is_never_asked_and_the_post_says_why()
    {
        var server = FakeApiServer.Modern(contract: "1.25");
        using var api = new ApiClient(new Uri("http://serveur.test/"), handler: server);
        await api.LoginAsync("julie", "secret");
        var store = new ApiLogStore(api, "RADIO");
        store.RegeneratesLoadedHours.Should().BeFalse();
        (await Assert.ThrowsAsync<NotSupportedException>(() => store.RegenerateLoadedHourAsync(1, Hour, confirmed: false))).Message.Should().Be(LoadedHourRegeneration.TooOld);
        server.Requests.Should().NotContain(r => r.PathAndQuery.Contains("regenerate-loaded", StringComparison.Ordinal), "jamais de route inconnue d'un serveur ancien");
    }
}
