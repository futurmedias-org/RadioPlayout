using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Programmation › LOG, liste principale : une heure qui integre un ecran compte aussi les conflits de l'heure de cet ecran (relecture de)
/// . Le serveur ecrit dans l'heure de l'ecran le refus d'une condition posee dans l'horloge d'un ecran
/// (<see cref="ClockConditions.MainListOnly"/>) ; sans cela, l'heure principale qui joue l'ecran se disait « rien à corriger ».
/// </summary>
public sealed class LogScreenConflictTests
{
    private static readonly DateTime Day = new(2026, 11, 12, 0, 0, 0, DateTimeKind.Utc);
    private static readonly DateTime Ten = Day.AddHours(10), Eleven = Day.AddHours(11);
    private static readonly LogListDto Screen = new(1, 1, "PUB15", "Écran pub H15", 15, 1, 90_000);
    private static readonly CuePointsDto Cues = new(0, 30_000, null, null, 29_000, null, 0, 0);

    private static LogEntryDto Line(long id, DateTime hour, int position, int? screen = null)
        => new(id, hour, position, 100 + id, screen is null ? ItemKind.Music : ItemKind.Ad, $"Titre {id}", "Artiste", $"f{id}.mp3", 30_000, Cues, 0, null,
            hour.AddSeconds(30 * position), 30_000, null, null, 0, screen, screen is null ? null : Screen.Name);

    private static LogHourDto Hour(DateTime start, IReadOnlyList<LogEntryDto> entries, IReadOnlyList<ScheduleConflictDto>? conflicts = null, int list = 0)
        => new(1, start, 1, "STD", start.AddDays(-1), 3_600_000, 0, 0, entries, conflicts ?? Array.Empty<ScheduleConflictDto>(), list);

    private sealed class Store : ILogStore
    {
        public List<LogHourDto> Main { get; } = new();
        public List<LogHourDto> Screens { get; } = new();
        public int ScreenReads;
        public bool ScreenFails;
        /// <summary>Le faux serveur rend ses heures quelle que soit la liste demandee (route qui ignore le parametre).</summary>
        public bool AnswerAnyList;
        public Task<IReadOnlyList<LogListDto>> GetListsAsync(int stationId, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<LogListDto>>(new[] { LogListDto.Main(1), Screen });
        public Task<IReadOnlyList<LogHourDto>> GetHoursAsync(int stationId, DateTime fromUtc, DateTime toUtc, CancellationToken ct = default) => GetHoursAsync(stationId, fromUtc, toUtc, 0, ct);
        public Task<IReadOnlyList<LogHourDto>> GetHoursAsync(int stationId, DateTime fromUtc, DateTime toUtc, int logListId, CancellationToken ct = default)
        {
            if (logListId == 0) return Task.FromResult<IReadOnlyList<LogHourDto>>(Main.Where(h => h.HourStartUtc >= fromUtc && h.HourStartUtc < toUtc).ToList());
            ScreenReads++;
            if (ScreenFails) return Task.FromException<IReadOnlyList<LogHourDto>>(new HttpRequestException("coupure"));
            return Task.FromResult<IReadOnlyList<LogHourDto>>(Screens.Where(h => (AnswerAnyList || h.LogListId == logListId) && h.HourStartUtc >= fromUtc && h.HourStartUtc < toUtc).ToList());
        }
        public Task<LogHourDto> ReplaceEntryAsync(int stationId, long entryId, CancellationToken ct = default) => throw new NotImplementedException();
        public Task<LogHourDto> RemoveEntryAsync(int stationId, long entryId, CancellationToken ct = default)
            => Task.FromResult(Main[0] with { Entries = Main[0].Entries.Where(e => e.Id != entryId).ToList() });
        public Task<LogHourDto> MoveEntryAsync(int stationId, long entryId, int newPosition, CancellationToken ct = default) => throw new NotImplementedException();
        public Task<GenerationReportDto> GenerateAsync(int stationId, DateTime fromUtc, DateTime toUtc, bool overwrite, CancellationToken ct = default) => throw new NotImplementedException();
        public Task<GenerationReportDto> RegenerateHourAsync(int stationId, DateTime hourStartUtc, CancellationToken ct = default) => throw new NotImplementedException();
        public Task<LogHourDto> InsertEntryAsync(int stationId, DateTime hourStartUtc, int position, long mediaItemId, CancellationToken ct = default) => throw new NotImplementedException();
    }

    private static Store Day1()
    {
        var store = new Store();
        // 10:00 integre l'ecran PUB15 (deux copies) ; 11:00 ne l'integre pas (l'ecran y passe par son evenement).
        store.Main.Add(Hour(Ten, new[] { Line(1, Ten, 0), Line(2, Ten, 1, screen: 1), Line(3, Ten, 2, screen: 1), Line(4, Ten, 3) }));
        store.Main.Add(Hour(Eleven, new[] { Line(5, Eleven, 0) }));
        var refused = new ScheduleConflictDto(ScheduleConflictKind.ItemUnavailable, ConflictSeverity.Error, Ten, 1, $"{ClockConditions.MainListOnly} Rien n'a été programmé pour ce créneau.");
        var info = new ScheduleConflictDto(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info, Ten, null, "Heure modifiée à la main.");
        store.Screens.Add(Hour(Ten, new[] { Line(20, Ten, 0) }, new[] { refused, info }, list: 1));
        store.Screens.Add(Hour(Eleven, Array.Empty<LogEntryDto>(), new[] { refused with { HourStartUtc = Eleven } }, list: 1));
        return store;
    }

