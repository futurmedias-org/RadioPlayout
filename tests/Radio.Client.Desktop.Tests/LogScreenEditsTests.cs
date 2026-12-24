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
/// Programmation › LOG, ecrans pub dans l'heure (contrat 1.34) : l'en-tete d'un ecran se choisit (Suppr le retire de l'heure,
/// Ctrl+↑ / ↓ le deplace) ; une ligne d'ecran se retire de l'ecran (dernier spot : l'ecran entier propose d'abord) ; une ligne ordinaire saute un
/// ecran entier (« Monter » la ligne qui suit un ecran le passe enfin, aussi face a un serveur 1.30) ; un depot sur un ecran le prend comme un bloc ;
/// un geste refuse ou grise dit pourquoi ; sans reponse, « peut-être » et l'heure relue. Magasin de l'API devant un faux serveur.
/// </summary>
public sealed class LogScreenEditsTests
{
    private static readonly DateTime Day = new(2026, 11, 17, 0, 0, 0, DateTimeKind.Utc);
    private static readonly DateTime Ten = Day.AddHours(10), Eleven = Day.AddHours(11);
    private const int Pub15 = 1, Pub45 = 2;
    private static readonly CuePointsDto Cues = new(0, 30_000, null, null, 29_000, null, 0, 0);

    private static LogEntryDto Line(long id, int position, ItemKind kind, string title, int? screen = null, int timing = 0, DateTime? at = null, string? source = null, DateTime? hour = null)
        => new(id, hour ?? Ten, position, 100 + id, kind, title, "Artiste", $"f{id}.mp3", 30_000, Cues, timing, at, (hour ?? Ten).AddSeconds(30 * position), 30_000, source, null, 0,
            screen, screen switch { Pub15 => "Écran pub H15", Pub45 => "Écran pub H45", _ => null });

    /// <summary>
    /// 10:00 : A, B, [H15 : ouverture, Garage (campagne), Festival, fermeture ; heure fixe 10:15], C, [H45 : ouverture, Soldes ; fermeture], D.
    /// 11:00 : une ligne.
    /// </summary>
    private static LogHourDto TenHour() => new(1, Ten, 1, "STD", Day, 3_600_000, 0, 0, new[]
    {
        Line(1, 0, ItemKind.Music, "A"), Line(2, 1, ItemKind.Music, "B"),
        Line(3, 2, ItemKind.Jingle, "Ouverture", Pub15, 1, Ten.AddMinutes(15)), Line(4, 3, ItemKind.Ad, "Garage", Pub15, source: "PUB · Garage"),
        Line(5, 4, ItemKind.Ad, "Festival", Pub15), Line(6, 5, ItemKind.Jingle, "Fermeture", Pub15),
        Line(7, 6, ItemKind.Music, "C"),
        Line(8, 7, ItemKind.Jingle, "Ouverture", Pub45), Line(9, 8, ItemKind.Ad, "Soldes", Pub45), Line(10, 9, ItemKind.Jingle, "Fermeture", Pub45),
        Line(11, 10, ItemKind.Music, "D"),
    }, Array.Empty<ScheduleConflictDto>(), Version: 4);

    /// <summary>Faux serveur : memes regles que radio-server (ScreenBlocks), chaque appel note.</summary>
    private sealed class Store : ILogStore
    {
        public readonly Dictionary<DateTime, LogHourDto> Hours = new() { [Ten] = TenHour(), [Eleven] = new(1, Eleven, 1, "STD", Day, 3_600_000, 0, 0, new[] { Line(50, 0, ItemKind.Music, "E", hour: Eleven) }, Array.Empty<ScheduleConflictDto>()) };
        public readonly List<string> Calls = new();
        public bool FreeHours = true, ScreenEdits = true;
        public Exception? Fail;
        public int Reads;
        public bool SupportsFreeHours => FreeHours;
        public bool SupportsScreenEditsInHour => ScreenEdits;

        public Task<IReadOnlyList<LogHourDto>> GetHoursAsync(int stationId, DateTime fromUtc, DateTime toUtc, CancellationToken ct = default)
        {
            Reads++;
            return Task.FromResult<IReadOnlyList<LogHourDto>>(Hours.Values.Where(h => h.HourStartUtc >= fromUtc && h.HourStartUtc < toUtc).ToList());
        }

        private LogHourDto Put(LogHourDto h, List<LogEntryDto> lines)
        {
            var stored = h with { Entries = lines.Select((e, i) => e with { Position = i }).ToList(), Version = h.Version + 1 };
            Hours[h.HourStartUtc] = stored;
            return stored;
        }

