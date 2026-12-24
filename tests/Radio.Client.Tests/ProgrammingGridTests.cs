using System.IO;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>Magasin bouchonne avec grille, horloges, listes, exceptions, apercu et import / export.</summary>
public sealed class FakeProgrammingStore : ILogStore
{
    public readonly List<string> Calls = new();
    public readonly Dictionary<(int List, int Day, int Hour, string Rotation), int> Grid = new();
    /// <summary>Sequence musicale par case, a cote de l'horloge.</summary>
    public readonly Dictionary<(int List, int Day, int Hour, string Rotation), int> GridSeq = new();
    public static PickSourceDto Cat(int id) => new(id, null, null, null, null, null, null, null);
    public readonly List<CategoryDto> Categories = new()
    {
        new(1, 1, "HIT", "Hits", ItemKind.Music, "#E8A33D", null), new(2, 1, "GOLD", "Gold", ItemKind.Music, "#4A90E2", null),
        new(3, 1, "JINGLE", "Jingles", ItemKind.Jingle, null, null), new(4, 1, "ALBUM", "Titres d'album", ItemKind.Music, null, null),
    };
    public readonly List<MusicTemplateDto> Templates = new()
    {
        new(11, 1, "JOURNEE", "Journée", null, new[] { new MusicTemplateSlotDto(1, 0, "HIT", Cat(1), 1), new MusicTemplateSlotDto(2, 1, "GOLD", Cat(2), 1), new MusicTemplateSlotDto(3, 2, "GOLD", Cat(2), 2) }),
        new(12, 1, "NUIT", "Nuit", "gold", new[] { new MusicTemplateSlotDto(4, 0, "GOLD", Cat(2), 1) }),
    };
    private int _nextTemplate = 13, _nextSlot = 100;
    public readonly List<AdCampaignDto> Campaigns = new()
    {
        new(21, 1, "Garage Martin", "Garage Martin SARL", 501, new DateOnly(2026, 10, 5), new DateOnly(2026, 10, 18), 3, true, null,
            new[] { new AdCampaignSlotDto(1, 8, 7), new AdCampaignSlotDto(1, 9, 7, 2), new AdCampaignSlotDto(2, 8, 7) }, "Spot Garage Martin", 20_000),
        new(22, 1, "Soldes (terminée)", "Galerie", 502, new DateOnly(2026, 1, 5), new DateOnly(2026, 1, 25), 1, false, null, new[] { new AdCampaignSlotDto(1, 8, 7) }, "Spot Soldes", 15_000),
    };
    private int _nextCampaign = 23;
    public RotationRulesDto Rules = new(60, 180, 30, true, 3, 15, 30);
    public readonly Dictionary<int, CategoryRuleDto> CategoryRules = new() { [3] = new CategoryRuleDto(3, 0, 0, null, 0, null, null) };
    public Task<RotationRulesDto> GetRulesAsync(int stationId, CancellationToken ct = default) { Calls.Add("rules"); return Task.FromResult(Rules); }
    public Task SaveRulesAsync(int stationId, RotationRulesDto rules, CancellationToken ct = default)
    {
        Calls.Add("saverules");
        if (FailOnSave is not null) throw FailOnSave;
        if (rules.RandomWindowPercent is < 1 or > 100) throw new ArgumentException("La fenêtre de tirage est entre 1 et 100 %.");
        Rules = rules;
        return Task.CompletedTask;
    }
    public Task<IReadOnlyList<CategoryRuleDto>> GetCategoryRulesAsync(int stationId, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<CategoryRuleDto>>(CategoryRules.Values.ToList());
    public Task SaveCategoryRuleAsync(CategoryRuleDto rule, CancellationToken ct = default)
    {
        Calls.Add($"savecatrule:{rule.CategoryId}:{(rule.IsEmpty ? "empty" : rule.TrackSeparationMin?.ToString() ?? "-")}");
        if (rule.IsEmpty) CategoryRules.Remove(rule.CategoryId); else CategoryRules[rule.CategoryId] = rule;
        return Task.CompletedTask;
    }
    public Task<IReadOnlyList<AdCampaignDto>> GetCampaignsAsync(int stationId, bool includeEnded = false, CancellationToken ct = default)
    {
        Calls.Add("campaigns:" + includeEnded);
        return Task.FromResult<IReadOnlyList<AdCampaignDto>>(Campaigns.Where(c => includeEnded || c.EndDate >= new DateOnly(2026, 9, 1)).ToList());
    }
    public Task<AdCampaignDto> SaveCampaignAsync(AdCampaignDto campaign, CancellationToken ct = default)
    {
        Calls.Add($"savecampaign:{campaign.Id}:{campaign.Name}:{campaign.Slots.Sum(s => s.Count)}");
        if (FailOnSave is not null) throw FailOnSave;
        if (campaign.MediaItemId == 999) throw new ArgumentException("Spot #999 introuvable dans la médiathèque de la station.");
        var existing = Campaigns.FirstOrDefault(c => c.Id == campaign.Id);
        if (existing is not null) Campaigns.Remove(existing);
        var saved = campaign with { Id = existing?.Id ?? _nextCampaign++, MediaTitle = "Spot #" + campaign.MediaItemId, MediaDurationMs = 20_000 };
        Campaigns.Add(saved);
        return Task.FromResult(saved);
    }
    public Task<bool> DeleteCampaignAsync(int stationId, int campaignId, CancellationToken ct = default) { Calls.Add("rmcampaign:" + campaignId); return Task.FromResult(Campaigns.RemoveAll(c => c.Id == campaignId) > 0); }
    public Task<AdCampaignReportDto> CampaignReportAsync(int stationId, int campaignId, DateTime fromUtc, DateTime toUtc, CancellationToken ct = default)
    {
        Calls.Add($"report:{campaignId}:{fromUtc:yyyy-MM-dd HH}:{toUtc:yyyy-MM-dd HH}");
        return Task.FromResult(new AdCampaignReportDto(campaignId, "Garage Martin", 501, "Spot Garage Martin", fromUtc, toUtc, 8, 3,
            new[] { new AdCampaignPlayDto(fromUtc.AddHours(8).AddMinutes(15), 20_000, "server", null), new AdCampaignPlayDto(fromUtc.AddHours(9).AddMinutes(15), 20_000, "server", null), new AdCampaignPlayDto(fromUtc.AddDays(1).AddHours(8), 19_500, "client", "coupé") }));
    }
    public readonly List<GridExceptionDto> Exceptions = new();
    public readonly List<LogListDto> Lists = new() { LogListDto.Main(1), new(7, 1, "PUB15", "Écran pub H15", 15, 1) };
    public static readonly PickSourceDto NoSource = new(null, null, null, null, null, null, null, null);
    public static ClockSlotDto Slot(int id, int pos, ClockSlotKind kind, string? label = null, int offsetMs = 0, int timing = 0, long? item = null, int? template = null, int? category = null, int? untilMs = null, int? max = null, int block = 1)
        => new(id, pos, kind, label, offsetMs, timing, item, template, category is { } c ? Cat(c) : NoSource, untilMs, max, block);
    /// <summary>STD : repere top horaire, jingle fixe (#900), un hit, remplissage jusqu'a 30:00, repere 30:00, remplissage jusqu'a la fin.</summary>
    public readonly List<ClockDto> Clocks = new()
    {
        new(1, 1, "STD", "Standard", "#4A90E2", null, new[]
        {
            Slot(1, 0, ClockSlotKind.Marker, "Top", 0, 1), Slot(2, 1, ClockSlotKind.Item, "Jingle", item: 900), Slot(3, 2, ClockSlotKind.Pick, "Hit", category: 1),
            Slot(4, 3, ClockSlotKind.Fill, "Bloc 1", untilMs: 30 * 60_000, block: 1), Slot(5, 4, ClockSlotKind.Marker, "Milieu", 30 * 60_000, 1), Slot(6, 5, ClockSlotKind.Fill, "Bloc 2", block: 2),
        }),
        new(2, 1, "MATIN", "Matinale", "#E8A33D", null, Array.Empty<ClockSlotDto>()),
    };
    private int _nextClock = 3, _nextClockSlot = 50;
    public Task<ClockDto> SaveClockAsync(ClockDto clock, CancellationToken ct = default)
    {
        Calls.Add($"saveclock:{clock.Id}:{clock.Code}:{clock.Slots.Count}");
        if (FailOnSave is not null) throw FailOnSave;
        var existing = Clocks.FirstOrDefault(c => c.Id == clock.Id) ?? Clocks.FirstOrDefault(c => c.Code == clock.Code);
        if (existing is not null) Clocks.Remove(existing);
        var saved = clock with { Id = existing?.Id ?? _nextClock++, Slots = clock.Slots.Select((s, i) => s with { Id = s.Id == 0 ? _nextClockSlot++ : s.Id, Position = i }).ToList() };
        Clocks.Add(saved);
        return Task.FromResult(saved);
    }
    public Task<bool> DeleteClockAsync(int stationId, int clockId, CancellationToken ct = default) { Calls.Add("rmclock:" + clockId); return Task.FromResult(Clocks.RemoveAll(c => c.Id == clockId) > 0); }
    public readonly Dictionary<(int List, DateTime Hour), LogHourDto> Hours = new();
    public Exception? FailOnSave;
    private int _nextException = 1;

    public FakeProgrammingStore()
    {
        for (int d = 0; d < 7; d++) for (int h = 0; h < 24; h++) Grid[(0, d, h, "default")] = 1;
        Grid[(0, 1, 7, "w1of2")] = 2;
    }

    public static readonly DateTime Day = new(2026, 9, 21, 0, 0, 0, DateTimeKind.Utc);

    public Task<IReadOnlyList<LogHourDto>> GetHoursAsync(int stationId, DateTime fromUtc, DateTime toUtc, CancellationToken ct = default) => GetHoursAsync(stationId, fromUtc, toUtc, 0, ct);
    public Task<IReadOnlyList<LogHourDto>> GetHoursAsync(int stationId, DateTime fromUtc, DateTime toUtc, int logListId, CancellationToken ct = default)
    {
        Calls.Add($"hours:{logListId}");
        return Task.FromResult<IReadOnlyList<LogHourDto>>(Hours.Where(kv => kv.Key.List == logListId && kv.Key.Hour >= fromUtc && kv.Key.Hour < toUtc).Select(kv => kv.Value).OrderBy(h => h.HourStartUtc).ToList());
    }
    public Task<LogHourDto> ReplaceEntryAsync(int stationId, long entryId, CancellationToken ct = default) => throw new NotSupportedException();
    public Task<LogHourDto> RemoveEntryAsync(int stationId, long entryId, CancellationToken ct = default) => throw new NotSupportedException();
    public Task<LogHourDto> MoveEntryAsync(int stationId, long entryId, int newPosition, CancellationToken ct = default) => throw new NotSupportedException();
    public Task<GenerationReportDto> GenerateAsync(int stationId, DateTime fromUtc, DateTime toUtc, bool overwrite, CancellationToken ct = default) => GenerateAsync(stationId, new GenerationRequestDto(fromUtc, toUtc, overwrite), ct);
    public Task<GenerationReportDto> GenerateAsync(int stationId, GenerationRequestDto r, CancellationToken ct = default)
    {
        Calls.Add($"generate:{r.FromUtc:MM-dd HH}-{r.ToUtc:MM-dd HH}:{r.Overwrite}:{r.KeepManual}:{r.LogListId}:{r.Seed}{(r.AllLists == true ? ":all" : "")}");
        int n = 0, skipped = 0;
        var conflicts = new List<ScheduleConflictDto>();
        for (var t = r.FromUtc; t < r.ToUtc; t = t.AddHours(1))
        {
            if (Hours.TryGetValue((r.LogListId, t), out var ex) && (ex.State == 1 || !r.Overwrite || (r.KeepManual && ex.IsManuallyEdited))) { skipped++; continue; }
            Hours[(r.LogListId, t)] = new LogHourDto(1, t, 1, "Standard", t, 3_600_000, 0, 0, new[] { FakeLogStore.Entry(100 + n, t, 0, "Gen", "Titre") }, Array.Empty<ScheduleConflictDto>(), r.LogListId, false);
            if (t.Hour == 4) conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.HourUnderrun, ConflictSeverity.Error, t, 0, "Il manque 10:00 pour remplir l'heure"));
            n++;
        }
        return Task.FromResult(new GenerationReportDto(stationId, r.FromUtc, r.ToUtc, n, skipped, n, conflicts, 0.2));
    }
    public Task<GenerationReportDto> RegenerateHourAsync(int stationId, DateTime hourStartUtc, CancellationToken ct = default) => throw new NotSupportedException();
    public Task<LogHourDto> InsertEntryAsync(int stationId, DateTime hourStartUtc, int position, long mediaItemId, CancellationToken ct = default) => throw new NotSupportedException();

    public Task<GenerationPreviewDto> PreviewGenerationAsync(int stationId, DateTime fromUtc, DateTime toUtc, int logListId = 0, CancellationToken ct = default)
    {
        Calls.Add($"preview:{fromUtc:MM-dd HH}-{toUtc:MM-dd HH}:{logListId}");
        var rows = new List<GenerationPreviewHourDto>();
        for (var t = fromUtc; t < toUtc; t = t.AddHours(1))
        {
            var ex = Hours.GetValueOrDefault((logListId, t));
            bool hole = logListId == 0 && t.Hour == 23;
            rows.Add(new GenerationPreviewHourDto(t, hole ? null : 1, hole ? null : "Standard", ex is not null, ex?.State ?? -1, ex?.IsManuallyEdited ?? false, null));
        }
        return Task.FromResult(new GenerationPreviewDto(stationId, logListId, fromUtc, toUtc, rows));
    }

    public Task<IReadOnlyList<LogListDto>> GetListsAsync(int stationId, CancellationToken ct = default) { Calls.Add("lists"); return Task.FromResult<IReadOnlyList<LogListDto>>(Lists.ToList()); }
    public Task<IReadOnlyList<ClockDto>> GetClocksAsync(int stationId, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<ClockDto>>(Clocks.ToList());
    public Task<IReadOnlyList<GridAssignmentDto>> GetGridAsync(int stationId, int logListId = 0, CancellationToken ct = default)
        => Task.FromResult<IReadOnlyList<GridAssignmentDto>>(Grid.Where(kv => kv.Key.List == logListId).Select(kv => new GridAssignmentDto(kv.Key.Day, kv.Key.Hour, kv.Value, kv.Key.Rotation, kv.Key.List, GridSeq.TryGetValue(kv.Key, out int seq) ? seq : null)).ToList());
    public Task SetGridAsync(int stationId, IReadOnlyList<GridAssignmentDto> cells, CancellationToken ct = default)
    {
        Calls.Add($"setgrid:{cells.Count}");
        if (FailOnSave is not null) throw FailOnSave;
        foreach (var c in cells)
        {
            var k = (c.LogListId, c.DayOfWeek, c.Hour, c.Rotation);
            if (c.ClockId == 0) { Grid.Remove(k); GridSeq.Remove(k); continue; }
            Grid[k] = c.ClockId;
            if (c.MusicTemplateId is { } seq) GridSeq[k] = seq; else GridSeq.Remove(k);
        }
        return Task.CompletedTask;
    }
    public Task<IReadOnlyList<MusicTemplateDto>> GetTemplatesAsync(int stationId, CancellationToken ct = default) { Calls.Add("templates"); return Task.FromResult<IReadOnlyList<MusicTemplateDto>>(Templates.ToList()); }
    public Task<IReadOnlyList<CategoryDto>> GetCategoriesAsync(int stationId, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<CategoryDto>>(Categories.ToList());
    public Task<MusicTemplateDto> SaveTemplateAsync(MusicTemplateDto template, CancellationToken ct = default)
    {
        Calls.Add($"savetemplate:{template.Id}:{template.Code}:{template.Slots.Count}");
        if (FailOnSave is not null) throw FailOnSave;
        if (template.Slots.Count == 0) throw new ArgumentException("Une séquence musicale doit avoir au moins un créneau.");
        var existing = Templates.FirstOrDefault(t => t.Id == template.Id) ?? Templates.FirstOrDefault(t => t.Code == template.Code);
        if (existing is not null) Templates.Remove(existing);
        var saved = template with { Id = existing?.Id ?? _nextTemplate++, Slots = template.Slots.Select(x => x with { Id = x.Id == 0 ? _nextSlot++ : x.Id }).ToList() };
        Templates.Add(saved);
        return Task.FromResult(saved);
    }
    public Task<IReadOnlyList<GridExceptionDto>> GetExceptionsAsync(int stationId, int logListId = 0, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<GridExceptionDto>>(Exceptions.Where(x => x.LogListId == logListId).ToList());
    public Task<GridExceptionDto> AddExceptionAsync(int stationId, GridExceptionDto exception, CancellationToken ct = default)
    {
        Calls.Add($"exception:{exception.Date:yyyy-MM-dd}:{exception.Hour}:{exception.ClockId}{(exception.MusicTemplateId is { } s ? ":seq" + s : "")}");
        var saved = exception with { Id = _nextException++ };
        Exceptions.Add(saved);
        return Task.FromResult(saved);
    }
    public Task<bool> RemoveExceptionAsync(int stationId, int exceptionId, CancellationToken ct = default) { Calls.Add("rmexception:" + exceptionId); return Task.FromResult(Exceptions.RemoveAll(x => x.Id == exceptionId) > 0); }
    public Task<string> ExportHourAsync(int stationId, DateTime hourStartUtc, string format, int logListId = 0, CancellationToken ct = default) { Calls.Add($"export:{hourStartUtc:HH}:{format}:{logListId}"); return Task.FromResult(format == "m3u" ? "#EXTM3U\n/a.mp3\n" : "<LogHour version=\"1\" />"); }
    public Task<LogHourDto> ImportHourAsync(int stationId, DateTime hourStartUtc, string content, int logListId = 0, CancellationToken ct = default)
    {
        Calls.Add($"import:{hourStartUtc:HH}:{logListId}:{content.Length}");
        var dto = new LogHourDto(1, hourStartUtc, null, "import", hourStartUtc, 0, 0, 0, new[] { FakeLogStore.Entry(500, hourStartUtc, 0, "Imp", "Orté") }, Array.Empty<ScheduleConflictDto>(), logListId, true);
        Hours[(logListId, hourStartUtc)] = dto;
        return Task.FromResult(dto);
    }
}

public sealed class ProgrammingGridTests
{
    private static async Task<(GridEditorViewModel Vm, FakeProgrammingStore Store, StubDialogService Dialogs)> Grid()
    {
        var store = new FakeProgrammingStore();
        var dialogs = new StubDialogService();
        var vm = new GridEditorViewModel(store, dialogs, 1);
        await vm.LoadAsync();
        return (vm, store, dialogs);
    }

    private static GridCellViewModel Cell(GridEditorViewModel vm, int day, int hour) => vm.AllCells.Single(c => c.DayOfWeek == day && c.Hour == hour);

    [Fact]
    public async Task Grid_loads_168_cells_with_clock_names_and_colours_monday_first()
    {
        var (vm, _, _) = await Grid();
        vm.Rows.Should().HaveCount(24);
        vm.Rows[0].Cells.Select(c => c.DayOfWeek).Should().Equal(1, 2, 3, 4, 5, 6, 0);
        vm.DayHeaders.Should().Equal("LUN", "MAR", "MER", "JEU", "VEN", "SAM", "DIM");
        vm.AllCells.Should().HaveCount(168).And.OnlyContain(c => c.ClockName == "Standard" && c.ClockColor == "#4A90E2" && !c.IsInherited);
        vm.CoverageText.Should().StartWith("168 cases sur 168 affectées");
        vm.Lists.Should().HaveCount(2);
        vm.SelectedList!.IsMain.Should().BeTrue();
        vm.Rotations.Should().HaveCount(GridRotation.All.Count);
        vm.Rotations[0].Label.Should().Be("Toutes les semaines");
    }

    [Fact]
    public async Task Rotation_layer_shows_inherited_cells_faded_and_edits_only_that_layer()
    {
        var (vm, store, _) = await Grid();
        vm.SelectedRotation = vm.Rotations.Single(r => r.Key == "w1of2");
        var mon7 = Cell(vm, 1, 7);
        mon7.ClockName.Should().Be("Matinale");
        mon7.IsInherited.Should().BeFalse();
        var mon8 = Cell(vm, 1, 8);
        mon8.ClockName.Should().Be("Standard");
        mon8.IsInherited.Should().BeTrue("aucune case w1of2 : on voit « toutes les semaines » en filigrane");
        vm.SelectedRotation.Label.Should().Be("Semaine 1 sur 2");
        vm.CoverageText.Should().StartWith("168 cases sur 168", "les cases héritées comptent : elles s'appliquent ces semaines-là");

        vm.ToggleCellCommand.Execute(mon8);
        vm.SelectedClock = vm.Clocks.Single(c => c.Code == "MATIN");
        vm.AssignCommand.Execute(null);
        mon8.ClockName.Should().Be("Matinale");
        mon8.IsInherited.Should().BeFalse();
        mon8.IsDirty.Should().BeTrue();
        vm.DirtyCount.Should().Be(1);
        vm.DirtyText.Should().Be("1 case modifiée, non enregistrée");

        await vm.SaveCommand.ExecuteAsync(null);
        store.Calls.Should().Contain("setgrid:1");
        store.Grid[(0, 1, 8, "w1of2")].Should().Be(2);
        store.Grid[(0, 1, 8, "default")].Should().Be(1, "la couche par defaut n'a pas bouge");
        vm.DirtyCount.Should().Be(0);

        // Effacer la case de rotation (toujours selectionnee) : elle retombe en filigrane sur la valeur par defaut.
        mon8.IsSelected.Should().BeTrue("l'affectation ne deselectionne pas");
        vm.ClearCellsCommand.Execute(null);
        mon8.IsInherited.Should().BeTrue();
        await vm.SaveCommand.ExecuteAsync(null);
        store.Grid.Should().NotContainKey((0, 1, 8, "w1of2"));
    }

    [Fact]
    public async Task Column_row_and_all_selection_toggle_and_assign_marks_only_changes()
    {
        var (vm, store, _) = await Grid();
        vm.SelectDayCommand.Execute(0);
        vm.SelectedCount.Should().Be(24);
        vm.SelectHourCommand.Execute(12);
        vm.SelectedCount.Should().Be(24 + 6);
        vm.SelectHourCommand.Execute(12);
        vm.SelectedCount.Should().Be(24 - 1, "la ligne complete se deselectionne, dimanche 12 h compris");
        vm.ClearSelectionCommand.Execute(null);
        vm.SelectedCount.Should().Be(0);
        vm.AssignCommand.CanExecute(null).Should().BeFalse("rien de selectionne");

        vm.SelectAllCommand.Execute(null);
        vm.SelectedClock = vm.Clocks[0];
        vm.AssignCommand.Execute(null);
        vm.DirtyCount.Should().Be(0, "affecter l'horloge deja en place ne change rien");
        vm.AssignClockCommand.Execute(vm.Clocks[1]);
        vm.DirtyCount.Should().Be(168);
        vm.RevertCommand.Execute(null);
        vm.DirtyCount.Should().Be(0);
        vm.AllCells.Should().OnlyContain(c => c.ClockName == "Standard");
        store.Calls.Should().NotContain(c => c.StartsWith("setgrid"));
    }

    [Fact]
    public async Task Copy_day_copies_every_rotation_and_save_errors_keep_the_edits()
    {
        var (vm, store, _) = await Grid();
        vm.CopyFromDay = 1; vm.CopyToDay = 3;
        vm.CopyDayCommand.Execute(null);
        vm.DirtyCount.Should().Be(1, "seule la case w1of2 du lundi 7 h differe du mercredi");
        store.FailOnSave = new InvalidOperationException("base injoignable");
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("injoignable");
        vm.DirtyCount.Should().Be(1, "les modifications ne sont pas perdues");
        store.FailOnSave = null;
        await vm.SaveCommand.ExecuteAsync(null);
        store.Grid[(0, 3, 7, "w1of2")].Should().Be(2);
    }

    [Fact]
    public async Task Exceptions_are_added_sorted_and_removed_after_confirmation()
    {
        var (vm, store, dialogs) = await Grid();
        vm.NewExceptionDate = new DateOnly(2026, 12, 25);
        vm.NewExceptionHour = null;
        vm.NewExceptionClock = vm.Clocks[1];
        vm.NewExceptionNote = "Noël";
        await vm.AddExceptionCommand.ExecuteAsync(null);
        vm.NewExceptionDate = new DateOnly(2026, 11, 11);
        vm.NewExceptionHour = 9;
        await vm.AddExceptionCommand.ExecuteAsync(null);
        vm.Exceptions.Select(x => x.Dto.Date).Should().BeInAscendingOrder();
        vm.Exceptions[0].HourText.Should().Be("09:00");
        vm.Exceptions[1].HourText.Should().Be("toute la journée");
        vm.Exceptions[1].Note.Should().Be("Noël");
        store.Calls.Should().Contain("exception:2026-12-25::2");

        dialogs.Answer = false;
        await vm.RemoveExceptionCommand.ExecuteAsync(vm.Exceptions[0]);
        vm.Exceptions.Should().HaveCount(2);
        dialogs.Answer = true;
        await vm.RemoveExceptionCommand.ExecuteAsync(vm.Exceptions[0]);
        vm.Exceptions.Should().HaveCount(1);
        store.Calls.Should().Contain("rmexception:2");
    }

    [Fact]
    public async Task Sequence_is_assigned_with_the_clock_or_alone_and_saved_on_the_cell()
    {
        var (vm, store, _) = await Grid();
        vm.Sequences.Select(s => s.Label).Should().Equal("Aucune séquence", "JOURNEE · Journée", "NUIT · Nuit");
        vm.CoverageText.Should().Contain("0 avec séquence");
        var mon8 = Cell(vm, 1, 8);
        mon8.HasSequence.Should().BeFalse();
        mon8.Tooltip.Should().Contain("sans séquence");

        // AFFECTER = horloge + sequence choisies
        vm.ToggleCellCommand.Execute(mon8);
        vm.SelectedClock = vm.Clocks[1];
        vm.SelectedSequence = vm.Sequences.Single(s => s.Code == "JOURNEE");
        vm.AssignCommand.Execute(null);
        mon8.ClockName.Should().Be("Matinale");
        mon8.SequenceCode.Should().Be("JOURNEE");
        mon8.Tooltip.Should().Contain("séquence JOURNEE");
        vm.DirtyCount.Should().Be(1);
        vm.CoverageText.Should().Contain("1 avec séquence");

        // « Séquence seule » sur une autre case : l'horloge reste, seule la sequence change ; une case sans horloge n'est pas touchee
        vm.ClearSelectionCommand.Execute(null);
        var tue9 = Cell(vm, 2, 9);
        vm.ToggleCellCommand.Execute(tue9);
        vm.SelectedSequence = vm.Sequences.Single(s => s.Code == "NUIT");
        vm.AssignSequenceCommand.Execute(null);
        tue9.ClockName.Should().Be("Standard");
        tue9.SequenceCode.Should().Be("NUIT");
        vm.DirtyCount.Should().Be(2);

        await vm.SaveCommand.ExecuteAsync(null);
        store.GridSeq[(0, 1, 8, "default")].Should().Be(11);
        store.GridSeq[(0, 2, 9, "default")].Should().Be(12);
        store.Grid[(0, 2, 9, "default")].Should().Be(1, "l'horloge n'a pas change");
        vm.DirtyCount.Should().Be(0);

        // « Aucune séquence » la retire ; re-affecter la meme valeur qu'en base ne compte pas comme modification
        vm.SelectedSequence = vm.Sequences[0];
        vm.AssignSequenceCommand.Execute(null);
        tue9.HasSequence.Should().BeFalse();
        vm.DirtyCount.Should().Be(1);
        vm.SelectedSequence = vm.Sequences.Single(s => s.Code == "NUIT");
        vm.AssignSequenceCommand.Execute(null);
        vm.DirtyCount.Should().Be(0, "retour a la valeur enregistree");

        // Exception avec sequence
        vm.NewExceptionDate = new DateOnly(2026, 12, 24);
        vm.NewExceptionClock = vm.Clocks[0];
        vm.NewExceptionSequence = vm.Sequences.Single(s => s.Code == "JOURNEE");
        await vm.AddExceptionCommand.ExecuteAsync(null);
        store.Calls.Should().Contain("exception:2026-12-24::1:seq11");
        vm.Exceptions.Single().SequenceText.Should().Be("· Journée");

        // La liste des sequences se rafraichit sans perdre le choix courant
        store.Templates.Add(new MusicTemplateDto(13, 1, "AFTER", "Après-midi", null, new[] { new MusicTemplateSlotDto(0, 0, "HIT", FakeProgrammingStore.Cat(1), 1) }));
        await vm.RefreshSequencesAsync();
        vm.Sequences.Should().HaveCount(4);
        vm.SelectedSequence.Code.Should().Be("NUIT");
    }

    [Fact]
    public async Task Switching_list_reloads_that_list_grid()
    {
        var (vm, store, _) = await Grid();
        vm.SelectedList = vm.Lists[1];
        await Task.Delay(50);
        vm.AllCells.Should().OnlyContain(c => !c.HasClock, "la liste pub n'a pas de grille");
        vm.CoverageText.Should().StartWith("0 case sur 168");
        vm.IsGridEmpty.Should().BeTrue("état vide écrit sur la grille");
    }
}

public sealed class GenerateViewModelTests
{
    private static readonly DateOnly Monday = new(2026, 9, 21);

    private static (GenerateViewModel Vm, FakeProgrammingStore Store) Build(int listId = 0)
    {
        var store = new FakeProgrammingStore();
        var vm = new GenerateViewModel(store, 1, TimeZoneInfo.Utc, store.Lists, listId, Monday);
        return (vm, store);
    }

    [Fact]
    public void Period_text_and_ranges_follow_the_dates_and_hour_window()
    {
        var (vm, _) = Build();
        vm.PeriodText.Should().Contain("lundi 21 septembre 2026").And.Contain("toute la journée").And.Contain("1 jour, 24 heures");
        vm.Ranges().Should().ContainSingle().Which.Should().Be((FakeProgrammingStore.Day, FakeProgrammingStore.Day.AddDays(1)));
        vm.ToDate = Monday.AddDays(2);
        vm.HourFrom = 6; vm.HourTo = 9;
        vm.PeriodText.Should().Contain("de 06:00 à 10:00").And.Contain("3 jours, 12 heures");
        vm.HourChoices.Should().HaveCount(24);
        vm.HourChoices[6].Label.Should().Be("06:00");
        var ranges = vm.Ranges();
        ranges.Should().HaveCount(3);
        ranges[1].Should().Be((FakeProgrammingStore.Day.AddDays(1).AddHours(6), FakeProgrammingStore.Day.AddDays(1).AddHours(10)));
        vm.HourTo = 3;
        vm.HourFrom.Should().Be(3, "la borne basse suit quand la haute passe dessous");
        vm.FromDate = Monday.AddDays(5);
        vm.ToDate.Should().Be(Monday.AddDays(5));
    }

    [Fact]
    public async Task Preview_classifies_hours_and_options_reclassify_without_a_new_call()
    {
        var (vm, store) = Build();
        var day = FakeProgrammingStore.Day;
        store.Hours[(0, day.AddHours(1))] = FakeLogStore.Hour(day.AddHours(1), 0) with { IsManuallyEdited = true };
        store.Hours[(0, day.AddHours(2))] = FakeLogStore.Hour(day.AddHours(2), 1);
        store.Hours[(0, day.AddHours(3))] = FakeLogStore.Hour(day.AddHours(3), 0);

        vm.RunCommand.CanExecute(null).Should().BeFalse("pas d'apercu");
        vm.Overwrite.Should().BeFalse("audit § 10 : « Écraser les heures planifiées » est decoche par defaut");
        vm.RunText.Should().Be("Générer");
        await vm.PreviewCommand.ExecuteAsync(null);
        vm.HasPreview.Should().BeTrue();
        vm.Preview.Should().HaveCount(24);
        vm.Preview[0].HourText.Should().Be("00:00", "une periode d'un jour : l'heure seule");
        vm.Preview[0].ActionText.Should().Be("à générer");
        vm.Preview[1].ActionText.Should().Be("conservée", "planifiee et l'option d'ecrasement decochee");
        vm.Preview[2].ActionText.Should().Be("déjà dans la playlist", "jamais « VERROUILLÉE » en rouge : un etat normal");
        vm.Preview[3].ActionText.Should().Be("conservée");
        vm.Preview[23].HasNoClock.Should().BeTrue();
        vm.Preview[23].ClockName.Should().Be("Aucune horloge dans la grille");
        vm.Summary.Should().Be("24 heures : 21 à générer, 0 à régénérer, 2 conservées, 1 déjà dans la playlist · 1 sans horloge dans la grille · liste principale : les écrans sont générés d'abord, leur place est réservée");
        vm.RunText.Should().Be("Générer 21 heures");
        vm.PreviewGroups.Select(g => g.Title).Should().Equal("21 heures à générer", "2 heures conservées", "1 heure déjà dans la playlist");
        vm.PreviewGroups.Select(g => g.IsExpanded).Should().Equal(new[] { true, false, false }, "ce qui sera ecrit d'abord, deplie ; le reste replie");
        vm.PreviewGroups[2].Detail.Should().Contain("intouchables");

        int calls = store.Calls.Count(c => c.StartsWith("preview"));
        vm.Overwrite = true;
        vm.Preview[1].ActionText.Should().Be("conservée", "modifiee a la main et « Garder les heures modifiées à la main » actif");
        vm.Preview[3].ActionText.Should().Be("à régénérer");
        vm.RunText.Should().Be("Générer 21 heures, en régénérer 1");
        vm.KeepManual = false;
        vm.Preview[1].ActionText.Should().Be("à régénérer");
        vm.PreviewGroups.Select(g => g.Title).Should().Equal("21 heures à générer", "2 heures à régénérer", "1 heure déjà dans la playlist");
        store.Calls.Count(c => c.StartsWith("preview")).Should().Be(calls, "reclassement local");

        vm.HourTo = 5;
        vm.HasPreview.Should().BeFalse("la periode a change : l'apercu est perime");
        vm.PreviewGroups.Should().BeEmpty();
        vm.RunText.Should().Be("Générer");
    }

    [Fact]
    public async Task Run_button_names_its_effect_and_a_multi_day_preview_writes_the_day()
    {
        var (vm, store) = Build();
        var day = FakeProgrammingStore.Day;
        for (int h = 0; h < 24; h++) store.Hours[(0, day.AddHours(h))] = FakeLogStore.Hour(day.AddHours(h), h < 11 ? 1 : 0);
        vm.Overwrite = true;
        await vm.PreviewCommand.ExecuteAsync(null);
        vm.RunText.Should().Be("Régénérer 13 heures");
        vm.PreviewGroups.Select(g => g.Title).Should().Equal("13 heures à régénérer", "11 heures déjà dans la playlist");
        vm.ToDate = Monday.AddDays(1);
        await vm.PreviewCommand.ExecuteAsync(null);
        vm.Preview[0].HourText.Should().Be("lun. 21/09 00:00", "plusieurs jours : le jour est ecrit");
        vm.Overwrite = false;
        vm.RunText.Should().Be("Générer 24 heures", "le lendemain n'existe pas encore");
    }

    /// <summary>Complement ADR-0020 du 2026-09-30 : « Toutes les listes » en tete, choisi depuis la principale, envoye au serveur ; la principale seule reste possible.</summary>
    [Fact]
    public async Task All_lists_is_offered_first_chosen_from_the_main_list_and_sent_as_such()
    {
        var (vm, store) = Build();
        vm.Lists[0].Should().Be(GenerateViewModel.AllListsEntry(1));
        vm.Lists[0].Name.Should().Be("Toutes les listes (écrans puis principale)");
        vm.IsAllLists.Should().BeTrue("depuis la liste principale, les ecrans sont generes avec elle");
        vm.Overwrite = true;
        vm.SeedText = "5";
        await vm.PreviewCommand.ExecuteAsync(null);
        await vm.RunCommand.ExecuteAsync(null);
        store.Calls.Where(c => c.StartsWith("generate")).Should().Equal(new[] { "generate:09-21 00-09-22 00:True:True:0:5:all" }, "l'apercu est celui de la principale, la demande porte sur toutes les listes");

        vm.SelectedList = vm.Lists.Single(l => l.IsMain);
        vm.IsAllLists.Should().BeFalse();
        await vm.PreviewCommand.ExecuteAsync(null);
        await vm.RunCommand.ExecuteAsync(null);
        store.Calls.Where(c => c.StartsWith("generate")).Last().Should().Be("generate:09-21 00-09-22 00:True:True:0:5", "« Liste principale » : la principale seule");
        Build(listId: 7).Vm.SelectedList.Code.Should().Be("PUB15", "depuis un ecran, l'ecran seul");
    }

    [Fact]
    public async Task Run_generates_each_range_with_the_options_and_reports_conflicts_by_hour()
    {
        var (vm, store) = Build(listId: 7);
        vm.SelectedList.Code.Should().Be("PUB15");
        vm.ToDate = Monday.AddDays(1);
        vm.HourFrom = 4; vm.HourTo = 6;
        vm.SeedText = "42";
        vm.Overwrite = true;
        vm.KeepManual = false;
        bool completed = false;
        vm.Completed += () => completed = true;
        await vm.PreviewCommand.ExecuteAsync(null);
        await vm.RunCommand.ExecuteAsync(null);
        store.Calls.Where(c => c.StartsWith("generate")).Should().Equal("generate:09-21 04-09-21 07:True:False:7:42", "generate:09-22 04-09-22 07:True:False:7:42");
        vm.Report!.HoursGenerated.Should().Be(6);
        vm.ReportText.Should().StartWith("6 heures générées, 6 éléments · 2 problèmes à corriger");
        vm.ReportText.Should().NotContainAny("erreur", "alerte", "avertissement");
        vm.Conflicts.Should().HaveCount(2).And.OnlyContain(c => c.IsError && c.HourText.EndsWith("04:00"));
        vm.Groups.Should().ContainSingle().Which.HeaderText.Should().Be("Heure trop courte ×2");
        vm.Groups[0].IsExpanded.Should().BeTrue("un groupe a corriger est deplie d'office");
        vm.Groups[0].ScopeText.Should().Be("lun. 21/09 04:00 · mar. 22/09 04:00");
        vm.HasError.Should().BeTrue("des erreurs sont a lire");
        completed.Should().BeTrue();
        vm.HasPreview.Should().BeFalse();
    }

    /// <summary>Un rapport de 150 lignes se lit en groupes : « Rotation assouplie ×14 » replie, ce qui est a corriger deplie et en tete.</summary>
    [Fact]
    public void Report_groups_conflicts_by_label_errors_first_and_folds_long_groups()
    {
        var (vm, _) = Build();
        var day = FakeProgrammingStore.Day;
        var list = new List<ScheduleConflictDto>();
        for (int i = 0; i < 14; i++) list.Add(new ScheduleConflictDto(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Warning, day.AddHours(i % 5), i, $"Titre {i} : séparation artiste réduite de moitié pour trouver un titre — même artiste il y a 30 min (minimum 1 h)."));
        list.Add(new ScheduleConflictDto(ScheduleConflictKind.MarkerGap, ConflictSeverity.Error, day.AddHours(21), 12, "Rien n'est prévu pendant 2:07 avant le repère souple de 21:46:40 : silence à l'antenne si le repère attend son heure."));
        list.Add(new ScheduleConflictDto(ScheduleConflictKind.HourLocked, ConflictSeverity.Warning, day.AddHours(3), null, "Cette heure est déjà chargée dans la playlist d'antenne : elle n'a pas été regénérée."));
        list.Add(new ScheduleConflictDto(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Info, day.AddHours(2), 4, "X : même album il y a 20 min (minimum 30 min), écart accepté dans le budget de pénalité."));
        list.Add(new ScheduleConflictDto(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Error, day.AddHours(1), 9, "Aucun titre ne respectait les règles : Y passe alors que le même artiste est passé il y a 5 min (c'était le seul titre disponible)."));

        vm.ShowConflicts(list);
        vm.Conflicts.Should().HaveCount(18);
        vm.Conflicts.Take(2).Should().OnlyContain(c => c.IsError, "a corriger d'abord");
        vm.Groups.Select(g => g.HeaderText).Should().Equal("Règles ignorées ×1", "Trou avant un repère ×1", "Rotation assouplie ×14", "Heure déjà à l'antenne ×1", "Écart accepté ×1");
        // Les groupes a corriger et les groupes courts sont deplies, le long groupe a verifier est replie.
        vm.Groups.Select(g => g.IsExpanded).Should().Equal(new[] { true, true, false, true, true });
        var relaxed = vm.Groups[2];
        relaxed.SeverityLabel.Should().Be("À VÉRIFIER");
        relaxed.IsWarning.Should().BeTrue();
        relaxed.Count.Should().Be(14);
        relaxed.ScopeText.Should().Be("5 heures");
        relaxed.Explanation.Should().Contain("séparation");
        relaxed.Rows.Should().OnlyContain(r => r.Label == "Rotation assouplie" && r.Advice.Contains("RÈGLES"));
        relaxed.ToggleGlyph.Should().Be("▸");
        vm.Groups[1].ScopeText.Should().Be("lun. 21/09 21:00");

        vm.ToggleAllText.Should().Be("Tout déplier");
        vm.ToggleAllCommand.Execute(null);
        vm.Groups.Should().OnlyContain(g => g.IsExpanded);
        relaxed.ToggleGlyph.Should().Be("▾");
        vm.ToggleAllText.Should().Be("Tout replier");
        vm.ToggleAllCommand.Execute(null);
        vm.Groups.Should().OnlyContain(g => !g.IsExpanded);
    }

    [Fact]
    public void Describe_summarises_a_report_in_operator_words()
    {
        var day = FakeProgrammingStore.Day;
        var conflicts = new List<ScheduleConflictDto>();
        for (int i = 0; i < 2; i++) conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.NoClock, ConflictSeverity.Error, day.AddHours(i), null, "x"));
        for (int i = 0; i < 5; i++) conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Warning, day.AddHours(i), i, "y"));
        LogEditorViewModel.Describe(new GenerationReportDto(1, day, day.AddDays(1), 24, 0, 933, conflicts, 1.23)).Should().Be("24 heures générées, 933 éléments · 2 problèmes à corriger · 5 points à vérifier · 1,2 s");
        LogEditorViewModel.Describe(new GenerationReportDto(1, day, day.AddHours(1), 1, 0, 14, Array.Empty<ScheduleConflictDto>(), 0.2)).Should().Be("1 heure générée, 14 éléments · rien à corriger · 0,2 s");
        LogEditorViewModel.Describe(new GenerationReportDto(1, day, day.AddHours(3), 2, 1, 30, conflicts.Take(1).ToList(), 0.5)).Should().Be("2 heures générées, 30 éléments · 1 problème à corriger · 1 heure ignorée · 0,5 s");
    }
}

