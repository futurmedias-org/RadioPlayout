using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using FluentAssertions;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Programmation › LOG : heure libre et « Retirer l'écran de cette heure » (contrat 1.29, complement ADR-0011 du 2026-11-11). Le geste
/// « Heure libre » de l'heure choisie demande une confirmation, puis l'heure dit son etat (« HEURE LIBRE ») et un bandeau dit ce que fera l'heure
/// suivante (reprise a la fin, sur la ligne prevue a cet instant, lignes qui ne passeront pas), calcule avec la regle du chargeur ; l'en-tete d'un
/// ecran pub propose de le retirer de l'heure, avec une confirmation qui nomme l'ecran et ses lignes ; tout est masque face a un serveur de moins
/// de 1.29 et grise sur une heure chargee. Demonstration en conditions reelles headless ; le magasin de l'API est joue devant un faux serveur.
/// </summary>
public sealed class FreeHourTests
{
    /// <summary>Demain 10:00 (heure du poste) : planifiee, generee par la demonstration, independante de l'heure a laquelle le test tourne.</summary>
    private static DateTime PlannedHourUtc() => TimeZoneInfo.ConvertTimeToUtc(DateTime.Today.AddDays(1).AddHours(10), TimeZoneInfo.Local);

    private static string Local(DateTime utc, string format) => TimeZoneInfo.ConvertTimeFromUtc(utc, TimeZoneInfo.Local).ToString(format, System.Globalization.CultureInfo.InvariantCulture);

    /// <summary>Programmation › LOG sur l'heure planifiee <paramref name="hour"/> ; <paramref name="overrun"/> titres de plus a la fin la font deborder.</summary>
    private static (ProgrammingScreenViewModel Prog, DemoLogStore Demo) OpenHour(DemoPost post, DateTime hour, int overrun = 0, Action<DemoLogStore>? setup = null)
    {
        var demo = (DemoLogStore)post.Session.Log;
        setup?.Invoke(demo);
        post.Wait(demo.GetHoursAsync(1, hour, hour.AddHours(2)));
        for (int i = 0; i < overrun; i++) post.Wait(demo.InsertEntryAsync(1, hour, 999, 3 + i));
        var prog = ProgrammingTests.Open(post);
        post.Wait(prog.Log.GoToEntryAsync(hour, -1));
        ProgrammingTests.Settle(post);
        prog.Log.SelectedHour!.HourStartUtc.Should().Be(hour);
        return (prog, demo);
    }