        public Task<LogHourDto> MoveEntryAsync(int stationId, long entryId, int newPosition, CancellationToken ct = default)
        {
            Calls.Add($"move:{entryId}:{newPosition}");
            var h = Hours[Ten];
            var lines = h.Entries.ToList();
            int at = lines.FindIndex(e => e.Id == entryId);
            var e = lines[at];
            lines.RemoveAt(at);
            lines.Insert(Math.Clamp(newPosition, 0, lines.Count), e); // serveur 1.30 : la position telle quelle (le poste l'envoie deja au bord de l'ecran)
            return Task.FromResult(Put(h, lines));
        }

        public Task<LogHourDto> RemoveScreenFromHourAsync(int stationId, DateTime hourStartUtc, int listId, CancellationToken ct = default)
        {
            Calls.Add($"screen:{listId}");
            if (Fail is { } f) return Task.FromException<LogHourDto>(f);
            var h = Hours[hourStartUtc];
            return Task.FromResult(Put(h, h.Entries.Where(e => e.ScreenListId != listId).ToList()));
        }

        public Task<LogHourDto> RemoveScreenLineFromHourAsync(int stationId, DateTime hourStartUtc, int listId, long entryId, CancellationToken ct = default)
        {
            Calls.Add($"line:{listId}:{entryId}");
            if (Fail is { } f) return Task.FromException<LogHourDto>(f);
            var h = Hours[hourStartUtc];
            // Copies recreees : nouveaux identifiants pour les lignes de l'ecran.
            var lines = h.Entries.Where(e => e.Id != entryId).Select(e => e.ScreenListId == listId ? e with { Id = e.Id + 1000 } : e).ToList();
            return Task.FromResult(Put(h, lines));
        }

        public int Cut;
        public int Previews;
        public Task<ScreenMovePreviewDto> PreviewScreenMoveAsync(int stationId, DateTime hourStartUtc, int listId, int position, CancellationToken ct = default)
        {
            Previews++;
            return Task.FromResult(new ScreenMovePreviewDto(position, Ten.AddMinutes(15), "Artiste — C", Cut > 0 ? "Artiste — B" : null, Cut));
        }

        public Task<LogHourDto> MoveScreenInHourAsync(int stationId, DateTime hourStartUtc, int listId, int position, int? expectedVersion, ScreenMoveTiming timing = ScreenMoveTiming.Ask, CancellationToken ct = default)
        {
            Calls.Add($"movescreen:{listId}:{position}:v{expectedVersion}" + (timing == ScreenMoveTiming.Ask ? "" : ":" + timing));
            if (Fail is { } f) return Task.FromException<LogHourDto>(f);
            var h = Hours[hourStartUtc];
            var lines = h.Entries.ToList();
            var at = ScreenBlocks.Lines(lines, listId, e => e.ScreenListId);
            int start = at[0];
            var block = lines.GetRange(start, at.Count);
            lines.RemoveRange(start, at.Count);
            int dest = ScreenBlocks.Snap(lines, position, e => e.ScreenListId, position <= start);
            if (block[0].Timing != 0 && start < lines.Count && lines[start].Timing == 0)
            {
                lines[start] = lines[start] with { Timing = timing == ScreenMoveTiming.MakeSoft ? 2 : block[0].Timing, FixedTimeUtc = block[0].FixedTimeUtc };
                block[0] = block[0] with { Timing = 0, FixedTimeUtc = null };
            }
            lines.InsertRange(dest, block);
            return Task.FromResult(Put(h, lines));
        }

        public Task<LogHourDto> ReplaceEntryAsync(int stationId, long entryId, CancellationToken ct = default) => throw new NotImplementedException();
        public Task<LogHourDto> RemoveEntryAsync(int stationId, long entryId, CancellationToken ct = default) => throw new NotImplementedException();
        public Task<GenerationReportDto> GenerateAsync(int stationId, DateTime fromUtc, DateTime toUtc, bool overwrite, CancellationToken ct = default) => throw new NotImplementedException();
        public Task<GenerationReportDto> RegenerateHourAsync(int stationId, DateTime hourStartUtc, CancellationToken ct = default) => throw new NotImplementedException();
        public Task<LogHourDto> InsertEntryAsync(int stationId, DateTime hourStartUtc, int position, long mediaItemId, CancellationToken ct = default) => throw new NotImplementedException();
    }

    /// <summary>Reponses donnees une a une aux confirmations (la derniere se repete), chaque demande notee.</summary>
    private sealed class Answers : IDialogService
    {
        private readonly Queue<bool> _answers;
        public Answers(params bool[] answers) => _answers = new Queue<bool>(answers.Length == 0 ? new[] { true } : answers);
        public List<ConfirmRequest> Asked { get; } = new();
        public bool Confirm(string title, string message) => Next();
        public bool Confirm(string question, string detail, string verb, ConfirmSeverity severity, string safeChoice = ConfirmRequest.DefaultSafeChoice)
        {
            Asked.Add(new ConfirmRequest(question, detail, verb, severity, safeChoice));
            return Next();
        }
        private bool Next() => _answers.Count > 1 ? _answers.Dequeue() : _answers.Peek();
        public void Info(string title, string message) { }
        public string? PickFile(string filter, string? initialDirectory = null) => null;
    }

