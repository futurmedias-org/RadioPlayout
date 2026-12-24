using System.Net;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Programmation › LOG : selection de plusieurs lignes et retrait groupe (contrat 1.32, complement ADR-0011 du 2026-11-17). Ctrl+A,
/// Ctrl+clic, Maj+clic et Maj+↑/↓ choisissent des lignes (coche ecrite et fond) ; Suppr ou « Retirer N lignes » demande une confirmation qui dit combien,
/// lesquelles, dans quelles heures et ce qui restera (ecran pub, voix, passee) ; une seule demande part au serveur. Sans reponse, le poste relit et
/// dit « peut-être », jamais « refusé ». Face a un serveur de moins de 1.32 le geste est grise avec sa raison ; une ligne seule se retire comme avant.
/// Demonstration headless ; le magasin de l'API est joue devant un faux serveur.
/// </summary>
public sealed class BulkRemovalTests
{
    private static DateTime PlannedHourUtc() => TimeZoneInfo.ConvertTimeToUtc(DateTime.Today.AddDays(1).AddHours(10), TimeZoneInfo.Local);

    private static string Cap(string s) => char.ToUpperInvariant(s[0]) + s[1..];

    private static (ProgrammingScreenViewModel Prog, DemoLogStore Demo) OpenHour(DemoPost post, DateTime hour, Action<DemoLogStore>? setup = null)
    {
        var demo = (DemoLogStore)post.Session.Log;
        setup?.Invoke(demo);
        post.Wait(demo.GetHoursAsync(1, hour, hour.AddHours(2)));
        var prog = ProgrammingTests.Open(post);
        post.Wait(prog.Log.GoToEntryAsync(hour, -1));
        ProgrammingTests.Settle(post);
        prog.Log.SelectedHour!.HourStartUtc.Should().Be(hour);
        return (prog, demo);
    }

    private static void Key(DemoPost post, Key key, RawInputModifiers mods = RawInputModifiers.None)
    {
        post.Window.KeyPress(key, mods, PhysicalKey.None, null);
        post.Tick(2);
        ProgrammingTests.Settle(post, 2);
    }

    /// <summary>Clic (avec touches) au centre de la rangee de la ligne, amenee a l'ecran.</summary>
    private static void Click(DemoPost post, LogEntryViewModel entry, RawInputModifiers mods = RawInputModifiers.None)
    {
        var list = post.Find<ListBox>("DayList")!;
        var prog = post.Shell.Programming;
        var row = prog.LogPage.Rows.OfType<LogLineRow>().First(r => ReferenceEquals(r.Entry, entry));
        list.ScrollIntoView(row);
        post.Tick(3);
        var item = list.GetVisualDescendants().OfType<ListBoxItem>().First(i => ReferenceEquals(i.DataContext, row));
        var at = item.TranslatePoint(new Point(item.Bounds.Width / 2, item.Bounds.Height / 2), post.Window)!.Value;
        post.Window.MouseDown(at, MouseButton.Left, mods);
        post.Window.MouseUp(at, MouseButton.Left, mods);
        post.Tick(3);
    }