public sealed class LogEditorListsAndNavigationTests
{
    private static readonly DateTime Now = FakeProgrammingStore.Day.AddHours(10).AddMinutes(30);

    private static async Task<(LogEditorViewModel Vm, FakeProgrammingStore Store, StubDialogService Dialogs)> Build()
    {
        var store = new FakeProgrammingStore();
        var day = FakeProgrammingStore.Day;
        store.Hours[(0, day.AddHours(10))] = FakeLogStore.Hour(day.AddHours(10), 0, FakeLogStore.Entry(1, day.AddHours(10), 0, "A", "a"), FakeLogStore.Entry(2, day.AddHours(10), 1, "B", "b"));
        store.Hours[(7, day.AddHours(10))] = FakeLogStore.Hour(day.AddHours(10), 0, FakeLogStore.Entry(3, day.AddHours(10), 0, "", "Spot")) with { LogListId = 7 };
        var dialogs = new StubDialogService();
        var vm = new LogEditorViewModel(store, dialogs, 1, "RADIO1", TimeZoneInfo.Utc, () => Now);
        await vm.LoadAsync();
        return (vm, store, dialogs);
    }

    [Fact]
    public async Task Lists_load_once_and_switching_list_shows_its_own_hours()
    {
        var (vm, store, _) = await Build();
        vm.Lists.Should().HaveCount(2);
        vm.SelectedList!.IsMain.Should().BeTrue();
        vm.Entries.Should().HaveCount(2);
        vm.HourSummary.Should().Be("2 éléments · total 6:40");
        store.Calls.Count(c => c == "lists").Should().Be(1);

        vm.SelectedList = vm.Lists[1];
        await Task.Delay(50);
        store.Calls.Last(c => c.StartsWith("hours")).Should().Be("hours:7");
        vm.Entries.Should().ContainSingle().Which.Title.Should().Be("Spot");
        vm.HourSummary.Should().Be("1 élément · total 3:20");
        store.Calls.Count(c => c == "lists").Should().Be(1, "les listes ne sont pas rechargees");
    }