    private static async Task<LogEditorViewModel> Open(Store store, IDialogService? dialogs = null)
    {
        var vm = new LogEditorViewModel(store, dialogs ?? new Answers(true), 1, tz: TimeZoneInfo.Utc, utcNow: () => Day.AddHours(8)) { Date = DateOnly.FromDateTime(Day) };
        await vm.LoadAsync(Ten);
        vm.SelectedHour!.HourStartUtc.Should().Be(Ten);
        return vm;
    }

    private static LogEntryViewModel L(LogEditorViewModel vm, string title, int? screen = null) => vm.Entries.First(e => e.Title == title && (screen is null || e.Dto.ScreenListId == screen));
    private static IEnumerable<string> Titles(LogEditorViewModel vm) => vm.Entries.Select(e => e.Title + (e.Dto.ScreenListId is { } s ? s == Pub15 ? "/15" : "/45" : ""));

    // ================================================================== en-tete d'ecran : Suppr retire l'ecran de l'heure

    [Fact]
    public async Task The_header_of_a_screen_is_a_selection_of_its_own_and_delete_removes_the_screen_from_the_hour()
    {
        var store = new Store();
        var dialogs = new Answers(true);
        var vm = await Open(store, dialogs);
        var page = new LogPageViewModel(vm, null);
        page.Rebuild();
        var header = page.Rows.OfType<LogScreenRow>().First(r => r.First.Dto.ScreenListId == Pub15);
        page.SelectedRow = header;
        page.SelectedRow.Should().BeSameAs(header, "l'en-tete reste choisi : il n'est plus renvoye a sa premiere ligne");
        vm.SelectedScreen.Should().BeSameAs(header.First);
        page.Rows.OfType<LogLineRow>().Should().NotContain(r => r.IsSelected, "aucune ligne n'est cochee");
        vm.RemoveLabel.Should().Be("Retirer l'écran de cette heure…");
        vm.MoveUpLabel.Should().Be("Monter l'écran");
        vm.SelectedScreenHint.Should().StartWith("Écran « Écran pub H15 » : Suppr le retire de cette heure");
        header.RemoveHint.Should().StartWith("Retirer l'écran de cette heure (Suppr sur l'en-tête)");

        vm.RemoveSelectedCommand.CanExecute(null).Should().BeTrue();
        await vm.RemoveSelectedCommand.ExecuteAsync(null);
        dialogs.Asked.Should().ContainSingle().Which.Question.Should().Be("Retirer l'écran « Écran pub H15 » de l'heure 10:00 ?");
        store.Calls.Should().Equal("screen:1");
        vm.Entries.Should().NotContain(e => e.Dto.ScreenListId == Pub15);
        vm.Status.Should().Be("Écran « Écran pub H15 » retiré de l'heure 10:00");

        // Choisir une ligne ordinaire : plus d'en-tete choisi.
        page.SelectedRow = page.Rows.OfType<LogLineRow>().First(r => r.Entry.Title == "A");
        vm.SelectedScreen.Should().BeNull();
        vm.RemoveLabel.Should().Be("Retirer", "le libelle d'une ligne ordinaire");
    }

    // ================================================================== ligne d'ecran : retirer de l'ecran, dernier spot

    [Fact]
    public async Task Delete_on_a_screen_line_removes_it_from_the_screen_for_this_hour_and_names_the_campaign()
    {
        var store = new Store();
        var dialogs = new Answers(true);
        var vm = await Open(store, dialogs);
        vm.SelectedEntry = L(vm, "Garage");
        vm.RemoveLabel.Should().Be("Retirer de l'écran (cette heure)…");
        vm.ReplaceSelectedCommand.CanExecute(null).Should().BeFalse("remplacer se fait dans la liste de l'écran");
        vm.SelectedScreenHint.Should().Contain("Suppr la retire de l'écran pour cette heure").And.Contain("Remplacer se fait dans la liste de l'écran");
        vm.RemoveSelectedCommand.CanExecute(null).Should().BeTrue();

        await vm.RemoveSelectedCommand.ExecuteAsync(null);
        var ask = dialogs.Asked.Should().ContainSingle().Which;
        ask.Question.Should().Be("Retirer « Artiste — Garage » de l'écran « Écran pub H15 » à 10:00 ?");
        ask.Detail.Should().Contain("La campagne « Garage » garde sa réservation");
        ask.Severity.Should().Be(ConfirmSeverity.Destructive);
        store.Calls.Should().Equal("line:1:4");
        Titles(vm).Should().Equal("A", "B", "Ouverture/15", "Festival/15", "Fermeture/15", "C", "Ouverture/45", "Soldes/45", "Fermeture/45", "D");
        vm.SelectedEntry!.Position.Should().Be(3, "les copies ont de nouveaux identifiants : la selection suit la position");
        vm.Status.Should().Be("« Artiste — Garage » retiré de l'écran « Écran pub H15 » de 10:00 (la campagne « Garage » garde sa réservation)");
    }