    [AvaloniaFact]
    public async Task Ctrl_A_then_Delete_removes_the_hour_in_one_call_and_says_which_lines_stay_and_why()
    {
        await using var post = new DemoPost(1600, 900);

        {
            var hour = PlannedHourUtc();
            var (prog, demo) = OpenHour(post, hour);
            var lines = prog.Log.SelectedHour!.Lines.ToList();
            var screen = lines.Where(l => l.IsInScreen).ToList();
            screen.Should().NotBeEmpty("la démonstration intègre des écrans pub");
            var go = lines.Where(l => LogBulkRemoval.Refusal(l.Dto, 0, DateTime.UtcNow) is null).ToList();
            go.Count.Should().BeGreaterThan(5);
            var stay = lines.Except(go).ToList();
            string label = prog.Log.SelectedHour.Label;

            Key(post, Avalonia.Input.Key.A, RawInputModifiers.Control);
            prog.Log.HasMultiSelection.Should().BeTrue();
            prog.Log.MarkedCount.Should().Be(lines.Count);
            prog.LogPage.Rows.OfType<LogLineRow>().Where(r => ReferenceEquals(r.Entry.Hour, prog.Log.SelectedHour)).Should().OnlyContain(r => r.IsMarked);
            post.Find<TextBlock>("RemoveText")!.Text.Should().Be($"Retirer {lines.Count} lignes");
            post.Find<TextBlock>("SelectedLine")!.Text.Should().Be($"{lines.Count} lignes choisies · {label}");
            prog.Log.ReplaceSelectedCommand.CanExecute(null).Should().BeFalse("les gestes d'une seule ligne sont grisés");
            prog.Log.MoveUpCommand.CanExecute(null).Should().BeFalse();
            post.Find<Button>("RemoveButton")!.IsEffectivelyEnabled.Should().BeTrue();
            post.Shot3("log-plusieurs-lignes-1600x900");

            Key(post, Avalonia.Input.Key.Delete);
            var ask = post.Dialogs.Current;
            ask.Should().NotBeNull("une confirmation, toujours");
            ask!.Question.Should().Be($"Retirer {go.Count} lignes de l'heure {label} ?");
            ask.Detail.Should().StartWith("Elles quittent le log. Dans l'heure, les lignes qui suivent partent plus tôt, jusqu'à la prochaine heure fixe")
                .And.Contain($"{label} : « {go[0].Label} »")
                .And.Contain($"{lines.Count - go.Count} lignes ne seront pas retirées. {Cap(LogBulkRemoval.Refusal(stay[0].Dto, 0, DateTime.UtcNow)!)} : « {stay[0].Label} » ({label})")
                .And.Contain($"Ligne d'un écran pub (elle se retire avec l'écran ou dans sa liste) : « {screen[0].Label} » ({label})");
            ask.Verb.Should().Be($"Retirer {go.Count} lignes");
            ask.SafeChoice.Should().Be("Garder les lignes");
            ask.IsDestructive.Should().BeTrue();
            demo.BulkRemovalCalls.Should().Be(0, "rien avant la confirmation");
            post.Shot3("log-retrait-groupe-confirmation-1600x900");
            ask.ConfirmCommand.Execute(null);
            ProgrammingTests.Settle(post, 6);

            demo.BulkRemovalCalls.Should().Be(1, "une seule demande au serveur");
            demo.LastBulkRemoval.Should().Equal(go.Select(l => l.Id), "seules les lignes annoncées comme retirées partent");
            prog.Log.SelectedHour!.Lines.Select(l => l.Id).Should().Equal(lines.Except(go).Select(l => l.Id));
            prog.Log.Status.Should().Be($"{go.Count} lignes retirées ({label})");
            prog.Log.HasError.Should().BeFalse();
            prog.Log.HasMultiSelection.Should().BeFalse("la sélection revient à une ligne");
            post.Dialogs.Current.Should().BeNull("tout ce qui était annoncé est parti : rien à expliquer de plus");
            prog.LogPage.Rows.OfType<LogLineRow>().Should().NotContain(r => r.IsMarked);
        }

    }