    [AvaloniaFact]
    public async Task Marking_an_hour_free_asks_first_then_the_hour_says_so_and_the_banner_says_where_the_next_hour_resumes()
    {
        await using var post = new DemoPost(1600, 900);
        var hour = PlannedHourUtc();
        var (prog, demo) = OpenHour(post, hour, overrun: 3);
        var button = post.Find<Button>("FreeHourButton")!;
        button.IsEffectivelyVisible.Should().BeTrue("serveur 1.29 (démonstration)");
        button.IsEffectivelyEnabled.Should().BeTrue("heure planifiée, à venir");
        post.Find<TextBlock>("FreeHourText")!.Text.Should().Be("Heure libre");
        ToolTip.GetTip(button).Should().Be(prog.Log.FreeHourHint);
        prog.Log.HasFreeHourBanner.Should().BeFalse();
        prog.Log.SelectedHour!.IsLong.Should().BeTrue("une heure ordinaire qui déborde est signalée");

        prog.Log.ToggleFreeHourCommand.Execute(null);
        ProgrammingTests.Settle(post);
        var ask = post.Dialogs.Current;
        ask.Should().NotBeNull("la confirmation s'affiche dans la fenêtre");
        ask!.Question.Should().Be($"Passer l'heure {prog.Log.SelectedHour.Label} en heure libre ?");
        ask.Detail.Should().Contain("passera en entier, même au-delà de 60:00").And.Contain("ce qu'elle prévoyait avant, top compris, ne passera pas")
            .And.Contain("le serveur recale l'heure suivante en AUTO seulement");
        ask.Verb.Should().Be("Passer en heure libre");
        ask.SafeChoice.Should().Be("Garder l'heure ordinaire");
        demo.FreeHourCalls.Should().Be(0, "rien avant la confirmation");
        ask.ConfirmCommand.Execute(null);
        ProgrammingTests.Settle(post, 6);

        demo.FreeHourCalls.Should().Be(1);
        var free = prog.Log.SelectedHour!;
        free.HourStartUtc.Should().Be(hour);
        free.IsFree.Should().BeTrue();
        free.SummaryText.Should().StartWith("PLANIFIÉE · HEURE LIBRE · ");
        free.IsLong.Should().BeFalse("le débordement d'une heure libre n'est pas un défaut");
        free.Lines.Skip(1).Should().OnlyContain(l => l.Dto.Timing == 0, "ses heures fixes internes sont retirées");
        free.Lines[0].Dto.Timing.Should().Be(1, "elle part à son top");
        post.Find<TextBlock>("FreeHourText")!.Text.Should().Be("Rendre ordinaire");
        prog.Log.Status.Should().Contain("heure libre");
        prog.Log.Conflicts.Should().Contain(c => c.Dto.Kind == ScheduleConflictKind.HourOverrun && c.Dto.Severity == ConflictSeverity.Info && c.Dto.Message.StartsWith("Heure libre : elle dure "));

        // Le bandeau : la duree, la reprise a la fin sur la ligne prevue a cet instant, et ce qui ne passera pas (meme regle que le chargeur du serveur).
        var length = TimeSpan.FromMilliseconds(free.Dto!.PlannedMs);
        var end = hour + length;
        var next = (await demo.GetHoursAsync(1, hour.AddHours(1), hour.AddHours(2))).Single();
        var lines = next.Entries.OrderBy(e => e.Position).ToList();
        int expired = lines.TakeWhile((e, i) => (i + 1 < lines.Count ? lines[i + 1].ScheduledAtUtc : e.ScheduledAtUtc.AddMilliseconds(e.AirLengthMs)) <= end).Count();
        expired.Should().BeGreaterThan(0, "le top de l'heure suivante est prévu avant la reprise");
        var resume = lines.Skip(expired).First(e => !e.IsEmptyVoiceSlot);
        string banner = prog.Log.FreeHourBanner;
        banner.Should().StartWith($"Heure libre : elle dure {FreeHourRules.Length(length)} et passera en entier. ")
            .And.Contain($"L'heure de {Local(hour.AddHours(1), "HH")} h reprendra à {Local(end.AddMilliseconds(500), "HH:mm:ss")} sur « {TimeText.ItemLabel(resume.Artist, resume.Title)} »")
            .And.Contain(expired == 1 ? "1 ligne de" : $"{expired} lignes de").And.Contain($"« {TimeText.ItemLabel(lines[0].Artist, lines[0].Title)} »");
        var text = post.Find<TextBlock>("FreeHourBanner")!;
        text.IsEffectivelyVisible.Should().BeTrue();
        text.Text.Should().Be(banner);
        text.DesiredSize.Width.Should().BeLessThanOrEqualTo(((Control)text.Parent!).Bounds.Width + 0.5, "le bandeau passe à la ligne au lieu d'être coupé");
        post.Shot3("log-heure-libre-1600x900");

        // Rendre ordinaire : sans confirmation, rien n'est perdu.
        prog.Log.ToggleFreeHourCommand.Execute(null);
        ProgrammingTests.Settle(post, 6);
        post.Dialogs.Current.Should().BeNull();
        demo.FreeHourCalls.Should().Be(2);
        prog.Log.SelectedHour!.IsFree.Should().BeFalse();
        prog.Log.HasFreeHourBanner.Should().BeFalse();
        prog.Log.SelectedHour.Lines.Skip(1).Should().OnlyContain(l => l.Dto.Timing == 0, "les heures fixes retirées ne reviennent pas");
    }

    [AvaloniaFact]
    public async Task Keeping_the_ordinary_hour_changes_nothing_and_a_short_free_hour_says_the_next_one_leaves_on_time()
    {
        await using var post = new DemoPost(1280, 720);
        var hour = PlannedHourUtc();
        var (prog, demo) = OpenHour(post, hour);
        post.AnswerNextDialog(confirm: false);
        prog.Log.ToggleFreeHourCommand.Execute(null);
        ProgrammingTests.Settle(post, 6);
        demo.FreeHourCalls.Should().Be(0);
        prog.Log.SelectedHour!.IsFree.Should().BeFalse();

        // Heure qui ne deborde pas (ou de peu) : l'heure suivante part a son heure, ou reprend a la seconde pres ; le bandeau le dit.
        post.Wait(demo.SetHourFreeAsync(1, hour, true));
        post.Wait(prog.Log.LoadAsync(hour));
        ProgrammingTests.Settle(post);
        var planned = prog.Log.SelectedHour!.Dto!.PlannedMs;
        prog.Log.FreeHourBanner.Should().StartWith("Heure libre : elle dure ");
        if (planned <= 3_600_000) prog.Log.FreeHourBanner.Should().EndWith($"L'heure de {Local(hour.AddHours(1), "HH")} h partira à son heure.");
        post.Shot3("log-heure-libre-1280x720");
        var text = post.Find<TextBlock>("FreeHourBanner")!;
        text.DesiredSize.Width.Should().BeLessThanOrEqualTo(((Control)text.Parent!).Bounds.Width + 0.5, "à 1280 px aussi");
    }