    [Theory]
    [InlineData(new[] { true }, "screen:2")]                 // choix par defaut : l'ecran entier
    [InlineData(new[] { false, true }, "line:2:9")]          // autre choix : le spot seul
    [InlineData(new[] { false, false }, null)]               // ni l'un ni l'autre : rien
    public async Task Removing_the_last_spot_offers_the_whole_screen_first_then_the_spot_alone(bool[] answers, string? call)
    {
        var store = new Store();
        var dialogs = new Answers(answers);
        var vm = await Open(store, dialogs);
        vm.SelectedEntry = L(vm, "Soldes");
        await vm.RemoveSelectedCommand.ExecuteAsync(null);
        dialogs.Asked[0].Question.Should().Be("Retirer l'écran « Écran pub H45 » entier de l'heure 10:00 ?");
        dialogs.Asked[0].Verb.Should().Be("Retirer l'écran entier");
        dialogs.Asked[0].SafeChoice.Should().Be("Autre choix…");
        dialogs.Asked[0].Detail.Should().Contain("est le dernier élément de l'écran hors habillage").And.Contain("« Artiste — Ouverture »");
        if (answers.Length > 1) dialogs.Asked[1].Verb.Should().Be("Retirer le spot seul");
        dialogs.Asked.Should().HaveCount(answers.Length, "pas de seconde confirmation pour l'ecran entier");
        store.Calls.Should().Equal(call is null ? Array.Empty<string>() : new[] { call });
    }

    // ================================================================== Ctrl+↑ / Ctrl+↓

    [Fact]
    public async Task Moving_up_the_line_after_a_screen_passes_the_whole_screen_even_on_a_1_30_server_and_the_status_tells_the_real_place()
    {
        var store = new Store { ScreenEdits = false };
        var vm = await Open(store);
        vm.SelectedEntry = L(vm, "C");
        vm.MoveUpLabel.Should().Be("Monter la ligne");
        vm.MoveUpCommand.CanExecute(null).Should().BeTrue();
        await vm.MoveUpCommand.ExecuteAsync(null);
        store.Calls.Should().Equal(new[] { "move:7:2" }, "au bord de l'ecran, pas au milieu : un serveur 1.30 la place donc bien avant lui");
        Titles(vm).Should().StartWith(new[] { "A", "B", "C", "Ouverture/15" });
        vm.Status.Should().Be("Déplacé en position 3");

        vm.SelectedEntry = L(vm, "B");
        await vm.MoveDownCommand.ExecuteAsync(null);
        store.Calls.Last().Should().Be("move:2:2", "B descend sous C (ligne ordinaire)");
        vm.SelectedEntry = L(vm, "B");
        await vm.MoveDownCommand.ExecuteAsync(null);
        store.Calls.Last().Should().Be("move:2:6", "puis saute l'ecran entier");
        Titles(vm).Should().Equal("A", "C", "Ouverture/15", "Garage/15", "Festival/15", "Fermeture/15", "B", "Ouverture/45", "Soldes/45", "Fermeture/45", "D");
    }

    [Fact]
    public async Task Ctrl_up_on_a_screen_moves_it_whole_by_one_step_and_its_fixed_time_stays_at_the_same_instant()
    {
        var store = new Store();
        var vm = await Open(store);
        var page = new LogPageViewModel(vm, null);
        page.Rebuild();
        page.SelectedRow = page.Rows.OfType<LogScreenRow>().First(r => r.First.Dto.ScreenListId == Pub15);
        vm.MoveUpCommand.CanExecute(null).Should().BeTrue();
        await vm.MoveUpCommand.ExecuteAsync(null);
        store.Calls.Should().Equal(new[] { "movescreen:1:1:v4" }, "un cran = la ligne B ; version lue envoyee");
        Titles(vm).Should().Equal("A", "Ouverture/15", "Garage/15", "Festival/15", "Fermeture/15", "B", "C", "Ouverture/45", "Soldes/45", "Fermeture/45", "D");
        vm.SelectedScreen.Should().NotBeNull("l'en-tete reste choisi");
        vm.SelectedScreen!.Title.Should().Be("Ouverture");
        vm.Status.Should().Be("Écran « Écran pub H15 » déplacé : il commence à 10:01:00 ; l'heure fixe de 10:15:00 reste au même instant : elle passe à « Artiste — C »", "C suivait l'ecran : elle prend sa place (le faux serveur ne recalcule pas les departs)");

        // Depuis une ligne de l'ecran : l'ecran entier descend, un autre ecran compte pour un seul cran.
        vm.SelectedEntry = L(vm, "Garage");
        vm.MoveDownLabel.Should().Be("Descendre l'écran");
        await vm.MoveDownCommand.ExecuteAsync(null);
        await vm.MoveDownCommand.ExecuteAsync(null);
        vm.SelectedEntry = vm.Entries.First(e => e.Dto.ScreenListId == Pub15);
        await vm.MoveDownCommand.ExecuteAsync(null);
        store.Calls.Skip(1).Should().Equal("movescreen:1:2:v5", "movescreen:1:3:v6", "movescreen:1:6:v7");
        Titles(vm).Should().Equal("A", "B", "C", "Ouverture/45", "Soldes/45", "Fermeture/45", "Ouverture/15", "Garage/15", "Festival/15", "Fermeture/15", "D");
        vm.SelectedEntry = vm.Entries.First(e => e.Dto.ScreenListId == Pub15);
        await vm.MoveDownCommand.ExecuteAsync(null);
        vm.MoveDownCommand.CanExecute(null).Should().BeFalse("en bas de l'heure");
    }