    [AvaloniaFact]
    public async Task Shift_arrows_ctrl_click_and_shift_click_build_the_selection_across_two_hours_and_escape_returns_to_one_line()
    {
        await using var post = new DemoPost(1600, 900);

        {
            var hour = PlannedHourUtc();
            var (prog, demo) = OpenHour(post, hour);
            var next = prog.Log.Hours.First(h => h.HourStartUtc == hour.AddHours(1));
            next.IsExpanded = true;
            ProgrammingTests.Settle(post);
            var lines = prog.Log.SelectedHour!.Lines.Where(l => !l.IsInScreen).ToList();
            prog.Log.SelectedEntry = lines[1];
            ProgrammingTests.Settle(post, 2);

            Key(post, Avalonia.Input.Key.Down, RawInputModifiers.Shift);
            Key(post, Avalonia.Input.Key.Down, RawInputModifiers.Shift);
            var day = prog.Log.DayEntries.ToList();
            int i1 = day.IndexOf(lines[1]);
            prog.Log.MarkedEntries.Should().Equal(day.Skip(i1).Take(3), "Maj+↓ deux fois : trois lignes de suite");
            prog.Log.SelectedEntry.Should().BeSameAs(day[i1 + 2]);
            Key(post, Avalonia.Input.Key.Up, RawInputModifiers.Shift);
            prog.Log.MarkedEntries.Should().Equal(day.Skip(i1).Take(2), "Maj+↑ revient vers l'ancre");

            // Ctrl+clic ajoute une ligne plus loin, puis l'enlève.
            var far = lines[^1];
            Click(post, far, RawInputModifiers.Control);
            prog.Log.MarkedEntries.Should().Equal(day.Skip(i1).Take(2).Append(far));
            prog.LogPage.Rows.OfType<LogLineRow>().Single(r => ReferenceEquals(r.Entry, far)).IsMarked.Should().BeTrue();
            var check = post.Window.GetVisualDescendants().OfType<Control>().Where(c => c.Name == "MarkedCheck" && c.IsEffectivelyVisible).ToList();
            check.Should().NotBeEmpty("une ligne choisie porte une coche écrite, jamais la couleur seule");
            Click(post, far, RawInputModifiers.Control);
            prog.Log.MarkedEntries.Should().Equal(day.Skip(i1).Take(2));

            // Maj+clic dans l'heure suivante : de l'ancre jusqu'a elle, par-dessus le changement d'heure.
            var target = next.Lines.First(l => !l.IsInScreen);
            Click(post, target, RawInputModifiers.Shift);
            var marked = prog.Log.MarkedEntries;
            marked.Select(e => e.Hour).Distinct().Should().HaveCount(2);
            marked[^1].Should().BeSameAs(target);
            post.Find<TextBlock>("SelectedLine")!.Text.Should().EndWith($" · {prog.Log.Hours.First(h => h.HourStartUtc == hour).Label} et {next.Label}");
            prog.Log.RemoveSelectedCommand.Execute(null);
            ProgrammingTests.Settle(post);
            post.Dialogs.Current!.Question.Should().EndWith($"des heures {prog.Log.Hours.First(h => h.HourStartUtc == hour).Label} et {next.Label} ?");
            post.Dialogs.Current.CancelCommand.Execute(null);
            ProgrammingTests.Settle(post);
            demo.BulkRemovalCalls.Should().Be(0, "gardées");
            prog.Log.HasMultiSelection.Should().BeTrue("la sélection reste après « Garder »");

            Key(post, Avalonia.Input.Key.Escape);
            prog.Log.HasMultiSelection.Should().BeFalse("Échap revient à une seule ligne, sans quitter la Programmation");
            post.Shell.Programming.SelectedTab.Should().Be(ProgrammingTab.Log);
            prog.Log.RemoveSelectedCommand.CanExecute(null).Should().BeTrue();

            // Un clic simple revient aussi a une seule ligne.
            Key(post, Avalonia.Input.Key.A, RawInputModifiers.Control);
            prog.Log.HasMultiSelection.Should().BeTrue();
            Click(post, lines[2]);
            prog.Log.HasMultiSelection.Should().BeFalse();
            prog.Log.SelectedEntry!.Id.Should().Be(lines[2].Id);
        }

    }

