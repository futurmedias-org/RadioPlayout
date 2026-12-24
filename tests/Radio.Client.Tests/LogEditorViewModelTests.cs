using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>Store de log bouchonne : heures en memoire, appels enregistres, operations simulees.</summary>
public sealed class FakeLogStore : ILogStore
{
    public readonly List<string> Calls = new();
    public readonly Dictionary<DateTime, LogHourDto> Hours = new();
    public Exception? Fail;

    public static readonly DateTime Day = new(2026, 9, 21, 0, 0, 0, DateTimeKind.Utc);

    public static LogEntryDto Entry(long id, DateTime hour, int pos, string artist, string title, int timing = 0, string? note = null, ItemKind kind = ItemKind.Music)
        => new(id, hour, pos, id, kind, title, artist, "/m/" + id, 200_000, new CuePointsDto(0, 200_000, null, null, null, null, null, 0), timing,
            timing != 0 ? hour : null, hour.AddSeconds(200 * pos), 200_000, "Musique", note, 0);

    public static LogHourDto Hour(DateTime start, int state = 0, params LogEntryDto[] entries)
        => new(1, start, 1, "Standard", start, 3_600_000, 0, state, entries, Array.Empty<ScheduleConflictDto>());

    public FakeLogStore()
    {
        var h10 = Day.AddHours(10);
        Hours[h10] = Hour(h10, 0,
            Entry(1, h10, 0, "", "Jingle", timing: 1, kind: ItemKind.Jingle),
            Entry(2, h10, 1, "Angèle", "Bruxelles"),
            Entry(3, h10, 2, "Stromae", "Alors on danse", note: "séparation artiste réduite de moitié"),
            Entry(4, h10, 3, "Daft Punk", "Get Lucky")) with
        {
            Conflicts = new[]
            {
                new ScheduleConflictDto(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Warning, h10, 2, "Stromae - Alors on danse : séparation artiste réduite de moitié"),
                new ScheduleConflictDto(ScheduleConflictKind.HourUnderrun, ConflictSeverity.Error, h10, 3, "Il manque 46:32 pour remplir l'heure"),
            },
            DeltaMs = -2_792_000,
        };
        var h11 = Day.AddHours(11);
        Hours[h11] = Hour(h11, 1, Entry(11, h11, 0, "Zaz", "Je veux"), Entry(12, h11, 1, "M", "Je dis aime"));
    }

    public Task<IReadOnlyList<LogHourDto>> GetHoursAsync(int stationId, DateTime fromUtc, DateTime toUtc, CancellationToken ct = default)
    {
        Calls.Add($"get:{fromUtc:MM-dd HH}-{toUtc:MM-dd HH}");
        if (Fail is not null) throw Fail;
        return Task.FromResult<IReadOnlyList<LogHourDto>>(Hours.Values.Where(h => h.HourStartUtc >= fromUtc && h.HourStartUtc < toUtc).OrderBy(h => h.HourStartUtc).ToList());
    }

    private (LogHourDto Hour, int Index) Find(long entryId)
    {
        foreach (var h in Hours.Values) { int i = h.Entries.ToList().FindIndex(e => e.Id == entryId); if (i >= 0) return (h, i); }
        throw new ArgumentException("inconnue");
    }

    public Task<LogHourDto> ReplaceEntryAsync(int stationId, long entryId, CancellationToken ct = default)
    {
        Calls.Add("replace:" + entryId);
        var (h, i) = Find(entryId);
        var list = h.Entries.ToList();
        list[i] = list[i] with { Id = 900 + entryId, MediaItemId = 900 + entryId, Artist = "Nouveau", Title = "Titre " + entryId, Note = "remplacé" };
        return Task.FromResult(Hours[h.HourStartUtc] = h with { Entries = list });
    }

    public Task<LogHourDto> RemoveEntryAsync(int stationId, long entryId, CancellationToken ct = default)
    {
        Calls.Add("remove:" + entryId);
        var (h, i) = Find(entryId);
        var list = h.Entries.ToList();
        list.RemoveAt(i);
        for (int k = 0; k < list.Count; k++) list[k] = list[k] with { Position = k };
        return Task.FromResult(Hours[h.HourStartUtc] = h with { Entries = list });
    }