    [Fact]
    public async Task Hour_navigation_crosses_days_and_go_to_now_returns_to_the_current_hour()
    {
        var (vm, _, _) = await Build();
        vm.SelectedHour!.HourStartUtc.Hour.Should().Be(10);
        await vm.PreviousHourCommand.ExecuteAsync(null);
        vm.SelectedHour!.HourStartUtc.Hour.Should().Be(9);
        vm.GoToHourCommand.Execute(0);
        await vm.PreviousHourCommand.ExecuteAsync(null);
        vm.Date.Should().Be(new DateOnly(2026, 9, 20));
        vm.SelectedHour!.HourStartUtc.Hour.Should().Be(23);
        await vm.NextHourCommand.ExecuteAsync(null);
        vm.Date.Should().Be(new DateOnly(2026, 9, 21));
        vm.SelectedHour!.HourStartUtc.Hour.Should().Be(0);
        await vm.GoToNowCommand.ExecuteAsync(null);
        vm.SelectedHour!.HourStartUtc.Should().Be(FakeProgrammingStore.Day.AddHours(10));
    }

    [Fact]
    public async Task Export_writes_the_file_and_import_replaces_the_hour_after_confirmation()
    {
        var (vm, store, dialogs) = await Build();
        string path = Path.Combine(Path.GetTempPath(), "radio-export-test.xml");
        dialogs.FileToSave = path;
        await vm.ExportHourCommand.ExecuteAsync("xml");
        File.ReadAllText(path).Should().Contain("<LogHour");
        dialogs.Asked.Should().Contain(a => a.StartsWith("save:log-RADIO1-20260921-10h.xml"));
        store.Calls.Should().Contain("export:10:xml:0");
        vm.Status.Should().Contain("exportée");

        dialogs.FileToPick = path;
        dialogs.Answer = false;
        await vm.ImportHourCommand.ExecuteAsync(null);
        store.Calls.Should().NotContain(c => c.StartsWith("import"));
        dialogs.Answer = true;
        await vm.ImportHourCommand.ExecuteAsync(null);
        store.Calls.Should().ContainSingle(c => c.StartsWith("import:10:0:"));
        vm.Entries.Should().ContainSingle().Which.Title.Should().Be("Orté");
        vm.SelectedHour!.IsGenerated.Should().BeTrue();
        File.Delete(path);

        vm.GoToHourCommand.Execute(11);
        vm.ExportHourCommand.CanExecute("xml").Should().BeFalse("heure non generee");
        vm.ImportHourCommand.CanExecute(null).Should().BeTrue("on peut importer dans une heure vide");
    }