    [AvaloniaFact]
    public async Task Removing_a_screen_from_the_hour_asks_with_its_name_and_lines_then_the_hour_no_longer_has_it()
    {
        await using var post = new DemoPost(1600, 900);
        var hour = PlannedHourUtc();
        var (prog, demo) = OpenHour(post, hour);
        var header = prog.LogPage.Rows.OfType<LogScreenRow>().First(r => ReferenceEquals(r.First.Hour, prog.Log.SelectedHour));
        int listId = header.First.Dto.ScreenListId!.Value;
        string name = header.First.ScreenName!;
        var spots = prog.Log.SelectedHour!.Lines.Where(l => l.Dto.ScreenListId == listId).Select(l => l.Label).ToList();
        prog.Log.RemoveScreenFromHourCommand.CanExecute(header.First).Should().BeTrue();
        post.Find<Button>("RemoveScreenButton")!.IsEffectivelyVisible.Should().BeTrue("l'en-tête de l'écran propose le geste");
        // La ligne d'un ecran dit ce que font Suppr et Ctrl+↑ / ↓ ici : la retirer de l'ecran, deplacer l'ecran entier.
        prog.Log.SelectedEntry = header.First;
        prog.Log.SelectedScreenHint.Should().Contain("Suppr la retire de l'écran pour cette heure").And.Contain("déplace l'écran entier");

        prog.Log.RemoveScreenFromHourCommand.Execute(header.First);
        ProgrammingTests.Settle(post);
        var ask = post.Dialogs.Current!;
        ask.Question.Should().Be($"Retirer l'écran « {name} » de l'heure {prog.Log.SelectedHour.Label} ?");
        ask.Detail.Should().StartWith($"Ses {spots.Count} lignes (« {spots[0]} »").And.Contain("son événement n'insérera rien").And.Contain("les campagnes gardent leurs réservations");
        ask.Verb.Should().Be("Retirer l'écran");
        ask.SafeChoice.Should().Be("Garder l'écran");
        ask.IsDestructive.Should().BeTrue();
        post.Shot3("log-retirer-ecran-1600x900");
        ask.ConfirmCommand.Execute(null);
        ProgrammingTests.Settle(post, 6);

        demo.FreeHourCalls.Should().Be(1);
        prog.Log.SelectedHour!.Lines.Should().NotContain(l => l.Dto.ScreenListId == listId, "les lignes de l'écran quittent l'heure");
        prog.LogPage.Rows.OfType<LogScreenRow>().Where(r => ReferenceEquals(r.First.Hour, prog.Log.SelectedHour)).Should().NotContain(r => r.First.Dto.ScreenListId == listId);
        prog.Log.Status.Should().Be($"Écran « {name} » retiré de l'heure {prog.Log.SelectedHour.Label}");
    }

    [AvaloniaFact]
    public async Task A_server_older_than_1_29_hides_both_gestures_and_is_never_called()
    {
        await using var post = new DemoPost(1600, 900);
        var (prog, demo) = OpenHour(post, PlannedHourUtc(), setup: d => d.FreeHours = false);
        post.Find<Button>("FreeHourButton")!.IsVisible.Should().BeFalse();
        prog.Log.ShowFreeHourGestures.Should().BeFalse();
        prog.Log.ToggleFreeHourCommand.CanExecute(null).Should().BeFalse();
        var header = prog.LogPage.Rows.OfType<LogScreenRow>().First();
        prog.Log.RemoveScreenFromHourCommand.CanExecute(header.First).Should().BeFalse();
        post.Find<Button>("RemoveScreenButton")?.IsEffectivelyVisible.Should().BeFalse();
        prog.Log.SelectedEntry = header.First;
        prog.Log.SelectedScreenHint.Should().NotContain("Retirer l'écran");
        demo.FreeHourCalls.Should().Be(0);
    }