    public Task<LogHourDto> MoveEntryAsync(int stationId, long entryId, int newPosition, CancellationToken ct = default)
    {
        Calls.Add($"move:{entryId}:{newPosition}");
        var (h, i) = Find(entryId);
        var list = h.Entries.ToList();
        var e = list[i];
        list.RemoveAt(i);
        list.Insert(newPosition, e);
        for (int k = 0; k < list.Count; k++) list[k] = list[k] with { Position = k };
        return Task.FromResult(Hours[h.HourStartUtc] = h with { Entries = list });
    }

    public Task<GenerationReportDto> GenerateAsync(int stationId, DateTime fromUtc, DateTime toUtc, bool overwrite, CancellationToken ct = default)
    {
        Calls.Add($"generate:{fromUtc:HH}-{toUtc:MM-dd HH}:{overwrite}");
        int n = 0;
        for (var t = fromUtc; t < toUtc; t = t.AddHours(1))
        {
            if (Hours.TryGetValue(t, out var ex) && (ex.State == 1 || !overwrite)) continue;
            Hours[t] = Hour(t, 0, Entry(5000 + n, t, 0, "Gen", "Titre"));
            n++;
        }
        return Task.FromResult(new GenerationReportDto(stationId, fromUtc, toUtc, n, 1, n, Array.Empty<ScheduleConflictDto>(), 0.3));
    }

    public Task<GenerationReportDto> RegenerateHourAsync(int stationId, DateTime hourStartUtc, CancellationToken ct = default)
    {
        Calls.Add($"regen:{hourStartUtc:HH}");
        Hours[hourStartUtc] = Hour(hourStartUtc, 0, Entry(7000, hourStartUtc, 0, "Regen", "Titre"));
        return Task.FromResult(new GenerationReportDto(stationId, hourStartUtc, hourStartUtc.AddHours(1), 1, 0, 1, Array.Empty<ScheduleConflictDto>(), 0.1));
    }

    // ---- « Régénérer la suite » (contrat 1.26) : le serveur fait foi, le bouchon rend l'apercu ou remplace les lignes a venir de l'heure.

    /// <summary>Faux : comme un serveur de moins de 1.26 (le geste reste grise, jamais appele).</summary>
    public bool RegeneratesLoaded = true;
    /// <summary>Refus rendu par le serveur (apercu et confirmation), null = accepte.</summary>
    public string? LoadedRefusal;
    public bool RegeneratesLoadedHours => RegeneratesLoaded;

    public Task<LoadedHourRegenerationDto> RegenerateLoadedHourAsync(int stationId, DateTime hourStartUtc, bool confirmed, string? previewToken = null, CancellationToken ct = default)
    {
        Calls.Add($"regen-loaded:{hourStartUtc:HH}:{(confirmed ? "confirm" : "preview")}{(previewToken is null ? "" : ":" + previewToken)}");
        if (!RegeneratesLoaded) throw new NotSupportedException(LoadedHourRegeneration.TooOld);
        if (LoadedRefusal is { } why) return Task.FromResult(LoadedHourRegenerationDto.Refused(hourStartUtc, why));
        var hour = Hours[hourStartUtc];
        var keep = hour.Entries.Take(1).ToList();
        var replaced = hour.Entries.Skip(1).Select(e => new LoadedHourLineDto(e.Id, e.Kind, e.Title, e.Artist, e.ScheduledAtUtc, e.AirLengthMs)).ToList();
        if (!confirmed)
            return Task.FromResult(new LoadedHourRegenerationDto(hourStartUtc, false, null, hourStartUtc.AddMinutes(4), "Standard", null, 1, replaced, Array.Empty<LoadedHourLineDto>(),
                Array.Empty<LoadedHourLineDto>(), Array.Empty<ScheduleConflictDto>(), null, LoadedHourRegeneration.Question($"{hourStartUtc:HH}:00"),
                LoadedHourRegeneration.Detail("11:04:00", replaced.Count, "Standard", 1, Array.Empty<LoadedHourLineDto>()), PreviewToken: "jeton-11"));
        var fresh = new List<LogEntryDto>(keep) { Entry(8000, hourStartUtc, 1, "Nouveau", "Suite tirée") };
        Hours[hourStartUtc] = hour with { Entries = fresh, Version = hour.Version + 1, EditedBy = "julie" };
        return Task.FromResult(new LoadedHourRegenerationDto(hourStartUtc, true, null, hourStartUtc.AddMinutes(4), "Standard", null, 1, replaced, Array.Empty<LoadedHourLineDto>(),
            new[] { new LoadedHourLineDto(8000, ItemKind.Music, "Suite tirée", "Nouveau", hourStartUtc.AddMinutes(4), 200_000) },
            new[] { new ScheduleConflictDto(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Warning, hourStartUtc, 1, "séparation assouplie") },
            "suite de l'heure 11h régénérée à partir de 11:04:00 : 1 élément(s) tiré(s), 1 remplacé(s)"));
    }