    [Fact]
    public async Task Grid_tab_loads_the_grid_on_first_selection_and_generate_dialog_is_requested_with_the_current_list()
    {
        var (vm, _, _) = await Build();
        vm.GridEditor.AllCells.Should().OnlyContain(c => !c.HasClock, "pas encore charge");
        vm.SelectedTabIndex = 1;
        await Task.Delay(50);
        vm.GridEditor.AllCells.Should().OnlyContain(c => c.HasClock);

        GenerateViewModel? requested = null;
        vm.GenerateRequested += g => requested = g;
        vm.SelectedList = vm.Lists[1];
        await Task.Delay(50);
        vm.OpenGenerateCommand.Execute(null);
        requested.Should().NotBeNull();
        requested!.SelectedList.Code.Should().Be("PUB15");
        requested.FromDate.Should().Be(new DateOnly(2026, 9, 21));
    }
}

/// <summary>Onglet SÉQUENCES : liste, blocs, ordre des categories, creation, duplication, enregistrement.</summary>
public sealed class SequenceEditorTests
{
    private static async Task<(SequenceEditorViewModel Vm, FakeProgrammingStore Store, StubDialogService Dialogs)> Editor()
    {
        var store = new FakeProgrammingStore();
        var dialogs = new StubDialogService();
        var vm = new SequenceEditorViewModel(store, dialogs, 1);
        await vm.LoadAsync();
        return (vm, store, dialogs);
    }