    [AvaloniaFact]
    public async Task On_a_loaded_hour_a_server_older_than_1_33_greys_the_gesture_with_the_reason()
    {
        await using var post = new DemoPost(1600, 900);
        var hour = PlannedHourUtc(); // jamais l'heure reelle : demain 10:00, marquee chargee
        var (prog, demo) = OpenHour(post, hour, setup: d => { d.LoadedFreeHours = false; d.MarkLoaded(hour); });
        prog.Log.SelectedHour!.IsLoaded.Should().BeTrue();
        var button = post.Find<Button>("FreeHourButton")!;
        button.IsEffectivelyVisible.Should().BeTrue();
        button.IsEffectivelyEnabled.Should().BeFalse();
        ToolTip.GetTip(button).Should().Be("Heure déjà chargée dans la playlist d'antenne : ce serveur ne la marque plus (contrat 1.31 requis pour marquer une heure chargée). Mettez le serveur à jour.");
        var header = prog.LogPage.Rows.OfType<LogScreenRow>().FirstOrDefault(r => ReferenceEquals(r.First.Hour, prog.Log.SelectedHour));
        if (header is not null) prog.Log.RemoveScreenFromHourCommand.CanExecute(header.First).Should().BeFalse("l'heure se modifie dans la playlist d'antenne");
        demo.FreeHourCalls.Should().Be(0);
    }

    [AvaloniaFact]
    public async Task On_a_loaded_hour_not_started_a_1_33_server_marks_it_after_a_confirmation_that_says_the_air_playlist_follows()
    {
        await using var post = new DemoPost(1600, 900);
        var hour = PlannedHourUtc(); // demain 10:00, chargee en avance : elle n'a pas commence
        var (prog, demo) = OpenHour(post, hour, overrun: 3);
        demo.MarkLoaded(hour);
        post.Wait(prog.Log.LoadAsync(hour));
        ProgrammingTests.Settle(post);
        prog.Log.SelectedHour!.IsLoaded.Should().BeTrue();
        var button = post.Find<Button>("FreeHourButton")!;
        button.IsEffectivelyEnabled.Should().BeTrue("serveur 1.31 (démonstration), heure pas commencée");
        ((string?)ToolTip.GetTip(button)).Should().StartWith("Déjà chargée : elle passera en entier");

        prog.Log.ToggleFreeHourCommand.Execute(null);
        ProgrammingTests.Settle(post);
        var ask = post.Dialogs.Current!;
        ask.Detail.Should().Contain("Elle est déjà dans la playlist d'antenne : la règle s'applique tout de suite à ses lignes à venir.")
            .And.Contain("Un événement à heure fixe ne la coupe pas non plus").And.NotContain("coupe encore");
        post.Shot3("log-heure-libre-chargee-1600x900");
        ask.ConfirmCommand.Execute(null);
        ProgrammingTests.Settle(post, 6);

        demo.FreeHourCalls.Should().Be(1);
        prog.Log.SelectedHour!.IsFree.Should().BeTrue();
        prog.Log.SelectedHour.IsLoaded.Should().BeTrue("toujours chargée");
        prog.Log.SelectedHour.SummaryText.Should().Contain("HEURE LIBRE");
        prog.Log.Status.Should().EndWith("passée en heure libre : elle passera en entier (la playlist d'antenne suit)");
        prog.Log.HasFreeHourBanner.Should().BeTrue();
    }

    [AvaloniaFact]
    public async Task A_loaded_hour_that_has_started_cannot_be_marked_and_says_why()
    {
        await using var post = new DemoPost(1600, 900);
        var now = DateTime.UtcNow;
        var hour = new DateTime(now.Year, now.Month, now.Day, now.Hour, 0, 0, DateTimeKind.Utc); // l'heure en cours : son top est passe
        var (prog, demo) = OpenHour(post, hour, setup: d => d.MarkLoaded(hour));
        var button = post.Find<Button>("FreeHourButton")!;
        button.IsEffectivelyEnabled.Should().BeFalse();
        ToolTip.GetTip(button).Should().Be("L'heure a commencé à l'antenne (ou part dans moins de 20 secondes) : elle ne peut plus être marquée ni rendue ordinaire.");
        prog.Log.ToggleFreeHourCommand.CanExecute(null).Should().BeFalse();
        (await Assert.ThrowsAsync<InvalidOperationException>(() => demo.SetHourFreeAsync(1, hour, true))).Message.Should().Contain("a déjà commencé à l'antenne");
    }