    public Task<LogHourDto> InsertEntryAsync(int stationId, DateTime hourStartUtc, int position, long mediaItemId, CancellationToken ct = default)
    {
        Calls.Add($"insert:{hourStartUtc:HH}:{(position == int.MaxValue ? "end" : position.ToString())}:{mediaItemId}");
        if (!Hours.TryGetValue(hourStartUtc, out var hour) || hour.State != 0) throw new ArgumentException("Heure non planifiée");
        var entries = hour.Entries.ToList();
        int idx = Math.Clamp(position, 0, entries.Count);
        entries.Insert(idx, Entry(9000 + mediaItemId, hourStartUtc, idx, "Média " + mediaItemId, "Ajouté"));
        for (int i = 0; i < entries.Count; i++) entries[i] = entries[i] with { Position = i };
        Hours[hourStartUtc] = hour with { Entries = entries };
        return Task.FromResult(Hours[hourStartUtc]);
    }
}

public sealed class LogEditorViewModelTests
{
    private static readonly DateTime Now = FakeLogStore.Day.AddHours(10).AddMinutes(30);

    private static (LogEditorViewModel Vm, FakeLogStore Store, StubDialogService Dialogs) Build()
    {
        var store = new FakeLogStore();
        var dialogs = new StubDialogService();
        var vm = new LogEditorViewModel(store, dialogs, 1, "RADIO1", TimeZoneInfo.Utc, () => Now);
        return (vm, store, dialogs);
    }

    [Fact]
    public async Task Load_builds_the_24_hours_of_the_day_and_selects_the_current_hour()
    {
        var (vm, store, _) = Build();
        await vm.LoadAsync();
        vm.Hours.Should().HaveCount(24);
        vm.Hours.Count(h => h.IsGenerated).Should().Be(2);
        vm.Hours[10].StateLabel.Should().Be("PLANIFIÉE");
        vm.Hours[11].StateLabel.Should().Be("CHARGÉE");
        vm.Hours[12].StateLabel.Should().Be("NON GÉNÉRÉE");
        vm.Hours[10].HasErrors.Should().BeTrue();
        vm.Hours[10].ConflictText.Should().Be("1 à corriger · 1 à vérifier");
        vm.Hours[11].ConflictText.Should().BeEmpty("rien n'est ecrit quand l'heure est propre");
        vm.Hours[10].DeltaText.Should().Be("−46:32");
        vm.SelectedHour.Should().BeSameAs(vm.Hours[10], "l'heure courante");
        vm.Entries.Should().HaveCount(4);
        vm.Entries[0].TimingLabel.Should().Be("H");
        vm.Entries[0].TypeLabel.Should().Be("JIN");
        vm.Entries[2].IsRelaxed.Should().BeTrue();
        vm.Conflicts.Should().HaveCount(2);
        vm.Conflicts[0].IsError.Should().BeTrue("les erreurs d'abord");
        vm.DaySummary.Should().Be("2/24 heures · 6 éléments · 1 à corriger · 1 à vérifier");
        vm.DateText.Should().Be("lundi 21 septembre 2026");
        store.Calls.Should().ContainSingle(c => c.StartsWith("get:09-21 00-09-22 00"));
    }