    private static async Task<LogEditorViewModel> Open(Store store)
    {
        var vm = new LogEditorViewModel(store, new StubDialogService(), 1, tz: TimeZoneInfo.Utc, utcNow: () => Day.AddHours(8)) { Date = DateOnly.FromDateTime(Day) };
        await vm.LoadAsync(Ten);
        return vm;
    }

    [Fact]
    public async Task A_main_hour_counts_the_conflicts_of_the_screen_it_integrates()
    {
        var store = Day1();
        var vm = await Open(store);
        var ten = vm.Hours.Single(h => h.HourStartUtc == Ten);
        (ten.Errors, ten.Warnings, ten.BadgeText).Should().Be((1, 0, "1 à corriger"));
        vm.SelectedHour.Should().BeSameAs(ten);
        var row = vm.Conflicts.Should().ContainSingle().Which;
        row.Message.Should().Be($"Écran « Écran pub H15 » : {ClockConditions.MainListOnly} Rien n'a été programmé pour ce créneau.");
        row.PositionText.Should().BeEmpty("la position est celle de l'heure de l'écran, pas de cette heure");
        vm.Hours.Single(h => h.HourStartUtc == Eleven).Errors.Should().Be(0, "11:00 n'intègre pas l'écran : son conflit reste dans la liste de l'écran");
        vm.DaySummary.Should().EndWith("1 à corriger");
        store.ScreenReads.Should().Be(1, "une lecture par écran présent dans la journée");
    }

    [Fact]
    public async Task An_operation_on_the_hour_keeps_them_while_the_screen_is_still_there()
    {
        var store = Day1();
        var vm = await Open(store);
        vm.SelectedEntry = vm.Entries.First(e => e.Id == 1);
        await vm.RemoveSelectedCommand.ExecuteAsync(null);
        vm.Hours.Single(h => h.HourStartUtc == Ten).Errors.Should().Be(1, "l'écran est toujours dans l'heure");
        vm.Conflicts.Should().ContainSingle();
    }

    [Fact]
    public async Task Without_an_answer_for_the_screen_the_main_hour_says_it_could_not_read_it()
    {
        var store = Day1();
        store.ScreenFails = true;
        var vm = await Open(store);
        vm.HasError.Should().BeFalse(vm.Status);
        var ten = vm.Hours.Single(h => h.HourStartUtc == Ten);
        ten.Count.Should().Be(4, "l'heure se lit quand même");
        (ten.Errors, ten.Warnings, ten.BadgeText).Should().Be((0, 1, "1 à vérifier"), "jamais « rien à corriger » en silence");
        var row = vm.Conflicts.Should().ContainSingle().Which;
        row.Label.Should().Be("Écran non lu");
        row.Message.Should().Be("Écran « Écran pub H15 » : ses conflits n'ont pas pu être lus ; cette heure peut avoir des problèmes que le poste ne voit pas.");
        vm.Hours.Single(h => h.HourStartUtc == Eleven).Warnings.Should().Be(0, "11:00 n'intègre pas l'écran");
    }

    [Fact]
    public async Task Hours_answered_for_another_list_are_not_taken_for_the_screen()
    {
        // Un serveur qui ignore la liste demandee et rend les heures principales : ce ne sont pas celles de l'ecran.
        var store = Day1();
        store.Screens.Clear();
        store.Screens.Add(Hour(Ten, new[] { Line(30, Ten, 0) }, new[] { new ScheduleConflictDto(ScheduleConflictKind.HourOverrun, ConflictSeverity.Warning, Ten, null, "Heure trop longue") }, list: 0));
        store.AnswerAnyList = true;
        var vm = await Open(store);
        var ten = vm.Hours.Single(h => h.HourStartUtc == Ten);
        (ten.Errors, ten.Warnings).Should().Be((0, 1));
        vm.Conflicts.Single().Label.Should().Be("Écran non lu");
    }

    [Fact]
    public async Task Every_screen_of_the_day_is_read_once()
    {
        var store = Day1();
        var second = new LogListDto(2, 1, "PUB45", "Écran pub H45", 45, 2, 90_000);
        store.Main[1] = Hour(Eleven, new[] { Line(5, Eleven, 0), Line(6, Eleven, 1, screen: 2) with { ScreenName = second.Name } });
        store.Screens.Add(Hour(Eleven, new[] { Line(40, Eleven, 0) }, new[] { new ScheduleConflictDto(ScheduleConflictKind.ScreenFull, ConflictSeverity.Warning, Eleven, 0, "Écran plein") }, list: 2));
        var vm = await Open(store);
        store.ScreenReads.Should().Be(2);
        var eleven = vm.Hours.Single(h => h.HourStartUtc == Eleven);
        (eleven.Errors, eleven.Warnings).Should().Be((0, 1), "11:00 intègre PUB45, pas PUB15 : seul le conflit de PUB45 compte");
        eleven.Conflicts.Single().Message.Should().Be("Écran « Écran pub H45 » : Écran plein");
    }
}