    [Fact]
    public async Task Load_lists_sequences_sorted_music_categories_first_and_shows_the_first_sequence_by_blocks()
    {
        var (vm, _, _) = await Editor();
        vm.Loaded.Should().BeTrue();
        vm.Sequences.Select(t => t.Code).Should().Equal("JOURNEE", "NUIT");
        vm.Categories.Select(c => c.Code).Should().Equal(new[] { "ALBUM", "GOLD", "HIT", "JINGLE" }, "les categories musique d'abord, puis les autres");
        vm.Selected!.Code.Should().Be("JOURNEE");
        vm.Title.Should().Be("Séquence JOURNEE");
        vm.Blocks.Select(b => b.Title).Should().Equal("Bloc 1", "Bloc 2");
        vm.Blocks[0].Summary.Should().Be("HIT › GOLD");
        vm.Blocks[0].Slots[0].Name.Should().Be("Hits");
        vm.Blocks[0].Slots[0].Color.Should().Be("#E8A33D");
        vm.Blocks[1].Summary.Should().Be("GOLD");
        vm.SlotCount.Should().Be(3);
        vm.IsDirty.Should().BeFalse("afficher une sequence ne la modifie pas");
        vm.SaveCommand.CanExecute(null).Should().BeFalse();
    }

    [Fact]
    public async Task Editing_blocks_marks_dirty_and_save_renumbers_positions_block_by_block()
    {
        var (vm, store, _) = await Editor();
        MusicTemplateDto? saved = null;
        vm.Saved += t => saved = t;
        var b1 = vm.Blocks[0];
        b1.CategoryToAdd = vm.Categories.Single(c => c.Code == "JINGLE");
        vm.AddSlotCommand.Execute(b1);
        b1.Summary.Should().Be("HIT › GOLD › JINGLE");
        vm.MoveSlotUpCommand.Execute(b1.Slots[2]);
        b1.Summary.Should().Be("HIT › JINGLE › GOLD");
        vm.MoveSlotUpCommand.Execute(b1.Slots[0]);
        b1.Summary.Should().Be("HIT › JINGLE › GOLD", "deja en tete : rien ne bouge");
        vm.RemoveSlotCommand.Execute(b1.Slots[2]);
        b1.Summary.Should().Be("HIT › JINGLE");
        vm.AddBlockCommand.Execute(null);
        vm.Blocks.Select(b => b.Number).Should().Equal(1, 2, 3);
        vm.Blocks[2].CategoryToAdd = vm.Categories.Single(c => c.Code == "ALBUM");
        vm.AddSlotCommand.Execute(vm.Blocks[2]);
        vm.IsDirty.Should().BeTrue();
        vm.DirtyText.Should().Be("NON ENREGISTRÉE");
        vm.Name = "Journée semaine";

        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeFalse(vm.Status);
        saved.Should().NotBeNull();
        var dto = store.Templates.Single(t => t.Code == "JOURNEE");
        dto.Id.Should().Be(11, "meme sequence, pas une nouvelle");
        dto.Name.Should().Be("Journée semaine");
        dto.Slots.Select(x => (x.Block, x.Position, x.Label)).Should().Equal((1, 0, "HIT"), (1, 1, "JINGLE"), (2, 2, "GOLD"), (3, 3, "ALBUM"));
        dto.Slots.Select(x => x.Source.CategoryId).Should().Equal(1, 3, 2, 4);
        vm.IsDirty.Should().BeFalse();
        vm.Selected!.Name.Should().Be("Journée semaine");
        vm.Status.Should().Contain("3 blocs, 4 catégories");
    }