    [Fact]
    public async Task Day_and_current_hour_follow_the_station_time_zone()
    {
        // 10:30 UTC = 12:30 a Paris : la journee commence a 22:00 UTC la veille, l'heure courante est la 13e case.
        var paris = TimeZoneInfo.FindSystemTimeZoneById("Europe/Paris");
        var store = new FakeLogStore();
        var vm = new LogEditorViewModel(store, new StubDialogService(), 1, "RADIO1", paris, () => Now);
        await vm.LoadAsync();
        vm.Hours.Should().HaveCount(24);
        vm.Hours[0].HourStartUtc.Should().Be(FakeLogStore.Day.AddHours(-2));
        vm.Hours[0].Label.Should().Be("00:00");
        vm.SelectedHour!.Label.Should().Be("12:00");
        vm.SelectedHour.HourStartUtc.Should().Be(FakeLogStore.Day.AddHours(10));
        vm.Entries.Should().HaveCount(4, "l'heure 10:00 UTC du bouchon");
        vm.Entries[0].TimeText.Should().Be("12:00:00");
        store.Calls.Should().ContainSingle(c => c == "get:09-20 22-09-21 22");
    }

    [Fact]
    public async Task Replace_calls_the_store_and_keeps_the_position_selected()
    {
        var (vm, store, _) = Build();
        await vm.LoadAsync();
        vm.SelectedEntry = vm.Entries[2];
        vm.ReplaceSelectedCommand.CanExecute(null).Should().BeTrue();
        await vm.ReplaceSelectedCommand.ExecuteAsync(null);
        store.Calls.Should().Contain("replace:3");
        vm.Entries[2].Artist.Should().Be("Nouveau");
        vm.SelectedEntry.Should().BeSameAs(vm.Entries[2]);
        vm.Status.Should().Contain("Nouveau — Titre 3");
        vm.HasError.Should().BeFalse();
    }

    [Fact]
    public async Task Remove_asks_for_confirmation_and_does_nothing_when_refused()
    {
        var (vm, store, dialogs) = Build();
        await vm.LoadAsync();
        vm.SelectedEntry = vm.Entries[1];
        dialogs.Answer = false;
        await vm.RemoveSelectedCommand.ExecuteAsync(null);
        store.Calls.Should().NotContain(c => c.StartsWith("remove"));
        vm.Entries.Should().HaveCount(4);

        dialogs.Answer = true;
        await vm.RemoveSelectedCommand.ExecuteAsync(null);
        store.Calls.Should().Contain("remove:2");
        vm.Entries.Should().HaveCount(3);
        vm.SelectedEntry!.Position.Should().Be(1, "la ligne suivante prend la selection");
        vm.Hours[10].Count.Should().Be(3);
    }

    [Fact]
    public async Task Move_up_and_down_respect_bounds_and_follow_the_entry()
    {
        var (vm, store, _) = Build();
        await vm.LoadAsync();
        vm.SelectedEntry = vm.Entries[0];
        vm.MoveUpCommand.CanExecute(null).Should().BeFalse();
        vm.MoveDownCommand.CanExecute(null).Should().BeTrue();
        vm.SelectedEntry = vm.Entries[3];
        vm.MoveDownCommand.CanExecute(null).Should().BeFalse();
        await vm.MoveUpCommand.ExecuteAsync(null);
        store.Calls.Should().Contain("move:4:2");
        vm.SelectedEntry!.Id.Should().Be(4);
        vm.SelectedEntry.Position.Should().Be(2);
        vm.Entries[3].Id.Should().Be(3);
    }

    [Fact]
    public async Task Loaded_hour_is_read_only_here()
    {
        var (vm, _, _) = Build();
        await vm.LoadAsync();
        vm.SelectedHour = vm.Hours[11];
        vm.Entries.Should().HaveCount(2);
        vm.SelectedEntry.Should().NotBeNull();
        vm.ReplaceSelectedCommand.CanExecute(null).Should().BeFalse();
        vm.RemoveSelectedCommand.CanExecute(null).Should().BeFalse();
        vm.MoveDownCommand.CanExecute(null).Should().BeFalse();
        // Heure chargée pas encore finie (contrat 1.26) : les lignes restent en lecture seule, le geste de l'heure régénère sa suite.
        vm.RegenerateHourCommand.CanExecute(null).Should().BeTrue("« Régénérer la suite » : ce qui reste à venir, à partir de ce qui joue");
        vm.RegenerateHourLabel.Should().Be("Régénérer la suite");
        vm.SelectedHour = vm.Hours[12];
        vm.Entries.Should().BeEmpty();
        vm.RegenerateHourCommand.CanExecute(null).Should().BeFalse("rien a regenerer : heure non generee");
    }