    [AvaloniaFact]
    public async Task Regenerating_a_free_hour_says_the_mark_disappears()
    {
        // Relecture (remarque 6) : « Régénérer l'heure » recree l'heure, la marque heure libre disparait : la confirmation le dit.
        await using var post = new DemoPost(1600, 900);
        var hour = PlannedHourUtc();
        var (prog, demo) = OpenHour(post, hour, setup: d => { d.GetHoursAsync(1, hour, hour.AddHours(1)).GetAwaiter().GetResult(); d.SetHourFreeAsync(1, hour, true).GetAwaiter().GetResult(); });
        prog.Log.SelectedHour!.IsFree.Should().BeTrue();
        prog.Log.RegenerateHourCommand.Execute(null);
        ProgrammingTests.Settle(post);
        var asked = post.Dialogs.Current;
        asked.Should().NotBeNull();
        asked!.Detail.Should().EndWith("Elle redevient une heure ordinaire : la marque « Heure libre » disparaît.");
        asked.CancelCommand.Execute(null);
        ProgrammingTests.Settle(post);
        prog.Log.SelectedHour!.IsFree.Should().BeTrue("gardée");
    }

    [AvaloniaFact]
    public async Task In_a_screen_list_the_screen_cannot_be_removed_from_an_hour_whose_main_hour_is_loaded()
    {
        // Relecture (remarque 4) : liste d'un ecran affichee, heure principale deja chargee : « Retirer cet écran de l'heure… » est grise (le serveur refuserait).
        await using var post = new DemoPost(1600, 900);
        var day = PlannedHourUtc();
        var demo = (DemoLogStore)post.Session.Log;
        post.Wait(demo.GetHoursAsync(1, day, day.AddHours(8)));
        post.Wait(demo.SetGridAsync(1, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, 5, "default", 1))).ToList()));
        post.Wait(demo.GenerateAsync(1, new GenerationRequestDto(day, day.AddHours(8), true, false, null, 1)));
        // Deux heures de l'ecran generees : la premiere a son heure principale chargee.
        var screenHours = (await demo.GetHoursAsync(1, day, day.AddHours(8), 1)).Select(h => h.HourStartUtc).ToList();
        screenHours.Should().HaveCountGreaterThanOrEqualTo(2);
        var hour = screenHours[0];
        demo.MarkLoaded(hour);
        var prog = ProgrammingTests.Open(post);
        prog.Log.SelectedList = prog.Log.Lists.Single(l => l.Id == 1);
        ProgrammingTests.Settle(post);
        post.Wait(prog.Log.GoToEntryAsync(hour, -1));
        ProgrammingTests.Settle(post);
        prog.Log.ShowRemoveThisScreen.Should().BeTrue();
        prog.Log.SelectedHour!.HourStartUtc.Should().Be(hour);
        prog.Log.RemoveThisScreenCommand.CanExecute(null).Should().BeFalse("l'heure principale est chargée");
        post.Wait(prog.Log.GoToEntryAsync(screenHours[1], -1));
        ProgrammingTests.Settle(post);
        prog.Log.SelectedHour!.HourStartUtc.Should().Be(screenHours[1]);
        (prog.Log.SelectedHour.State, prog.Log.SelectedHour.IsGenerated, prog.Log.IsBusy).Should().Be((0, true, false));
        prog.Log.RemoveThisScreenCommand.CanExecute(null).Should().BeTrue("l'heure suivante est seulement planifiée");
    }

    // ------------------------------------------------------------------ le magasin de l'API devant un faux serveur

    private static readonly DateTime Hour = new(2026, 11, 11, 19, 0, 0, DateTimeKind.Utc);

    private static LogHourDto Answer(bool free) => new(1, Hour, 1, "Standard", Hour, 3_800_000, 200_000, 0, Array.Empty<LogEntryDto>(), Array.Empty<ScheduleConflictDto>(), IsFree: free);

    [Fact]
    public async Task Through_the_api_marking_puts_to_the_route_of_1_29_and_removing_a_screen_deletes_it()
    {
        var server = FakeApiServer.Modern((m, p, _) =>
            m == HttpMethod.Put && p.EndsWith("/free", StringComparison.Ordinal) ? FakeApiServer.Ok(Answer(true))
            : m == HttpMethod.Delete && p.Contains("/screens/", StringComparison.Ordinal) ? FakeApiServer.Ok(Answer(false)) : null, "1.29");
        using var api = new ApiClient(new Uri("http://serveur.test/"), handler: server);
        await api.LoginAsync("julie", "secret");
        var store = new ApiLogStore(api, "RADIO");
        store.SupportsFreeHours.Should().BeTrue();
        store.SupportsLoadedFreeHours.Should().BeFalse("un serveur 1.29 à 1.30 ne marque pas une heure chargée : le geste y reste grisé");

        (await store.SetHourFreeAsync(1, Hour, true)).IsFree.Should().BeTrue();
        await store.RemoveScreenFromHourAsync(1, Hour, 7);
        var put = server.Requests.Single(r => r.Method == HttpMethod.Put);
        put.PathAndQuery.Should().Be("/api/stations/RADIO/log/hours/2026-11-11T19:00:00.0000000Z/free");
        put.Body.Should().Contain("\"isFree\":true");
        server.Requests.Single(r => r.Method == HttpMethod.Delete).PathAndQuery.Should().Be("/api/stations/RADIO/log/hours/2026-11-11T19:00:00.0000000Z/screens/7");
    }

    [Fact]
    public async Task A_1_33_server_marks_a_loaded_hour_through_the_same_route_and_its_refusal_is_shown_as_it_is()
    {
        const string why = "L'heure de 20 h a déjà commencé à l'antenne : elle ne peut plus être marquée heure libre.";
        var server = FakeApiServer.Modern((m, p, _) => m == HttpMethod.Put && p.EndsWith("/free", StringComparison.Ordinal)
            ? new HttpResponseMessage(System.Net.HttpStatusCode.Conflict) { Content = System.Net.Http.Json.JsonContent.Create(new ApiErrorDto("opération refusée", why)) } : null, "1.31");
        using var api = new ApiClient(new Uri("http://serveur.test/"), handler: server);
        await api.LoginAsync("julie", "secret");
        var store = new ApiLogStore(api, "RADIO");
        store.SupportsLoadedFreeHours.Should().BeTrue();
        var refused = await Assert.ThrowsAsync<ApiException>(() => store.SetHourFreeAsync(1, Hour, true));
        refused.Message.Should().Contain(why, "le refus du serveur, tel quel : jamais « trop ancien »");
        server.Requests.Single(r => r.Method == HttpMethod.Put).PathAndQuery.Should().Be("/api/stations/RADIO/log/hours/2026-11-11T19:00:00.0000000Z/free");
    }

    [Fact]
    public async Task A_server_older_than_1_29_is_never_asked_and_a_missing_route_reads_as_too_old()
    {
        var old = FakeApiServer.Modern(contract: "1.28");
        using (var api = new ApiClient(new Uri("http://serveur.test/"), handler: old))
        {
            await api.LoginAsync("julie", "secret");
            var store = new ApiLogStore(api, "RADIO");
            store.SupportsFreeHours.Should().BeFalse();
            (await Assert.ThrowsAsync<NotSupportedException>(() => store.SetHourFreeAsync(1, Hour, true))).Message.Should().Be(FreeHourRules.TooOld);
            (await Assert.ThrowsAsync<NotSupportedException>(() => store.RemoveScreenFromHourAsync(1, Hour, 7))).Message.Should().Be(FreeHourRules.TooOld);
            old.Requests.Should().NotContain(r => r.PathAndQuery.Contains("/free", StringComparison.Ordinal) || r.PathAndQuery.Contains("/screens/", StringComparison.Ordinal),
                "jamais de route inconnue d'un serveur ancien");
        }

        // Un serveur qui annonce 1.29 sans avoir la route (404 sans corps d'erreur) : « trop ancien », jamais un refus ; un 404 écrit par le serveur reste son message.
        var missing = FakeApiServer.Modern((m, p, _) => p.EndsWith("/free", StringComparison.Ordinal) ? new HttpResponseMessage(System.Net.HttpStatusCode.NotFound) : null, "1.29");
        using var api2 = new ApiClient(new Uri("http://serveur.test/"), handler: missing);
        await api2.LoginAsync("julie", "secret");
        var store2 = new ApiLogStore(api2, "RADIO");
        (await Assert.ThrowsAsync<NotSupportedException>(() => store2.SetHourFreeAsync(1, Hour, true))).Message.Should().Be(FreeHourRules.TooOld);
    }
}