    [Fact]
    public async Task On_a_1_30_server_screen_gestures_are_greyed_with_the_reason_and_the_whole_screen_still_goes()
    {
        var store = new Store { ScreenEdits = false };
        var vm = await Open(store);
        vm.ShowScreenEditsInHour.Should().BeFalse();
        vm.SelectedEntry = L(vm, "Garage");
        vm.RemoveSelectedCommand.CanExecute(null).Should().BeFalse();
        vm.MoveUpCommand.CanExecute(null).Should().BeFalse();
        vm.RemoveHint.Should().Be(ScreenInHourRules.TooOld);
        vm.MoveHint.Should().Be(ScreenInHourRules.TooOld);
        vm.SelectedScreenHint.Should().EndWith(ScreenInHourRules.TooOld);
        vm.CanDragRow(L(vm, "Garage"), false).Should().BeFalse();
        vm.DragRefusal(L(vm, "Garage"), false).Should().Be(ScreenInHourRules.TooOld);

        // L'en-tete : « Retirer l'écran de cette heure » (1.29) reste possible.
        vm.SelectedEntry = L(vm, "Ouverture", Pub15);
        vm.SelectedScreen = vm.SelectedEntry;
        vm.RemoveSelectedCommand.CanExecute(null).Should().BeTrue();
        vm.MoveUpCommand.CanExecute(null).Should().BeFalse();
        store.Calls.Should().BeEmpty();
    }

    /// <summary>
    /// Relecture de un ecran a heure fixe remonte, la ligne qui herite de l'heure couperait celle d'avant. Le poste le dit (apercu du
    /// serveur) et demande : garder l'heure fixe (avec la coupure, nommee) ou la rendre souple ; par defaut (choix sur, Echap), souple : rien n'est coupe.
    /// </summary>
    [Theory]
    [InlineData(false, "movescreen:1:1:v4:MakeSoft", "l'heure de 10:15:00 passe à « Artiste — C », en heure souple : rien n'est coupé")]
    [InlineData(true, "movescreen:1:1:v4:KeepFixed", "l'heure fixe de 10:15:00 reste au même instant : elle passe à « Artiste — C »")]
    public async Task A_screen_moved_whose_fixed_time_would_cut_a_line_asks_and_defaults_to_a_soft_time(bool keep, string call, string status)
    {
        var store = new Store { Cut = 89_000 };
        var dialogs = new Answers(keep);
        var vm = await Open(store, dialogs);
        vm.SelectedEntry = L(vm, "Ouverture", Pub15);
        vm.SelectedScreen = vm.SelectedEntry;
        await vm.MoveUpCommand.ExecuteAsync(null);
        var ask = dialogs.Asked.Should().ContainSingle().Which;
        ask.Question.Should().Be("Déplacer l'écran « Écran pub H15 » : que faire de son heure fixe de 10:15:00 ?");
        ask.Detail.Should().Contain("elle couperait « Artiste — B » de 1:29");
        ask.Verb.Should().Be("Garder l'heure fixe 10:15:00 (coupe « Artiste — B » de 1:29)");
        ask.SafeChoice.Should().Be("Rendre l'heure souple (pas de coupure)", "le choix par defaut : aucune coupure");
        store.Calls.Should().Equal(call);
        vm.Status.Should().EndWith(status);

        // Sans coupure : aucune question.
        store.Cut = 0;
        var quiet = new Answers(true);
        var vm2 = await Open(new Store(), quiet);
        vm2.SelectedEntry = L(vm2, "Ouverture", Pub15);
        vm2.SelectedScreen = vm2.SelectedEntry;
        await vm2.MoveUpCommand.ExecuteAsync(null);
        quiet.Asked.Should().BeEmpty();
    }