    [Fact]
    public async Task Generate_day_confirms_overwrite_only_when_planned_hours_exist_and_reports()
    {
        var (vm, store, dialogs) = Build();
        await vm.LoadAsync();
        dialogs.Answer = false;
        await vm.GenerateDayCommand.ExecuteAsync(null);
        dialogs.Asked.Should().ContainSingle("une heure planifiee existe : confirmation demandee");
        store.Calls.Should().NotContain(c => c.StartsWith("generate"));

        dialogs.Answer = true;
        await vm.GenerateDayCommand.ExecuteAsync(null);
        store.Calls.Should().Contain("generate:00-09-22 00:True");
        vm.Hours.Count(h => h.IsGenerated).Should().Be(24);
        vm.Hours[11].IsLoaded.Should().BeTrue("l'heure chargee n'est pas touchee");
        vm.Status.Should().StartWith("23 heures générées");
        vm.HasError.Should().BeFalse();

        // Lendemain : aucune heure planifiee, pas de confirmation.
        await vm.NextDayCommand.ExecuteAsync(null);
        vm.DateText.Should().Be("mardi 22 septembre 2026");
        int asked = dialogs.Asked.Count;
        await vm.GenerateDayCommand.ExecuteAsync(null);
        dialogs.Asked.Should().HaveCount(asked);
        store.Calls.Should().Contain("generate:00-09-23 00:False");
    }

    [Fact]
    public async Task Regenerate_hour_confirms_and_reloads_that_hour()
    {
        var (vm, store, dialogs) = Build();
        await vm.LoadAsync();
        vm.RegenerateHourCommand.CanExecute(null).Should().BeTrue();
        await vm.RegenerateHourCommand.ExecuteAsync(null);
        dialogs.Asked.Should().ContainSingle();
        store.Calls.Should().Contain("regen:10");
        vm.SelectedHour!.Label.Should().Be("10:00");
        vm.Entries.Should().ContainSingle(e => e.Artist == "Regen");
    }

    [Fact]
    public async Task Store_failure_is_shown_never_thrown()
    {
        var (vm, store, _) = Build();
        store.Fail = new InvalidOperationException("serveur injoignable");
        await vm.LoadAsync();
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("serveur injoignable");
        vm.Hours.Should().BeEmpty();
    }

    [Fact]
    public async Task Selecting_a_conflict_selects_its_line()
    {
        var (vm, _, _) = Build();
        await vm.LoadAsync();
        vm.SelectConflict(vm.Conflicts.First(c => c.IsWarning));
        vm.SelectedEntry!.Position.Should().Be(2);
    }

    /// <summary>Un conflit se lit en trois morceaux : gravite en mots, libelle du catalogue, phrase ; le conseil vient du serveur ou du catalogue ; le detail va dans l'infobulle.</summary>
    [Fact]
    public async Task Conflict_rows_show_label_sentence_advice_and_keep_the_detail_for_the_tooltip()
    {
        var (vm, _, _) = Build();
        await vm.LoadAsync();
        var error = vm.Conflicts[0];
        error.SeverityLabel.Should().Be("À CORRIGER");
        error.Label.Should().Be("Heure trop courte");
        error.PositionText.Should().Be("#4");
        error.Message.Should().StartWith("Il manque 46:32");
        error.Advice.Should().Be("Ajoutez un titre, ou un remplissage automatique en fin d'horloge.", "sans conseil du serveur, celui du catalogue");
        error.ToolTipText.Should().BeNull("sans detail du serveur, pas d'infobulle ; jamais de valeur d'enumeration a l'ecran");

        var warning = vm.Conflicts[1];
        warning.SeverityLabel.Should().Be("À VÉRIFIER");
        warning.Label.Should().Be("Rotation assouplie");
        warning.IsWarning.Should().BeTrue();

        var served = new LogConflictViewModel(new ScheduleConflictDto(ScheduleConflictKind.MarkerGap, ConflictSeverity.Error, FakeLogStore.Day, 7,
            "Rien n'est prévu pendant 2:07 avant le repère souple de 23:46:40 : silence à l'antenne si le repère attend son heure.",
            "Ajoutez un titre avant le repère.", "repère souple à +46:40 · trou 2:07 · tolérance 30 s"));
        served.Label.Should().Be("Trou avant un repère");
        served.Advice.Should().Be("Ajoutez un titre avant le repère.", "le conseil du serveur, plus precis, l'emporte");
        served.Detail.Should().Be("repère souple à +46:40 · trou 2:07 · tolérance 30 s");
        served.ToolTipText.Should().Be(served.Detail);
        served.PositionText.Should().Be("#8");

        var info = new LogConflictViewModel(new ScheduleConflictDto(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info, FakeLogStore.Day, null, "Heure modifiée à la main le 23/09 à 12:00 par julie · v4"));
        info.SeverityLabel.Should().Be("INFO");
        info.Label.Should().Be("Modifiée à la main");
        info.IsInfo.Should().BeTrue();
        info.PositionText.Should().BeEmpty();
        info.Advice.Should().Be("Rien à faire.");
        ConflictHelpRowViewModel.All().Should().HaveCount(ScheduleConflictText.Catalogue.Count).And.Contain(r => r.Label == "Rotation assouplie" && r.IsWarning && r.Advice.Contains("RÈGLES"));
        LogEditorViewModel.DaySummaryText(24, 24, 933, 0, 0).Should().Be("24/24 heures · 933 éléments · rien à corriger");
    }