    [AvaloniaFact]
    public async Task A_server_older_than_1_32_greys_the_group_with_its_reason_and_one_line_still_goes_as_before()
    {
        await using var post = new DemoPost(1600, 900);

        {
            var (prog, demo) = OpenHour(post, PlannedHourUtc(), d => d.BulkRemoval = false);
            Key(post, Avalonia.Input.Key.A, RawInputModifiers.Control);
            prog.Log.HasMultiSelection.Should().BeTrue();
            prog.Log.RemoveSelectedCommand.CanExecute(null).Should().BeFalse();
            var button = post.Find<Button>("RemoveButton")!;
            button.IsEffectivelyEnabled.Should().BeFalse();
            ToolTip.GetTip(button).Should().Be("Ce serveur est trop ancien pour retirer plusieurs lignes d'un coup (contrat 1.32 requis) : retirez-les une à une, ou mettez-le à jour.");
            Key(post, Avalonia.Input.Key.Delete);
            post.Dialogs.Current.Should().BeNull();
            demo.BulkRemovalCalls.Should().Be(0, "jamais la route d'un serveur qui ne la connaît pas");

            Key(post, Avalonia.Input.Key.Escape);
            var one = prog.Log.SelectedEntry!;
            one.IsInScreen.Should().BeFalse();
            int before = prog.Log.SelectedHour!.Lines.Count;
            post.AnswerNextDialog(confirm: true);
            Key(post, Avalonia.Input.Key.Delete);
            ProgrammingTests.Settle(post, 6);
            prog.Log.SelectedHour!.Lines.Should().HaveCount(before - 1, "une ligne seule part par l'ancienne route");
            prog.Log.Status.Should().Be($"Retiré : {one.Label}");
        }

    }