    [Fact]
    public async Task The_last_line_that_is_not_dressing_counts_for_the_last_spot_question_whatever_its_kind()
    {
        var store = new Store();
        var h = store.Hours[Ten];
        // H45 : ouverture, une promo (pas une pub), fermeture.
        store.Hours[Ten] = h with { Entries = h.Entries.Select(e => e.Id == 9 ? e with { Kind = ItemKind.Other, Title = "Promo" } : e).ToList() };
        var dialogs = new Answers(true);
        var vm = await Open(store, dialogs);
        vm.SelectedEntry = L(vm, "Promo");
        await vm.RemoveSelectedCommand.ExecuteAsync(null);
        dialogs.Asked[0].Verb.Should().Be("Retirer l'écran entier");
        store.Calls.Should().Equal("screen:2");
    }

    // ================================================================== glisser-deposer

    [Fact]
    public async Task A_screen_dropped_on_counts_as_one_block_and_a_screen_dragged_goes_whole()
    {
        var store = new Store();
        var vm = await Open(store);
        LogEntryViewModel E(string t, int? s = null) => L(vm, t, s);
        // Ligne C lachee sur la 2e ligne de H15 (moitie haute de l'ecran) : avant l'ecran ; sur sa fin : apres lui.
        vm.DropPositionFor(E("C"), false, E("Garage"), false, after: false).Should().Be(2);
        vm.DropEdge(E("Garage"), false, after: false)!.Value.Line.Should().BeSameAs(E("Ouverture", Pub15), "le trait se pose au bord de l'ecran");
        vm.DropPositionFor(E("A"), false, E("Festival"), false, after: true).Should().Be(5, "apres l'ecran (A quitte d'abord sa place)");
        vm.DropEdge(E("Festival"), false, after: true)!.Value.Should().Be((E("Fermeture", Pub15), true));
        vm.DropPositionFor(E("A"), false, E("Ouverture", Pub15), true, after: true).Should().Be(1, "l'en-tete vaut « avant l'écran »");
        vm.DropPositionFor(E("C"), false, E("Fermeture", Pub15), false, after: true).Should().Be(-1, "meme place");
        // L'ecran H15 attrape par une ligne ou par son en-tete : il part en entier.
        vm.CanDragRow(E("Garage"), false).Should().BeTrue();
        vm.DropPositionFor(E("Garage"), false, E("D"), false, after: true).Should().Be(7, "sous D : fin de l'heure, sans les 4 lignes de l'ecran");
        vm.DropPositionFor(E("Ouverture", Pub15), true, E("A"), false, after: false).Should().Be(0);
        vm.DropPositionFor(E("Ouverture", Pub15), true, E("Festival"), false, after: false).Should().Be(-1, "sur lui-meme");
        vm.DropPositionFor(E("Ouverture", Pub15), true, E("Soldes"), false, after: true).Should().Be(6, "apres H45 entier");

        await vm.DropAsync(E("Ouverture", Pub15), true, 6);
        store.Calls.Should().Equal("movescreen:1:6:v4");
        await vm.DropAsync(E("A"), false, 1);
        store.Calls.Last().Should().Be("move:1:1");
    }

    [Fact]
    public async Task A_refused_drop_says_why()
    {
        var store = new Store();
        var vm = await Open(store);
        var e = L(vm, "A");
        var other = new LogEntryViewModel(store.Hours[Eleven].Entries[0], TimeZoneInfo.Utc, false, null, vm.Hours.First(h => h.HourStartUtc == Eleven));
        vm.DropPositionFor(e, false, other, false, false).Should().Be(-1);
        vm.DropRefusal(e, false, other, false, false).Should().Be("Une ligne ne change pas d'heure en la glissant : retirez-la ici, puis ajoutez-la à l'heure voulue depuis le volet Médiathèque (Ctrl+M).");
        vm.DropRefusal(L(vm, "Garage"), false, other, false, false).Should().StartWith("Un écran ne change pas d'heure");
        vm.ShowRefusal("Heure passée.");
        (vm.Status, vm.HasError).Should().Be(("Heure passée.", true));
    }

    // ================================================================== sans reponse : « peut-être », l'heure relue

    [Fact]
    public async Task Without_an_answer_the_post_says_maybe_and_reads_the_hour_again()
    {
        var store = new Store { Fail = new LogEditOutcomeUnknownException(LogEditOutcome.LineRemoval) };
        var vm = await Open(store);
        int reads = store.Reads;
        vm.SelectedEntry = L(vm, "Garage");
        await vm.RemoveSelectedCommand.ExecuteAsync(null);
        vm.Status.Should().Be(LogEditOutcome.LineRemoval);
        vm.HasError.Should().BeFalse("jamais « refusé » : le serveur n'a rien dit");
        store.Reads.Should().BeGreaterThan(reads, "l'heure est relue");

        store.Fail = new LogEditOutcomeUnknownException(LogEditOutcome.ScreenRemoval);
        vm.SelectedEntry = L(vm, "Ouverture", Pub45);
        vm.SelectedScreen = vm.SelectedEntry;
        await vm.RemoveSelectedCommand.ExecuteAsync(null);
        vm.Status.Should().Be(LogEditOutcome.ScreenRemoval);
    }