    // ------------------------------------------------------------------ refonte 2026-10 (lot B)

    /// <summary>Le LOG se lit comme une playlist mAirList : toutes les lignes du jour, une heure = un bloc ; une ligne d'un autre bloc choisit son heure.</summary>
    [Fact]
    public async Task Day_lines_are_grouped_by_hour_and_choosing_a_line_of_another_hour_chooses_that_hour()
    {
        var (vm, _, _) = Build();
        await vm.LoadAsync();
        vm.DayEntries.Should().HaveCount(6, "les lignes des deux heures generees");
        vm.DayEntries.Select(e => e.Hour!.Label).Distinct().Should().Equal("10:00", "11:00");
        vm.Hours[10].IsExpanded.Should().BeTrue("l'heure choisie est depliee");
        vm.Hours[10].IsCurrent.Should().BeTrue();
        vm.Hours[11].IsExpanded.Should().BeFalse("les autres blocs restent replies");
        vm.Hours[10].ShowClockName.Should().BeTrue("premiere heure de l'horloge");
        vm.Hours[11].ShowClockName.Should().BeFalse("meme horloge : le nom n'est pas repete");
        vm.Hours[10].SummaryText.Should().Be("PLANIFIÉE · 4 éléments · 13:20 · écart −46:32");
        vm.HourTitle.Should().Be("Heure 10:00 · Standard");

        vm.SelectedEntry = vm.DayEntries.Single(e => e.Id == 12);
        vm.SelectedHour.Should().BeSameAs(vm.Hours[11]);
        vm.SelectedEntry!.Id.Should().Be(12, "la ligne reste choisie");
        vm.Entries.Should().HaveCount(2);
        vm.Hours[10].IsCurrent.Should().BeFalse();
        vm.Hours[11].IsExpanded.Should().BeTrue();
        vm.SelectedHourHint.Should().Contain("se modifient dans la playlist d'antenne", "heure chargée : ses lignes se retouchent dans la playlist (contrat 1.26 : sa suite se régénère)");

        vm.ToggleHourCommand.Execute(vm.Hours[11]);
        vm.Hours[11].IsExpanded.Should().BeFalse("un bloc deplie se replie");
        vm.SelectedHour.Should().BeSameAs(vm.Hours[11], "l'heure reste choisie");
        vm.ToggleHourCommand.Execute(vm.Hours[10]);
        vm.Hours[10].IsExpanded.Should().BeFalse("le bloc de 10:00, reste deplie, se replie");
        vm.ToggleHourCommand.Execute(vm.Hours[10]);
        vm.SelectedHour.Should().BeSameAs(vm.Hours[10], "un bloc replie se deplie et devient l'heure choisie");
        vm.ExpandAllHoursCommand.Execute(null);
        vm.Hours.Where(h => h.IsGenerated).Should().OnlyContain(h => h.IsExpanded);
        vm.CollapseOtherHoursCommand.Execute(null);
        vm.Hours.Where(h => h.IsExpanded).Should().ContainSingle().Which.Should().BeSameAs(vm.Hours[10]);
        vm.SelectedHour = vm.Hours[12];
        vm.SelectedHourHint.Should().Contain("non générée").And.Contain("Régénérer…");
    }