    [AvaloniaTheory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task Without_an_answer_the_log_is_reread_and_the_post_never_says_refused(bool removedAnyway)
    {
        await using var post = new DemoPost(1600, 900);

        {
            var (prog, demo) = OpenHour(post, PlannedHourUtc());
            var go = prog.Log.SelectedHour!.Lines.Where(l => !l.IsInScreen && LogBulkRemoval.Refusal(l.Dto, 0, DateTime.UtcNow) is null).Take(3).ToList();
            prog.Log.SelectedEntry = go[0];
            prog.Log.ToggleMark(go[1]);
            prog.Log.ToggleMark(go[2]);
            demo.LoseNextBulkAnswer = removedAnyway;
            post.AnswerNextDialog(confirm: true);
            prog.Log.RemoveSelectedCommand.Execute(null);
            ProgrammingTests.Settle(post, 8);

            demo.BulkRemovalCalls.Should().Be(1, "le poste ne redemande pas de lui-même");
            prog.Log.Status.ToLowerInvariant().Should().NotContain("refus");
            var ids = prog.Log.DayEntries.Select(e => e.Id).ToList();
            if (removedAnyway)
            {
                ids.Should().NotIntersectWith(go.Select(g => g.Id));
                prog.Log.Status.Should().Be("Le serveur n'a pas répondu à temps, mais le log relu le confirme : les 3 lignes sont retirées.");
                prog.Log.HasError.Should().BeFalse();
                post.Dialogs.Current.Should().BeNull();
            }
            else
            {
                ids.Should().Contain(go.Select(g => g.Id));
                prog.Log.Status.Should().Be("Le serveur n'a pas répondu à temps. Les 3 lignes sont toujours dans le log relu : recommencez si elles doivent partir.");
                prog.Log.HasError.Should().BeTrue();
                post.Dialogs.Current!.Question.Should().Be("Retrait : pas de réponse du serveur");
            }
        }

    }

    [AvaloniaFact]
    public async Task Lines_the_server_keeps_are_named_with_its_reason()
    {
        // Le poste croit les lignes a venir ; l'horloge du serveur les dit passees : il les garde, le poste le dit ligne par ligne.
        await using var post = new DemoPost(1600, 900);

        {
            var (prog, demo) = OpenHour(post, PlannedHourUtc(), d => d.BulkNow = () => DateTime.UtcNow.AddDays(3));
            var go = prog.Log.SelectedHour!.Lines.Where(l => !l.IsInScreen && LogBulkRemoval.Refusal(l.Dto, 0, DateTime.UtcNow) is null).Take(2).ToList();
            prog.Log.SelectedEntry = go[0];
            prog.Log.ToggleMark(go[1]);
            post.AnswerNextDialog(confirm: true);
            prog.Log.RemoveSelectedCommand.Execute(null);
            ProgrammingTests.Settle(post, 8);
            string label = prog.Log.SelectedHour!.Label;
            prog.Log.Status.Should().Be($"Aucune ligne retirée. 2 lignes n'ont pas été retirées. Déjà passée : « {go[0].Label} » ({label}), « {go[1].Label} » ({label}).");
            prog.Log.HasError.Should().BeTrue();
            post.Dialogs.Current!.Detail.Should().Be(prog.Log.Status, "la phrase s'écrit en entier");
        }

    }


    [AvaloniaFact]
    public async Task A_reread_keeps_the_marked_lines_that_still_exist()
    {
        await using var post = new DemoPost(1600, 900);
        var (prog, demo) = OpenHour(post, PlannedHourUtc());
        var lines = prog.Log.SelectedHour!.Lines.Where(l => !l.IsInScreen).Take(4).ToList();
        prog.Log.SelectedEntry = lines[0];
        prog.Log.ToggleMark(lines[1]);
        prog.Log.ToggleMark(lines[2]);
        prog.Log.ToggleMark(lines[3]);
        prog.Log.SelectedEntry!.Id.Should().Be(lines[3].Id);
        // Un autre poste retire l'une des lignes choisies ; la journee se relit (F5, synchronisation).
        post.Wait(demo.RemoveEntryAsync(1, lines[1].Id));
        Key(post, Avalonia.Input.Key.F5);
        ProgrammingTests.Settle(post, 6);

        prog.Log.MarkedEntries.Select(e => e.Id).Should().Equal(lines[0].Id, lines[2].Id, lines[3].Id);
        prog.Log.SelectedEntry!.Id.Should().Be(lines[3].Id, "la ligne courante reste la même");
        prog.Log.IsMarked(prog.Log.SelectedEntry).Should().BeTrue();
        prog.LogPage.Rows.OfType<LogLineRow>().Count(r => r.IsMarked).Should().Be(3);
        post.Find<TextBlock>("RemoveText")!.Text.Should().Be("Retirer 3 lignes");
        prog.Log.RemoveSelectedCommand.CanExecute(null).Should().BeTrue();
    }

    [AvaloniaFact]
    public async Task A_plain_click_on_the_current_line_after_shift_click_returns_to_one_line_and_only_then_it_can_be_dragged()
    {
        await using var post = new DemoPost(1600, 900);
        var (prog, _) = OpenHour(post, PlannedHourUtc());
        var lines = prog.Log.SelectedHour!.Lines.Where(l => !l.IsInScreen).ToList();
        Click(post, lines[1]);
        Click(post, lines[4], RawInputModifiers.Shift);
        prog.Log.HasMultiSelection.Should().BeTrue();
        prog.Log.SelectedEntry.Should().BeSameAs(lines[4]);
        prog.Log.CanDragEntry(lines[4]).Should().BeFalse("plusieurs lignes choisies : on ne glisse pas une seule d'entre elles");

        Click(post, lines[4]);
        prog.Log.HasMultiSelection.Should().BeFalse("clic simple sur la ligne courante : une seule ligne");
        prog.Log.SelectedEntry!.Id.Should().Be(lines[4].Id);
        prog.LogPage.Rows.OfType<LogLineRow>().Should().NotContain(r => r.IsMarked);
        prog.Log.CanDragEntry(prog.Log.SelectedEntry).Should().BeTrue();
    }

    [AvaloniaFact]
    public async Task In_a_screen_list_ctrl_a_and_delete_names_the_spots_and_their_campaigns()
    {
        await using var post = new DemoPost(1600, 900);
        var day = PlannedHourUtc();
        var demo = (DemoLogStore)post.Session.Log;
        post.Wait(demo.GetHoursAsync(1, day, day.AddHours(8)));
        post.Wait(demo.SetGridAsync(1, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, 5, "default", 1))).ToList()));
        post.Wait(demo.GenerateAsync(1, new GenerationRequestDto(day, day.AddHours(8), true, false, null, 1)));
        var hour = (await demo.GetHoursAsync(1, day, day.AddHours(8), 1)).First().HourStartUtc;
        var prog = ProgrammingTests.Open(post);
        prog.Log.SelectedList = prog.Log.Lists.Single(l => l.Id == 1);
        ProgrammingTests.Settle(post);
        post.Wait(prog.Log.GoToEntryAsync(hour, -1));
        ProgrammingTests.Settle(post);
        var spots = prog.Log.SelectedHour!.Lines.ToList();
        spots.Should().HaveCountGreaterThan(1);

        Key(post, Avalonia.Input.Key.A, RawInputModifiers.Control);
        Key(post, Avalonia.Input.Key.Delete);
        var ask = post.Dialogs.Current!;
        ask.Detail.Should().Contain($"Écran « {prog.Log.ListName} » : {spots.Count} spots quittent l'écran, « {spots[0].Label} » (campagne « {spots[0].Source[6..]} »)")
            .And.EndWith("Les campagnes gardent leurs réservations : le relevé comptera un passage de moins.");
        ask.ConfirmCommand.Execute(null);
        ProgrammingTests.Settle(post, 6);
        demo.BulkRemovalCalls.Should().Be(1);
        prog.Log.SelectedHour!.Lines.Should().BeEmpty("la démonstration cherche aussi dans les listes d'écran");
    }


    [AvaloniaFact]
    public async Task A_reread_keeps_a_shift_selection_whose_current_line_is_not_the_first_of_the_hour()
    {
        await using var post = new DemoPost(1600, 900);
        var (prog, _) = OpenHour(post, PlannedHourUtc());
        var lines = prog.Log.SelectedHour!.Lines.Where(l => !l.IsInScreen).ToList();
        Click(post, lines[1]);
        Key(post, Avalonia.Input.Key.Down, RawInputModifiers.Shift);
        Key(post, Avalonia.Input.Key.Down, RawInputModifiers.Shift);
        var day = prog.Log.DayEntries.ToList();
        var expected = day.Skip(day.IndexOf(lines[1])).Take(3).Select(e => e.Id).ToList();
        prog.Log.MarkedEntries.Select(e => e.Id).Should().Equal(expected);
        long current = prog.Log.SelectedEntry!.Id;

        Key(post, Avalonia.Input.Key.F5);
        ProgrammingTests.Settle(post, 6);

        prog.Log.MarkedEntries.Select(e => e.Id).Should().Equal(expected, "la relecture garde la sélection");
        prog.Log.SelectedEntry!.Id.Should().Be(current, "et la ligne courante");
        prog.LogPage.Rows.OfType<LogLineRow>().Count(r => r.IsMarked).Should().Be(3);
        // Encore Maj+↓ : la plage repart de la meme ancre.
        Key(post, Avalonia.Input.Key.Down, RawInputModifiers.Shift);
        prog.Log.MarkedEntries.Should().HaveCount(4);
    }

    // ------------------------------------------------------------------ le magasin de l'API devant un faux serveur

    private const string Station = "/api/stations/RADIO";

    private static LogEntriesRemovalDto Answer() => new(Array.Empty<LogHourDto>(), new[] { new LogEntryRemovalLineDto(4, DateTime.UtcNow, "A", "B") },
        new[] { new LogEntryRemovalLineDto(5, DateTime.UtcNow, "C", "D", LogBulkRemoval.KeptVoice) });

    [Fact]
    public async Task Through_the_api_the_lines_are_posted_once_to_the_route_of_1_32()
    {
        var server = FakeApiServer.Modern((m, p, _) => m == HttpMethod.Post && p == Station + "/log/entries/remove" ? FakeApiServer.Ok(Answer()) : null, "1.32");
        using var api = new ApiClient(new Uri("http://serveur.test/"), handler: server);
        await api.LoginAsync("julie", "secret");
        var store = new ApiLogStore(api, "RADIO");
        store.SupportsBulkRemoval.Should().BeTrue();
        var done = await store.RemoveEntriesAsync(1, new long[] { 4, 5 });
        done.Kept.Single().Reason.Should().Be(LogBulkRemoval.KeptVoice);
        var post = server.Requests.Single(r => r.PathAndQuery.EndsWith("/entries/remove", StringComparison.Ordinal));
        post.Body.Should().Be("{\"entryIds\":[4,5]}");
    }

    [Fact]
    public async Task An_older_server_is_never_asked_and_a_missing_route_reads_as_too_old()
    {
        var old = FakeApiServer.Modern(contract: "1.30");
        using (var api = new ApiClient(new Uri("http://serveur.test/"), handler: old))
        {
            await api.LoginAsync("julie", "secret");
            var store = new ApiLogStore(api, "RADIO");
            store.SupportsBulkRemoval.Should().BeFalse();
            (await Assert.ThrowsAsync<NotSupportedException>(() => store.RemoveEntriesAsync(1, new long[] { 4 }))).Message.Should().Be(LogBulkRemoval.TooOld);
            old.Requests.Should().NotContain(r => r.PathAndQuery.Contains("/entries/remove", StringComparison.Ordinal));
        }
        var missing = FakeApiServer.Modern((m, p, _) => p.EndsWith("/entries/remove", StringComparison.Ordinal) ? new HttpResponseMessage(HttpStatusCode.NotFound) : null, "1.32");
        using var api2 = new ApiClient(new Uri("http://serveur.test/"), handler: missing);
        await api2.LoginAsync("julie", "secret");
        (await Assert.ThrowsAsync<NotSupportedException>(() => new ApiLogStore(api2, "RADIO").RemoveEntriesAsync(1, new long[] { 4 }))).Message.Should().Be(LogBulkRemoval.TooOld);
    }

    [Theory]
    [InlineData("coupure")]
    [InlineData("mandataire")]
    [InlineData("erreur interne")]
    public async Task Without_an_answer_the_store_says_maybe_and_a_written_refusal_stays_a_refusal(string failure)
    {
        var server = FakeApiServer.Modern((m, p, _) => !p.EndsWith("/entries/remove", StringComparison.Ordinal) ? null : failure switch
        {
            "coupure" => throw new HttpRequestException("liaison coupée"),
            "mandataire" => new HttpResponseMessage(HttpStatusCode.BadGateway),
            _ => new HttpResponseMessage(HttpStatusCode.InternalServerError),
        }, "1.32");
        using var api = new ApiClient(new Uri("http://serveur.test/"), handler: server);
        await api.LoginAsync("julie", "secret");
        await Assert.ThrowsAsync<LogRemovalUnknownException>(() => new ApiLogStore(api, "RADIO").RemoveEntriesAsync(1, new long[] { 4 }));

        var refusing = FakeApiServer.Modern((m, p, _) => p.EndsWith("/entries/remove", StringComparison.Ordinal) ? FakeApiServer.Error(HttpStatusCode.BadRequest, "requête invalide", "Aucune ligne à retirer.") : null, "1.32");
        using var api2 = new ApiClient(new Uri("http://serveur.test/"), handler: refusing);
        await api2.LoginAsync("julie", "secret");
        var said = await Assert.ThrowsAsync<ApiException>(() => new ApiLogStore(api2, "RADIO").RemoveEntriesAsync(1, new long[] { 4 }));
        said.Error!.Detail.Should().Be("Aucune ligne à retirer.");
    }
}