    [Fact]
    public async Task New_and_duplicate_create_sequences_and_validation_blocks_empty_or_unnamed_ones()
    {
        var (vm, store, dialogs) = await Editor();
        vm.NewCommand.Execute(null);
        vm.IsNew.Should().BeTrue();
        vm.Title.Should().Be("Nouvelle séquence");
        vm.Blocks.Should().ContainSingle(b => b.Number == 1 && b.Slots.Count == 0);
        vm.DuplicateCommand.CanExecute(null).Should().BeFalse("rien a dupliquer");
        vm.Code = "matin"; vm.Name = "Matinale";
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("au moins une catégorie");
        store.Calls.Should().NotContain(c => c.StartsWith("savetemplate"));

        vm.Blocks[0].CategoryToAdd = vm.Categories.Single(c => c.Code == "HIT");
        vm.AddSlotCommand.Execute(vm.Blocks[0]);
        vm.AddBlockCommand.Execute(null); // bloc 2 vide : confirmation, non enregistre
        dialogs.Answer = false;
        await vm.SaveCommand.ExecuteAsync(null);
        store.Calls.Should().NotContain(c => c.StartsWith("savetemplate"));
        dialogs.Answer = true;
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeFalse(vm.Status);
        var matin = store.Templates.Single(t => t.Code == "MATIN");
        matin.Slots.Should().ContainSingle().Which.Block.Should().Be(1);
        vm.Sequences.Select(t => t.Code).Should().Equal(new[] { "JOURNEE", "MATIN", "NUIT" }, "inseree dans l'ordre des codes");
        vm.IsNew.Should().BeFalse();
        vm.Selected!.Code.Should().Be("MATIN");

        // Dupliquer : copie sans identifiants, code a saisir, nom suffixe
        vm.DuplicateCommand.Execute(null);
        vm.IsNew.Should().BeTrue();
        vm.Code.Should().BeEmpty();
        vm.Name.Should().Be("Matinale (copie)");
        vm.Blocks[0].Slots.Should().ContainSingle().Which.Id.Should().Be(0);
        await vm.SaveCommand.ExecuteAsync(null);
        vm.Status.Should().Contain("code");
        vm.HasError.Should().BeTrue();
        vm.Code = "MATIN2";
        await vm.SaveCommand.ExecuteAsync(null);
        store.Templates.Should().Contain(t => t.Code == "MATIN2" && t.Id != matin.Id);

        // Changer de sequence avec des modifications en cours demande confirmation ; Annuler restaure
        vm.Name = "changé";
        dialogs.Answer = false;
        vm.Selected = vm.Sequences.Single(t => t.Code == "NUIT");
        vm.Code.Should().Be("MATIN2", "changement refuse");
        vm.RevertCommand.Execute(null);
        vm.Name.Should().Be("Matinale (copie)");
        vm.IsDirty.Should().BeFalse();
        dialogs.Answer = true;
        vm.Selected = vm.Sequences.Single(t => t.Code == "NUIT");
        vm.Code.Should().Be("NUIT");
        vm.Notes.Should().Be("gold");
    }

    /// <summary>Refonte 2026-10 (audit § 6) : la sequence dit qui l'utilise (horloges et blocs, cases de la grille) et quel bloc n'est joue par personne.</summary>
    [Fact]
    public async Task Usage_names_the_clocks_and_blocks_that_play_the_sequence_and_the_grid_cells()
    {
        var store = new FakeProgrammingStore();
        foreach (int h in new[] { 10, 11, 12 }) store.GridSeq[(0, 1, h, "default")] = 11;
        var vm = new SequenceEditorViewModel(store, new StubDialogService(), 1);
        await vm.LoadAsync();
        vm.Selected!.Code.Should().Be("JOURNEE");
        vm.UsageText.Should().Be("Utilisée par STD (blocs 1 et 2) · 3 cases de la grille");
        vm.IsUnused.Should().BeFalse();
        vm.Blocks.Select(b => b.UsageText).Should().Equal("joué par STD", "joué par STD");
        vm.AddBlockCommand.Execute(null);
        vm.Blocks[2].UsageText.Should().Be("aucune horloge ne joue ce bloc");
        vm.Blocks[2].IsUnused.Should().BeTrue();
        vm.Blocks[2].CountText.Should().Be("aucune catégorie");

        var dialogs = new StubDialogService();
        vm = new SequenceEditorViewModel(store, dialogs, 1);
        await vm.LoadAsync();
        vm.Selected = vm.Sequences.Single(t => t.Code == "NUIT");
        vm.UsageText.Should().StartWith("Utilisée par aucune case de la grille");
        vm.IsUnused.Should().BeTrue();
        vm.Blocks.Should().OnlyContain(b => b.UsageText.Length == 0, "rien a dire par bloc quand la sequence n'est nulle part");
        SequenceEditorViewModel.BlocksText(new[] { 1, 2, 3 }).Should().Be("blocs 1, 2 et 3");
        SequenceEditorViewModel.BlocksText(new[] { 2 }).Should().Be("bloc 2");
    }

    [Fact]
    public async Task Drag_and_drop_moves_a_category_within_its_block_or_to_another_block()
    {
        var (vm, _, dialogs) = await Editor();
        var b1 = vm.Blocks[0];
        var b2 = vm.Blocks[1];
        var hit = b1.Slots[0];
        vm.MoveSlotTo(hit, b1, 2).Should().BeSameAs(hit, "deposee sous la derniere ligne du meme bloc : en fin de bloc");
        b1.Summary.Should().Be("GOLD › HIT");
        vm.MoveSlotTo(b1.Slots[0], b1, 0).Should().BeNull("deja a cette place : rien ne bouge");
        var moved = vm.MoveSlotTo(b1.Slots[1], b2, 0);
        moved!.Block.Should().BeSameAs(b2);
        moved.Label.Should().Be("HIT");
        b1.Summary.Should().Be("GOLD");
        b2.Summary.Should().Be("HIT › GOLD");
        vm.IsDirty.Should().BeTrue();
        vm.SlotCount.Should().Be(3);

        // Supprimer un bloc qui contient des categories : confirmation qui nomme l'action
        dialogs.Answer = false;
        vm.RemoveBlockCommand.Execute(b2);
        vm.Blocks.Should().HaveCount(2);
        dialogs.Confirmations.Last().Should().Match<ConfirmRequest>(c => c.Question == "Supprimer le bloc 2 et ses 2 catégories ?" && c.Verb == "Supprimer le bloc" && c.Severity == ConfirmSeverity.Destructive);
    }

    [Fact]
    public async Task Save_errors_keep_the_edits_and_are_shown()
    {
        var (vm, store, _) = await Editor();
        vm.Name = "X";
        store.FailOnSave = new InvalidOperationException("base injoignable");
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("injoignable");
        vm.IsDirty.Should().BeTrue();
        vm.Name.Should().Be("X");
    }
}

/// <summary>Mediatheque bouchonnee : trois spots de type Pub et un titre, pour la liste des spots de l'onglet CAMPAGNES.</summary>
public sealed class FakeSpotStore : IMediaStore
{
    private static MediaItemDto Item(long id, ItemKind kind, string title, int sec) => new(id, 1, kind, 7, title, "", null, null, sec * 1000, new CuePointsDto(0, sec * 1000, null, null, null, null, null, 0), null, $"/a/{id}.wav", false, DateTime.UtcNow, null, 0, null, null);
    public readonly List<MediaItemDto> Items = new() { Item(501, ItemKind.Ad, "Spot Garage Martin", 20), Item(502, ItemKind.Ad, "Spot Soldes", 15), Item(503, ItemKind.Ad, "Spot Auto-école", 30), Item(1, ItemKind.Music, "Titre", 200) };
    public Task<MediaTreeDto> TreeAsync(CancellationToken ct = default) => throw new NotSupportedException();
    public Task<MediaPageDto> PageAsync(MediaQueryDto query, CancellationToken ct = default)
    {
        var rows = Items.Where(i => query.Kind is null || i.Kind == query.Kind).ToList();
        return Task.FromResult(new MediaPageDto(rows.Count, 0, rows));
    }
    public Task<MediaDetailDto?> DetailAsync(long mediaItemId, CancellationToken ct = default) => throw new NotSupportedException();
    public Task<MediaHistoryDto?> HistoryAsync(long mediaItemId, int take = 50, CancellationToken ct = default) => throw new NotSupportedException();
    public Task<MediaDetailDto> UpdateAsync(long mediaItemId, MediaUpdateRequest request, CancellationToken ct = default) => throw new NotSupportedException();
    public Task<IReadOnlyList<CategoryDto>> CategoriesAsync(CancellationToken ct = default) => Task.FromResult<IReadOnlyList<CategoryDto>>(Array.Empty<CategoryDto>());
}