    [Fact]
    public async Task An_edit_replaces_the_lines_of_its_hour_in_place_in_the_day()
    {
        var (vm, _, _) = Build();
        await vm.LoadAsync();
        vm.SelectedEntry = vm.Entries[2];
        await vm.ReplaceSelectedCommand.ExecuteAsync(null);
        vm.DayEntries.Select(e => e.Id).Should().Equal(new long[] { 1, 2, 903, 4, 11, 12 }, "la nouvelle ligne prend la place de l'ancienne, l'heure suivante ne bouge pas");
        vm.SelectedEntry.Should().BeSameAs(vm.DayEntries[2], "meme instance dans la liste du jour et dans l'heure");
    }

    /// <summary>Regle T7 : chaque confirmation pose la question et porte le verbe ; un element sans artiste s'ecrit par son titre seul.</summary>
    [Fact]
    public async Task Confirmations_name_the_action_and_the_item()
    {
        var (vm, _, dialogs) = Build();
        await vm.LoadAsync();
        dialogs.Answer = false;
        vm.SelectedEntry = vm.Entries[0];
        await vm.RemoveSelectedCommand.ExecuteAsync(null);
        dialogs.Confirmations.Last().Should().Match<ConfirmRequest>(c => c.Question == "Retirer « Jingle » de l'heure 10:00 ?" && c.Verb == "Retirer" && c.Severity == ConfirmSeverity.Destructive && c.SafeChoice == "Annuler");
        await vm.RegenerateHourCommand.ExecuteAsync(null);
        dialogs.Confirmations.Last().Should().Match<ConfirmRequest>(c => c.Question == "Régénérer l'heure 10:00 ?" && c.Verb == "Régénérer l'heure" && c.Severity == ConfirmSeverity.Destructive);
        await vm.GenerateDayCommand.ExecuteAsync(null);
        dialogs.Confirmations.Last().Should().Match<ConfirmRequest>(c => c.Question == "Régénérer les heures planifiées du lundi 21 septembre 2026 ?" && c.Verb == "Régénérer 1 heure" && c.Detail.Contains("modifications à la main sont perdues"));
        dialogs.Asked.Should().NotContain("Programmation", "plus jamais le contexte en guise de question");
    }

    [Fact]
    public void Tabs_are_named_in_the_order_of_the_job_and_open_from_the_command_line()
    {
        var vm = new LogEditorViewModel(new FakeLogStore(), new StubDialogService(), 1, "RADIO1", TimeZoneInfo.Utc, () => Now);
        Enum.GetValues<ProgrammingTab>().Select(ProgrammingTabs.Name).Should().Equal("LOG", "GRILLE", "HORLOGES", "SÉQUENCES", "RÈGLES", "CAMPAGNES", "VOICE TRACK");
        ProgrammingTabs.Arguments.Values.Should().NotContain(ProgrammingTab.VoiceTracks, "l'ancienne fenetre Windows n'a pas l'onglet VOICE TRACK (poste Avalonia seulement)");
        LogEditorViewModel.GridTab.Should().Be((int)ProgrammingTab.Grid);
        LogEditorViewModel.ClocksTab.Should().Be(2, "les horloges suivent la grille qui les affecte");
        vm.SelectedTab = ProgrammingTab.Rules;
        vm.SelectedTabIndex.Should().Be(4);
        vm.IsLogTab.Should().BeFalse();
        ProgrammingTabs.FromArguments(new[] { "--demo", "--clocks" }).Should().Be(ProgrammingTab.Clocks);
        ProgrammingTabs.FromArguments(new[] { "--campaigns" }).Should().Be(ProgrammingTab.Campaigns);
        ProgrammingTabs.FromArguments(new[] { "--log-editor" }).Should().Be(ProgrammingTab.Log);
        ProgrammingTabs.FromArguments(new[] { "--demo" }).Should().BeNull();
    }