    // ================================================================== magasin de l'API

    private static LogHourDto Answer() => new(1, Ten, 1, "Standard", Ten, 3_600_000, 0, 0, Array.Empty<LogEntryDto>(), Array.Empty<ScheduleConflictDto>());

    [Fact]
    public async Task Through_the_api_the_routes_of_1_31_are_called_and_a_missing_route_or_no_answer_never_reads_as_refused()
    {
        var server = FakeApiServer.Modern((m, p, _) =>
            p.Contains("/entries/99", StringComparison.Ordinal) ? throw new HttpRequestException("coupure")
            : p.Contains("/entries/98", StringComparison.Ordinal) ? new HttpResponseMessage(System.Net.HttpStatusCode.BadGateway)
            : p.Contains("/entries/97", StringComparison.Ordinal) ? FakeApiServer.Error(System.Net.HttpStatusCode.NotFound, "ligne introuvable", "Cette ligne n'est plus dans l'écran : relisez l'heure.")
            : p.Contains("/screens/", StringComparison.Ordinal) ? FakeApiServer.Ok(Answer()) : null, "1.34");
        using var api = new ApiClient(new Uri("http://serveur.test/"), handler: server);
        await api.LoginAsync("julie", "secret");
        var store = new ApiLogStore(api, "RADIO");
        store.SupportsScreenEditsInHour.Should().BeTrue();
        await store.RemoveScreenLineFromHourAsync(1, Ten, 7, 42);
        await store.MoveScreenInHourAsync(1, Ten, 7, 3, 12);
        server.Requests.Single(r => r.Method == HttpMethod.Delete).PathAndQuery.Should().Be("/api/stations/RADIO/log/hours/2026-11-17T10:00:00.0000000Z/screens/7/entries/42");
        var post = server.Requests.Single(r => r.Method == HttpMethod.Post && r.PathAndQuery.EndsWith("/move", StringComparison.Ordinal));
        post.PathAndQuery.Should().Be("/api/stations/RADIO/log/hours/2026-11-17T10:00:00.0000000Z/screens/7/move");
        post.Body.Should().Contain("\"position\":3").And.Contain("\"expectedVersion\":12");

        (await Assert.ThrowsAsync<LogEditOutcomeUnknownException>(() => store.RemoveScreenLineFromHourAsync(1, Ten, 7, 99))).Message.Should().Be(LogEditOutcome.LineRemoval);
        (await Assert.ThrowsAsync<LogEditOutcomeUnknownException>(() => store.RemoveScreenLineFromHourAsync(1, Ten, 7, 98))).Message.Should().Be(LogEditOutcome.LineRemoval);
        (await Assert.ThrowsAsync<ApiException>(() => store.RemoveScreenLineFromHourAsync(1, Ten, 7, 97))).Message.Should().Contain("relisez l'heure", "un 404 écrit par le serveur reste son message");

        // Route absente (404 sans corps) : serveur trop ancien ; serveur 1.33 : jamais appele.
        var missing = FakeApiServer.Modern((m, p, _) => p.Contains("/screens/", StringComparison.Ordinal) ? new HttpResponseMessage(System.Net.HttpStatusCode.NotFound) : null, "1.34");
        using var api2 = new ApiClient(new Uri("http://serveur.test/"), handler: missing);
        await api2.LoginAsync("julie", "secret");
        (await Assert.ThrowsAsync<NotSupportedException>(() => new ApiLogStore(api2, "RADIO").MoveScreenInHourAsync(1, Ten, 7, 0, null))).Message.Should().Be(ScreenInHourRules.TooOld);
        var old = FakeApiServer.Modern(contract: "1.33");
        using var api3 = new ApiClient(new Uri("http://serveur.test/"), handler: old);
        await api3.LoginAsync("julie", "secret");
        var store3 = new ApiLogStore(api3, "RADIO");
        store3.SupportsScreenEditsInHour.Should().BeFalse();
        await Assert.ThrowsAsync<NotSupportedException>(() => store3.RemoveScreenLineFromHourAsync(1, Ten, 7, 42));
        old.Requests.Should().NotContain(r => r.PathAndQuery.Contains("/screens/", StringComparison.Ordinal));
    }

    // ================================================================== a l'ecran (demonstration, headless)

    private static DateTime PlannedHourUtc() => TimeZoneInfo.ConvertTimeToUtc(DateTime.Today.AddDays(1).AddHours(10), TimeZoneInfo.Local);

    private static (ProgrammingScreenViewModel Prog, DemoLogStore Demo) OpenDemo(DemoPost post, DateTime hour)
    {
        var demo = (DemoLogStore)post.Session.Log;
        post.Wait(demo.GetHoursAsync(1, hour, hour.AddHours(2)));
        var prog = ProgrammingTests.Open(post);
        post.Wait(prog.Log.GoToEntryAsync(hour, -1));
        ProgrammingTests.Settle(post);
        prog.Log.SelectedHour!.HourStartUtc.Should().Be(hour);
        return (prog, demo);
    }