/// <summary>Onglet CAMPAGNES : liste, grille de passages par ecran, compteurs, creation, enregistrement, rapport.</summary>
public sealed class CampaignEditorTests
{
    private static async Task<(CampaignEditorViewModel Vm, FakeProgrammingStore Store, StubDialogService Dialogs)> Editor()
    {
        var store = new FakeProgrammingStore();
        var dialogs = new StubDialogService();
        var vm = new CampaignEditorViewModel(store, dialogs, 1, new FakeSpotStore(), TimeZoneInfo.Utc);
        await vm.LoadAsync();
        return (vm, store, dialogs);
    }

    /// <summary>Case de l'ecran courant (une colonne par ecran : la grille en contient une par ecran affiche).</summary>
    private static CampaignCellViewModel Cell(CampaignEditorViewModel vm, int day, int hour) => vm.AllCells.Single(c => c.DayOfWeek == day && c.Hour == hour && c.ListId == vm.SelectedList!.Id);

    [Fact]
    public async Task Load_shows_running_campaigns_ad_spots_and_the_bookings_of_the_first_screen()
    {
        var (vm, store, _) = await Editor();
        vm.Loaded.Should().BeTrue();
        vm.Campaigns.Select(c => c.Name).Should().Equal("Garage Martin");
        vm.Spots.Select(s => s.Title).Should().Equal("Spot Auto-école", "Spot Garage Martin", "Spot Soldes");
        vm.Selected!.Name.Should().Be("Garage Martin");
        vm.SelectedSpot!.Id.Should().Be(501);
        vm.SpotText.Should().Be("Spot Garage Martin (0:20)");
        vm.SelectedList!.Code.Should().Be("PUB15", "le premier ecran separe est propose d'abord");
        Cell(vm, 1, 8).Count.Should().Be(1);
        Cell(vm, 1, 9).Count.Should().Be(2);
        Cell(vm, 1, 9).Text.Should().Be("×2");
        Cell(vm, 2, 8).IsBooked.Should().BeTrue();
        Cell(vm, 3, 8).IsBooked.Should().BeFalse();
        vm.WeeklyBookings.Should().Be(4);
        vm.PeriodBookings.Should().Be(8, "deux semaines completes");
        vm.BookingsText.Should().Be("4 passages/semaine · 8 sur la période");
        vm.PeriodDays.Should().Be(14);
        vm.IsDirty.Should().BeFalse();
        vm.FirstBookedHour.Should().Be(8, "la grille s'ouvre sur la premiere reservation");
        vm.SummaryText.Should().Be("Garage Martin SARL · Spot Garage Martin (0:20) · du 05/10 au 18/10/2026 · 4 passages/semaine · 8 sur la période");
        Cell(vm, 1, 9).Tooltip.Should().StartWith("lundi 09h · Écran pub H15 : 2 spots · 0:40 (cette campagne)");

        vm.ShowEnded = true;
        await Task.Delay(50);
        vm.Campaigns.Select(c => c.Name).Should().Equal("Garage Martin", "Soldes (terminée)");
        store.Calls.Should().Contain("campaigns:True");
    }

    /// <summary>Refonte 2026-10 (audit § 7) : chaque case ecrit le remplissage de l'ecran par les autres campagnes de la periode, et deborde en ambre au-dela de la cible.</summary>
    [Fact]
    public async Task Cells_show_the_fill_of_each_screen_by_the_other_campaigns_of_the_period()
    {
        var store = new FakeProgrammingStore();
        store.Lists[1] = store.Lists[1] with { TargetMs = 45_000 };
        store.Campaigns.Add(new AdCampaignDto(23, 1, "Soldes d'octobre", "Galerie", 502, new DateOnly(2026, 10, 10), new DateOnly(2026, 10, 31), 1, true, null,
            new[] { new AdCampaignSlotDto(1, 9, 7) }, "Spot Soldes", 15_000));
        store.Campaigns.Add(new AdCampaignDto(24, 1, "Hiver", "Galerie", 502, new DateOnly(2026, 12, 1), new DateOnly(2026, 12, 31), 1, true, null,
            new[] { new AdCampaignSlotDto(1, 8, 7) }, "Spot Soldes", 15_000));
        var vm = new CampaignEditorViewModel(store, new StubDialogService(), 1, new FakeSpotStore(), TimeZoneInfo.Utc);
        await vm.LoadAsync();
        vm.Selected!.Name.Should().Be("Garage Martin");
        var nine = Cell(vm, 1, 9);
        nine.Others.Should().Be(1, "« Soldes d'octobre » chevauche la periode et reserve le meme ecran");
        nine.OthersText.Should().Be("+1");
        nine.FillMs.Should().Be(2 * 20_000 + 15_000);
        nine.IsOverfull.Should().BeTrue("55 s pour un ecran de 45 s");
        nine.Tooltip.Should().Contain("3 spots · 0:55 sur 0:45 (dont 2 de cette campagne)").And.Contain("dépasse");
        Cell(vm, 1, 8).Others.Should().Be(0, "« Hiver » ne chevauche pas la periode");
    }

    /// <summary>La médiathèque liste aussi les éléments périmés : un spot dont la date de fin est passée ne se réserve plus, un spot à venir si.</summary>
    [Fact]
    public async Task Ended_spots_are_not_offered_for_booking()
    {
        var media = new FakeSpotStore();
        media.Items[1] = media.Items[1] with { EndDate = DateTime.UtcNow.AddDays(-1) };
        media.Items[2] = media.Items[2] with { StartDate = DateTime.UtcNow.AddDays(30) };
        var vm = new CampaignEditorViewModel(new FakeProgrammingStore(), new StubDialogService(), 1, media, TimeZoneInfo.Utc);
        await vm.LoadAsync();
        vm.Spots.Select(s => s.Id).Should().BeEquivalentTo(new long[] { 501, 503 });
    }

    [Fact]
    public async Task Cells_columns_rows_and_screens_edit_the_bookings_and_save_sends_them_all()
    {
        var (vm, store, dialogs) = await Editor();
        vm.ToggleCellCommand.Execute(Cell(vm, 3, 8));
        Cell(vm, 3, 8).Count.Should().Be(1);
        vm.AddPassCommand.Execute(Cell(vm, 3, 8));
        Cell(vm, 3, 8).Count.Should().Be(2);
        vm.ToggleCellCommand.Execute(Cell(vm, 1, 9));
        Cell(vm, 1, 9).IsBooked.Should().BeFalse("un clic libere la case, quel que soit le nombre de passages");
        vm.IsDirty.Should().BeTrue();
        vm.WeeklyBookings.Should().Be(4);

        vm.SelectDayCommand.Execute(6);
        vm.AllCells.Where(c => c.DayOfWeek == 6).Should().OnlyContain(c => c.Count == 1);
        vm.SelectDayCommand.Execute(6);
        vm.AllCells.Where(c => c.DayOfWeek == 6).Should().OnlyContain(c => c.Count == 0, "la colonne pleine se libere");
        vm.SelectHourCommand.Execute(12);
        vm.AllCells.Where(c => c.Hour == 12).Should().OnlyContain(c => c.Count == 1);

        // Un autre ecran a sa propre colonne ; les compteurs additionnent tous les ecrans
        int before = vm.WeeklyBookings;
        vm.Screens.Select(s => s.Code).Should().Equal(new[] { "PUB15" }, "une colonne par ecran ; la liste principale n'y est que si on la choisit ou si la campagne y reserve");
        vm.SelectedList = vm.Lists.Single(l => l.IsMain);
        vm.Screens.Select(s => s.Code).Should().Equal("MAIN", "PUB15");
        vm.ColumnCount.Should().Be(14);
        vm.AllCells.Where(c => c.ListId == LogListDto.MainId).Should().OnlyContain(c => !c.IsBooked);
        vm.AllCells.Where(c => c.ListId == 7).Should().Contain(c => c.IsBooked, "la colonne PUB15 reste affichee a cote");
        vm.ToggleCellCommand.Execute(Cell(vm, 5, 18));
        vm.WeeklyBookings.Should().Be(before + 1);
        vm.ListCoverageText.Should().Be("1 case sur MAIN");
        vm.ClearListCommand.Execute(null);
        vm.WeeklyBookings.Should().Be(before);
        vm.SelectedList = vm.Lists.Single(l => l.Code == "PUB15");
        Cell(vm, 3, 8).Count.Should().Be(2, "la grille de l'ecran PUB15 est conservee");

        vm.Priority = 7;
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeFalse(vm.Status);
        var saved = store.Campaigns.Single(c => c.Id == 21);
        saved.Priority.Should().Be(7);
        saved.Slots.Should().Contain(s => s.DayOfWeek == 3 && s.Hour == 8 && s.LogListId == 7 && s.Count == 2);
        saved.Slots.Should().NotContain(s => s.DayOfWeek == 1 && s.Hour == 9);
        saved.Slots.Count(s => s.Hour == 12).Should().Be(7);
        saved.Slots.Should().OnlyContain(s => s.LogListId == 7);
        vm.IsDirty.Should().BeFalse();
        vm.Status.Should().Contain("enregistrée");
        dialogs.Asked.Should().BeEmpty("aucune confirmation quand il y a des passages");
    }