    [Fact]
    public async Task Close_confirmation_names_what_would_be_lost_rules_included()
    {
        var (vm, _, dialogs) = Build();
        vm.ConfirmClose().Should().BeTrue("rien a perdre : pas de question");
        await vm.RulesEditor.LoadAsync();
        vm.RulesEditor.ArtistSeparationMin = 5;
        vm.HasUnsavedChanges.Should().BeTrue("des regles non enregistrees comptent");
        dialogs.Answer = false;
        vm.ConfirmClose().Should().BeFalse();
        dialogs.Confirmations.Last().Should().Be(new ConfirmRequest("Fermer la programmation sans enregistrer ?", "Non enregistré : les règles. Ces modifications seront perdues.",
            "Fermer sans enregistrer", ConfirmSeverity.Destructive, "Continuer l'édition"));
    }

    [Fact]
    public async Task Hour_rail_writes_the_gap_against_the_tolerance_and_the_audit_without_a_version_number()
    {
        var (vm, _, _) = Build();
        await vm.LoadAsync();
        var hour = new LogHourViewModel(FakeLogStore.Day, TimeZoneInfo.Utc);
        hour.Apply(FakeLogStore.Hour(FakeLogStore.Day, 0) with { DeltaMs = -4_000 });
        (hour.IsShort, hour.IsLong).Should().Be((false, false), "−0:04 reste dans la tolerance de −5 s");
        hour.DeltaText.Should().Be("−0:04");
        hour.Apply(FakeLogStore.Hour(FakeLogStore.Day, 0) with { DeltaMs = -6_000 });
        hour.IsShort.Should().BeTrue();
        hour.Apply(FakeLogStore.Hour(FakeLogStore.Day, 0) with { DeltaMs = 11_000 });
        hour.IsLong.Should().BeTrue("au-dela de +10 s le dernier titre sera coupe");
        hour.Apply(FakeLogStore.Hour(FakeLogStore.Day, 0) with { Version = 3, EditedBy = "julie", EditedFrom = "10.0.0.12", EditedAtUtc = FakeLogStore.Day.AddHours(14).AddMinutes(5) });
        hour.AuditText.Should().Be("modifiée par julie (10.0.0.12) le lun. 21/09 à 14:05");
        Wording.FindBanned(hour.AuditText).Should().BeEmpty("jamais « v3 » a l'ecran");
        vm.HourInsertTarget.Label.Should().Be("heure 10:00 · après la ligne 1");
    }

    [Fact]
    public async Task A_line_dropped_with_the_mouse_lands_in_its_own_planned_hour_and_nowhere_else()
    {
        var (vm, store, _) = Build();
        await vm.LoadAsync();
        vm.SelectedHour = vm.Hours[11];
        var loaded = vm.Entries[0];
        vm.CanDragEntry(loaded).Should().BeFalse("heure deja chargee : lecture seule ici");
        vm.SelectedHour = vm.Hours[10];
        var e = vm.Entries.ToList();
        e.Select(x => x.Id).Should().Equal(1, 2, 3, 4);
        vm.CanDragEntry(e[3]).Should().BeTrue();

        vm.DropPositionFor(e[3], e[1], after: false).Should().Be(1, "lachee sur le haut de la 2e ligne : elle prend sa place");
        vm.DropPositionFor(e[0], e[2], after: true).Should().Be(2, "vers le bas, la ligne quitte d'abord sa place");
        vm.DropPositionFor(e[0], e[3], after: true).Should().Be(3, "sous la derniere ligne");
        vm.DropPositionFor(e[1], e[2], after: false).Should().Be(-1, "meme place");
        vm.DropPositionFor(e[1], e[0], after: true).Should().Be(-1, "meme place");
        vm.DropPositionFor(e[1], loaded, after: false).Should().Be(-1, "une ligne ne change pas d'heure");
        vm.DropPositionFor(loaded, e[1], after: false).Should().Be(-1);

        await vm.MoveEntryToAsync(e[3], 1);
        store.Calls.Should().Contain("move:4:1", "meme appel au serveur que Monter / Descendre");
        vm.SelectedEntry!.Id.Should().Be(4, "la ligne deplacee reste choisie");
        vm.Entries.Select(x => x.Id).Should().Equal(1, 4, 2, 3);
        vm.Status.Should().Be("Déplacé en position 2");
    }
}