    private static Point At(DemoPost post, Control c, double y) => c.TranslatePoint(new Point(c.Bounds.Width / 2, y), post.Window) ?? default;

    [AvaloniaFact]
    public async Task Dragging_a_line_onto_a_screen_marks_its_edge_and_drops_before_it_and_a_refusal_is_written()
    {
        await using var post = new DemoPost(1600, 900);
        var (prog, demo) = OpenDemo(post, PlannedHourUtc());
        var list = post.Find<ListBox>("DayList")!;
        var page = prog.LogPage;
        var lines = prog.Log.SelectedHour!.Lines;
        var first = lines.First(l => l.HasScreenHeader);
        var (s, e) = ScreenBlocks.Range(lines, lines.ToList().IndexOf(first), l => l.Dto.ScreenListId);
        var after = lines[e]; // la ligne qui suit l'ecran
        after.IsInScreen.Should().BeFalse();
        var middle = lines[s + 1];
        list.ScrollIntoView(page.Rows.OfType<LogLineRow>().First(r => ReferenceEquals(r.Entry, after)));
        ProgrammingTests.Settle(post, 2);
        ListBoxItem Row(object item) => (ListBoxItem)list.ContainerFromItem(item)!;
        var fromRow = Row(page.Rows.OfType<LogLineRow>().First(r => ReferenceEquals(r.Entry, after)));
        var toRow = Row(page.Rows.OfType<LogLineRow>().First(r => ReferenceEquals(r.Entry, middle)));
        var from = At(post, fromRow, fromRow.Bounds.Height / 2);
        var to = At(post, toRow, 4);
        post.Window.MouseDown(from, MouseButton.Left);
        post.Window.MouseMove(new Point(from.X, from.Y - 12), RawInputModifiers.LeftMouseButton);
        post.Window.MouseMove(to, RawInputModifiers.LeftMouseButton);
        post.Tick();
        var view = post.Window.GetVisualDescendants().OfType<Radio.Client.Desktop.Views.Programming.LogPage>().Single();
        view.RowDrag.ShownMark.Should().NotBeNull();
        view.RowDrag.ShownMark!.Value.Item.Should().BeOfType<LogScreenRow>("le trait se pose au-dessus de l'en-tete de l'ecran : avant lui, en entier");
        post.Shot3("log-depot-avant-ecran-1600x900");
        post.Window.MouseUp(to, MouseButton.Left);
        ProgrammingTests.Settle(post, 6);
        var now = prog.Log.SelectedHour!.Lines;
        now.ToList().FindIndex(l => l.Id == after.Id).Should().Be(s, "la ligne passe avant l'ecran entier");
        ScreenBlocks.IsContiguous(now, first.Dto.ScreenListId!.Value, l => l.Dto.ScreenListId).Should().BeTrue();
        prog.Log.Status.Should().Be($"Déplacé en position {s + 1}");
        demo.ScreenEditCalls.Should().Be(0);
    }

    [AvaloniaFact]
    public async Task Selecting_a_screen_header_and_pressing_ctrl_down_moves_the_screen_and_the_header_keeps_the_selection()
    {
        await using var post = new DemoPost(1600, 900);
        var (prog, demo) = OpenDemo(post, PlannedHourUtc());
        var header = prog.LogPage.Rows.OfType<LogScreenRow>().First(r => ReferenceEquals(r.First.Hour, prog.Log.SelectedHour));
        int listId = header.First.Dto.ScreenListId!.Value;
        int before = prog.Log.SelectedHour!.Lines.ToList().FindIndex(l => l.Dto.ScreenListId == listId);
        prog.LogPage.SelectedRow = header;
        post.Find<ListBox>("DayList")!.Focus();
        ProgrammingTests.Settle(post, 2);
        post.Find<Button>("RemoveButton")!.IsEffectivelyEnabled.Should().BeTrue();
        ToolTip.GetTip(post.Find<Button>("MoveUpButton")!).Should().Be(prog.Log.MoveHint);
        post.Window.KeyPress(Key.Down, RawInputModifiers.Control, PhysicalKey.None, null);
        ProgrammingTests.Settle(post, 6);
        demo.ScreenEditCalls.Should().Be(1);
        prog.Log.SelectedHour!.Lines.ToList().FindIndex(l => l.Dto.ScreenListId == listId).Should().Be(before + 1, "un cran : la ligne qui suivait passe devant");
        prog.Log.SelectedScreen.Should().NotBeNull();
        prog.LogPage.SelectedRow.Should().BeOfType<LogScreenRow>();
        prog.Log.Status.Should().StartWith($"Écran « {header.First.ScreenName} » déplacé : il commence à ");
        post.Shot3("log-ecran-deplace-1600x900");
    }
}