    [Fact]
    public async Task New_duplicate_validation_report_and_delete()
    {
        var (vm, store, dialogs) = await Editor();
        vm.NewCommand.Execute(null);
        vm.IsNew.Should().BeTrue();
        vm.Title.Should().Be("Nouvelle campagne");
        vm.AllCells.Should().OnlyContain(c => !c.IsBooked);
        vm.SelectedSpot.Should().BeNull();
        vm.ReportCommand.CanExecute(null).Should().BeFalse("pas de rapport pour une campagne non enregistree");

        vm.Name = "Auto-école";
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("spot");
        vm.SelectedSpot = vm.Spots.Single(s => s.Title == "Spot Auto-école");
        vm.EndDate = vm.StartDate.AddDays(-1);
        await vm.SaveCommand.ExecuteAsync(null);
        vm.Status.Should().Contain("précède");
        vm.EndDate = vm.StartDate.AddDays(6);
        dialogs.Answer = false;
        await vm.SaveCommand.ExecuteAsync(null);
        store.Calls.Should().NotContain(c => c.StartsWith("savecampaign:0"));
        dialogs.Asked.Should().Contain("Enregistrer une campagne sans passage ?");
        vm.ToggleCellCommand.Execute(Cell(vm, 1, 7));
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeFalse(vm.Status);
        vm.IsNew.Should().BeFalse();
        vm.Selected!.Name.Should().Be("Auto-école");
        // Les deux campagnes sont listees ; leur ordre depend du jour (la nouvelle part aujourd'hui, la campagne fixe est datee d'octobre 2026).
        vm.Campaigns.Select(c => c.Name).Should().BeEquivalentTo("Auto-école", "Garage Martin");
        vm.PeriodBookings.Should().Be(1);

        // Erreur serveur : les modifications restent
        vm.SelectedSpot = null;
        vm.Spots.Add(new SpotChoice(999, "Fantôme", 1000));
        vm.SelectedSpot = vm.Spots.Last();
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("introuvable");
        vm.IsDirty.Should().BeTrue();
        vm.RevertCommand.Execute(null);
        vm.SelectedSpot!.Id.Should().Be(503);

        // Dupliquer
        vm.DuplicateCommand.Execute(null);
        vm.IsNew.Should().BeTrue();
        vm.Name.Should().Be("Auto-école (copie)");
        Cell(vm, 1, 7).IsBooked.Should().BeTrue();
        vm.RevertCommand.CanExecute(null).Should().BeFalse("une copie non touchee n'a rien a annuler");
        vm.NewCommand.Execute(null);

        // Rapport sur la campagne Garage Martin (periode de la campagne, en UTC dans ce test)
        dialogs.Answer = true;
        vm.Selected = vm.Campaigns.Single(c => c.Name == "Garage Martin");
        await vm.ReportCommand.ExecuteAsync(null);
        store.Calls.Should().Contain("report:21:2026-10-05 00:2026-10-19 00");
        vm.ReportText.Should().Be("8 passages réservés · 3 diffusés du 05/10/2026 au 18/10/2026 (37 %)");
        vm.ReportLines.Should().HaveCount(3);
        vm.ReportLines[0].Should().Contain("coupé");

        // Supprimer : confirmation puis retrait de la liste
        dialogs.Answer = false;
        await vm.DeleteCommand.ExecuteAsync(null);
        vm.Campaigns.Should().HaveCount(2);
        dialogs.Answer = true;
        await vm.DeleteCommand.ExecuteAsync(null);
        store.Calls.Should().Contain("rmcampaign:21");
        vm.Campaigns.Select(c => c.Name).Should().Equal("Auto-école");
        vm.Selected!.Name.Should().Be("Auto-école");
    }
}

/// <summary>Onglet RÈGLES : regles de la station, penalites, surcharges par categorie, validation, enregistrement.</summary>
public sealed class RulesEditorTests
{
    private static async Task<(RulesEditorViewModel Vm, FakeProgrammingStore Store, StubDialogService Dialogs)> Editor()
    {
        var store = new FakeProgrammingStore();
        var dialogs = new StubDialogService();
        var vm = new RulesEditorViewModel(store, dialogs, 1);
        await vm.LoadAsync();
        return (vm, store, dialogs);
    }

    [Fact]
    public async Task Load_shows_station_rules_penalty_defaults_and_category_overrides()
    {
        var (vm, _, _) = await Editor();
        vm.Loaded.Should().BeTrue();
        (vm.ArtistSeparationMin, vm.TitleSeparationMin, vm.TrackSeparationMin, vm.AlbumSeparationMin).Should().Be((60, 180, 180, 30));
        (vm.MaxPenalty, vm.TrackPenalty, vm.TitlePenalty, vm.ArtistPenalty, vm.AlbumPenalty, vm.EnergyPenalty).Should().Be((0, 100, 80, 50, 20, 10));
        vm.BudgetText.Should().StartWith("Règles dures");
        vm.Categories.Select(c => c.Code).Should().Equal(new[] { "ALBUM", "GOLD", "HIT", "JINGLE" }, "musique d'abord");
        var jingle = vm.Categories.Single(c => c.Code == "JINGLE");
        jingle.HasOverride.Should().BeTrue();
        (jingle.Title, jingle.Artist, jingle.Track, jingle.Album, jingle.MaxPerHour, jingle.MaxPenalty).Should().Be(("0", "0", "0", "", "", ""));
        jingle.KindLabel.Should().Be("jingle");
        vm.Categories.Single(c => c.Code == "HIT").HasOverride.Should().BeFalse();
        vm.OverrideText.Should().Be("1 catégorie avec surcharge");
        vm.IsDirty.Should().BeFalse();
        vm.SaveCommand.CanExecute(null).Should().BeFalse();
    }

    [Fact]
    public async Task Edits_are_validated_and_saved_station_rules_then_dirty_overrides_only()
    {
        var (vm, store, _) = await Editor();
        vm.MaxPenalty = 25;
        vm.BudgetText.Should().StartWith("Écart accepté 25");
        vm.TrackSeparationMin = 300;
        vm.IsDirty.Should().BeTrue();
        var gold = vm.Categories.Single(c => c.Code == "GOLD");
        gold.Track = "300";
        gold.IsDirty.Should().BeTrue();
        vm.OverrideText.Should().Be("2 catégories avec surcharge");
        var hit = vm.Categories.Single(c => c.Code == "HIT");
        hit.MaxPerHour = "abc";
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("HIT").And.Contain("max/heure");
        hit.Error.Should().Contain("entier positif");
        store.Calls.Should().NotContain("saverules", "rien n'est ecrit tant qu'une ligne est en erreur");
        hit.MaxPerHour = "";
        hit.Error.Should().BeEmpty("corriger le champ efface le message");

        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeFalse(vm.Status);
        store.Rules.MaxPenalty.Should().Be(25);
        store.Rules.TrackSeparationMin.Should().Be(300);
        store.Rules.ArtistPenalty.Should().Be(50, "les autres valeurs sont conservees");
        store.CategoryRules[2].Should().Be(new CategoryRuleDto(2, null, null, null, 300, null, null));
        store.Calls.Should().Contain("savecatrule:2:300").And.NotContain(c => c.StartsWith("savecatrule:3"), "la surcharge des jingles n'a pas bouge");
        store.Calls.Count(c => c == "savecatrule:1:empty").Should().Be(1, "la ligne HIT a ete touchee puis videe : ecrite comme vide, donc retiree");
        vm.IsDirty.Should().BeFalse();
        gold.IsDirty.Should().BeFalse();

        // Vider une surcharge la retire
        var jingle = vm.Categories.Single(c => c.Code == "JINGLE");
        jingle.Title = ""; jingle.Artist = ""; jingle.Track = "";
        jingle.HasOverride.Should().BeFalse();
        await vm.SaveCommand.ExecuteAsync(null);
        store.CategoryRules.Should().NotContainKey(3);
        store.Calls.Should().Contain("savecatrule:3:empty");
        vm.OverrideText.Should().Be("1 catégorie avec surcharge");

        // Fenetre de tirage hors bornes : refusee avant tout appel
        vm.RandomWindowPercent = 0;
        int before = store.Calls.Count;
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("fenêtre");
        store.Calls.Should().HaveCount(before);
    }

    /// <summary>Refonte 2026-10 (audit § 8) : prereglages Strict · Équilibré · Souple ; ils ne touchent pas aux separations.</summary>
    [Fact]
    public async Task Presets_set_the_accepted_gap_and_default_costs_and_revert_asks_with_a_verb()
    {
        var (vm, store, dialogs) = await Editor();
        vm.Preset.Should().Be(RulesPreset.Strict, "budget 0 et couts par defaut");
        vm.IsStrict.Should().BeTrue();
        vm.PresetText.Should().Be("Réglage actuel : Strict.");
        vm.ApplyPresetCommand.Execute("Balanced");
        (vm.MaxPenalty, vm.TrackPenalty, vm.TitlePenalty, vm.ArtistPenalty, vm.AlbumPenalty, vm.EnergyPenalty).Should().Be((40, 100, 80, 50, 20, 10));
        vm.IsBalanced.Should().BeTrue();
        vm.ArtistSeparationMin.Should().Be(60, "un prereglage d'assouplissement ne change pas les separations");
        vm.BudgetText.Should().Contain("Écart accepté 40").And.NotContain("Hits").And.NotContain("mAirList");
        vm.IsDirty.Should().BeTrue();
        vm.TitlePenalty = 70;
        vm.Preset.Should().Be(RulesPreset.Custom);
        vm.PresetText.Should().Contain("personnalisé");
        vm.ApplyPresetCommand.Execute("Flexible");
        (vm.MaxPenalty, vm.TitlePenalty).Should().Be((100, 80));
        vm.ArtistSeparationMin = 120;
        vm.Categories.Single(c => c.Code == "HIT").InheritedArtist.Should().Be("120", "le champ vide montre la valeur de la station");
        vm.Categories.Single(c => c.Code == "HIT").InheritedMaxPerHour.Should().Be("—", "pas de plafond a la station");

        dialogs.Answer = false;
        await vm.RevertCommand.ExecuteAsync(null);
        vm.ArtistSeparationMin.Should().Be(120, "annulation refusee");
        dialogs.Confirmations.Last().Should().Be(new ConfirmRequest("Abandonner les modifications des règles ?", "Les règles enregistrées sont rechargées.", "Abandonner les modifications", ConfirmSeverity.Destructive, "Continuer l'édition"));
        dialogs.Answer = true;
        await vm.RevertCommand.ExecuteAsync(null);
        vm.ArtistSeparationMin.Should().Be(60);
        vm.IsDirty.Should().BeFalse();

        vm.ArtistSeparationMin = 90;
        store.FailOnSave = new InvalidOperationException("base injoignable");
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("injoignable");
        vm.IsDirty.Should().BeTrue();
        vm.ArtistSeparationMin.Should().Be(90, "les modifications restent");
    }
}
