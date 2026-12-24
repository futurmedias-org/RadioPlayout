using FluentAssertions;
using Radio.Automation;
using Radio.Automation.Cartwall;
using Radio.Client.Core;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Moteur de cartwall bouchonne : enregistre les appels, simule les etats. Mur 0 : « trigger:5 », « page:NOM » (comme avant les murs) ;
/// autres murs : « trigger:1:5 », « page:1:NOM ». Les etats suivent la page et la case (un cart garde son identite quand son mur change de page).
/// </summary>
public sealed class FakeCartwallEngine : ICartwallEngine
{
    public readonly List<string> Calls = new();
    /// <summary>Etats des cases de la page du mur 0 (cle : case) ; les autres pages dans <see cref="PageStates"/>.</summary>
    public readonly Dictionary<int, CartState> States = new();
    public readonly Dictionary<(string Page, int Index), CartState> PageStates = new();
    private readonly Dictionary<int, CartPage?> _walls = new();
    public CartwallLayout Layout { get; private set; } = CartwallLayout.Default();
    public CartPage? ActivePage => PageOn(0);
    public CartwallMode Mode { get; set; }
    public double LastTriggerLatencyMs => 7.5;
    public event Action<int, CartState>? CellChanged;
    public event Action<AutomationIncident>? Incident;

    private static string W(int wall) => wall == 0 ? "" : wall + ":";

    public void Load(CartwallLayout layout)
    {
        Layout = layout;
        foreach (var w in _walls.Keys.Where(w => w != 0).ToList()) _walls[w] = layout.Pages.FirstOrDefault(p => p.Id == _walls[w]?.Id);
        ShowOnWall0(layout.Pages.FirstOrDefault());
        Calls.Add("load");
        Mode = layout.Mode;
    }

    public void SelectPage(string pageId, int wall = 0)
    {
        var page = Layout.Pages.First(p => p.Id == pageId);
        if (wall == 0) ShowOnWall0(page); else _walls[wall] = page;
        Calls.Add($"page:{W(wall)}{page.Name}");
    }

    public CartPage? PageOn(int wall) => _walls.GetValueOrDefault(wall);

    /// <summary><see cref="States"/> suit la page du mur 0 : les etats de l'ancienne page sont ranges avec elle, ceux de la nouvelle reviennent.</summary>
    private void ShowOnWall0(CartPage? page)
    {
        if (PageOn(0) is { } old) foreach (var kv in States) PageStates[(old.Id, kv.Key)] = kv.Value;
        States.Clear();
        _walls[0] = page;
        if (page is not null) foreach (var kv in PageStates.Where(k => k.Key.Page == page.Id)) States[kv.Key.Index] = kv.Value;
    }

    private CartState Get(int wall, int index)
    {
        var page = PageOn(wall);
        if (page is not null && page.Id == PageOn(0)?.Id && States.TryGetValue(index, out var s0)) return s0;
        if (page is not null && PageStates.TryGetValue((page.Id, index), out var s)) return s;
        return page?.Cell(index) is { HasContent: true } ? CartState.Ready : CartState.Empty;
    }

    private void Set(int wall, int index, CartState state)
    {
        if (PageOn(wall) is not { } page) return;
        if (page.Id == PageOn(0)?.Id) States[index] = state;
        else PageStates[(page.Id, index)] = state;
    }

    public void Trigger(int index, int wall = 0) { Calls.Add($"trigger:{W(wall)}{index}"); Set(wall, index, Get(wall, index) == CartState.Playing ? CartState.Ready : CartState.Playing); }
    public void Stop(int index, bool fade = true, int wall = 0) { Calls.Add($"stop:{W(wall)}{index}"); Set(wall, index, CartState.Ready); }
    public void StopAll(bool fade = true)
    {
        Calls.Add("stopall");
        foreach (var k in States.Keys.ToList()) States[k] = CartState.Ready;
        foreach (var k in PageStates.Keys.ToList()) PageStates[k] = CartState.Ready;
    }
    public CartStatus Status(int index, int wall = 0)
    {
        var cell = PageOn(wall)?.Cell(index);
        var state = Get(wall, index);
        return new CartStatus(state, state == CartState.Playing ? 500 : 0, state == CartState.Playing ? 2500 : 3000, cell is { HasContent: true } ? 3000 : 0);
    }
    public void RaiseIncident(string m) => Incident?.Invoke(new AutomationIncident(DateTime.UtcNow, "fichier", m, null));
    public void RaiseChanged(int i, CartState s) => CellChanged?.Invoke(i, s);
}

public sealed class FakeCartwallStore : ICartwallStore
{
    public CartwallLayout Layout = CartwallLayout.Default(2, 4, 3);
    public int Saves;
    public Task<CartwallLayout> LoadAsync(int stationId, CancellationToken ct = default) => Task.FromResult(Layout);
    public Exception? SaveFailure;
    public Task SaveAsync(int stationId, CartwallLayout layout, CancellationToken ct = default)
    {
        if (SaveFailure is not null) return Task.FromException(SaveFailure);
        Layout = CartwallLayout.FromJson(layout.ToJson());
        Saves++;
        return Task.CompletedTask;
    }
}

public class CartwallViewModelTests
{
    private static readonly string File1 = System.IO.Path.GetTempFileName();

    private static readonly MediaPageDto NoPage = new(0, 0, Array.Empty<MediaItemDto>());

    /// <summary>Le cartwall du poste : gestes directs (recherche et resolution posees), bandeaux notes, enregistrement a la demande du test.</summary>
    private static async Task<(CartwallViewModel vm, FakeCartwallEngine engine, FakeCartwallStore store, ManualUiClock clock, StubDialogService dialogs, List<string> said)> Direct(bool twoPanes = true)
    {
        var (engine, store, clock, dialogs) = (new FakeCartwallEngine(), new FakeCartwallStore(), new ManualUiClock(), new StubDialogService());
        store.Layout.Pages[0].Set(CartCell.Empty(0) with { Label = "ID", FilePath = File1, DurationMs = 3000 });
        var said = new List<string>();
        var vm = new CartwallViewModel(engine, store, clock, dialogs, stationId: 1, twoPanes)
        {
            MediaSearcher = (_, _) => Task.FromResult(NoPage),
            MediaResolver = (id, _) => Task.FromResult<CartMedia?>(id == 404 ? null : new CartMedia(id, "Applause", "Foley", ItemKind.Jingle, 3000, new CuePointsDto(0, null, null, null, null, null, null, 0), "/srv/media/applause.wav", File1)),
            Notify = (message, _, _) => said.Add(message),
        };
        await vm.LoadAsync();
        return (vm, engine, store, clock, dialogs, said);
    }

    [Fact]
    public async Task Placing_a_sound_saves_at_once_and_the_engine_gets_the_local_file()
    {
        var (vm, engine, store, _, _, _) = await Direct();
        var cell = vm.Left.SelectedPage!.Cells[3];
        cell.ShowsAddHint.Should().BeTrue();
        (await vm.PlaceMediaAsync(cell, 42)).Should().BeNull();
        cell.HasContent.Should().BeTrue();
        cell.Label.Should().Be("Applause");
        store.Saves.Should().Be(1, "pas de bouton Enregistrer : le geste enregistre");
        store.Layout.Pages[0].Cell(3).FilePath.Should().Be("/srv/media/applause.wav", "la disposition garde le chemin de la base");
        store.Layout.Pages[0].Cell(3).MediaItemId.Should().Be(42);
        engine.Layout.Pages[0].Cell(3).FilePath.Should().Be(File1, "le moteur recoit le fichier lisible depuis ce poste");
        vm.IsDirty.Should().BeFalse();
    }

    [Fact]
    public async Task A_refused_save_leaves_the_cell_as_it_was_and_a_read_only_account_is_told()
    {
        var (vm, engine, store, _, dialogs, said) = await Direct();
        var cell = vm.Left.SelectedPage!.Cells[3];
        store.SaveFailure = new Radio.Client.Core.Api.ApiException(System.Net.HttpStatusCode.Forbidden, null, null);
        (await vm.PlaceMediaAsync(cell, 42)).Should().Contain("Le serveur refuse");
        cell.HasContent.Should().BeFalse("le serveur a refuse : la case n'a pas change");
        engine.Layout.Pages[0].Cell(3).HasContent.Should().BeFalse();

        store.SaveFailure = new System.Net.Http.HttpRequestException("injoignable");
        (await vm.PlaceMediaAsync(cell, 42)).Should().Contain("Non enregistré").And.Contain("injoignable");
        cell.HasContent.Should().BeFalse();

        store.SaveFailure = null;
        (await vm.PlaceMediaAsync(cell, 404)).Should().Contain("introuvable");
        (await vm.PlaceMediaAsync(cell, 42)).Should().BeNull();

        // Retirer : un refus remet le son.
        store.SaveFailure = new System.Net.Http.HttpRequestException("injoignable");
        await vm.RemoveAsync(cell);
        cell.HasContent.Should().BeTrue("non enregistre : le son reste");

        store.SaveFailure = null;
        vm.CanPrepare = false;
        (await vm.PlaceMediaAsync(vm.Left.SelectedPage.Cells[4], 42)).Should().Contain("lecture seule");
        vm.OpenPicker(vm.Left.SelectedPage.Cells[4]);
        vm.Picker.Should().BeNull();
    }

    [Fact]
    public async Task A_cart_on_air_cannot_be_changed_and_a_click_on_an_empty_cell_opens_the_choice_instead_of_playing()
    {
        var (vm, engine, _, clock, _, said) = await Direct();
        var empty = vm.Left.SelectedPage!.Cells[3];
        int triggers = engine.Calls.Count(c => c.StartsWith("trigger"));
        empty.TriggerCommand.Execute(null);
        engine.Calls.Count(c => c.StartsWith("trigger")).Should().Be(triggers, "une case vide n'a rien a jouer");
        vm.Picker.Should().NotBeNull();
        vm.Picker!.Cell.Should().BeSameAs(empty);
        vm.ClosePicker();

        var full = vm.Left.SelectedPage.Cells[0];
        full.TriggerCommand.Execute(null);
        engine.Calls.Should().Contain("trigger:0", "une case pleine joue");
        clock.Advance(TimeSpan.FromMilliseconds(40));
        full.IsPlaying.Should().BeTrue();
        vm.PlayingSummary.Should().Contain("ID");
        (await vm.PlaceMediaAsync(full, 42)).Should().Contain("à l'antenne");
        full.Label.Should().Be("ID");
        full.ChooseCommand.Execute(null);
        vm.Picker.Should().BeNull();
        clock.Advance(TimeSpan.FromMilliseconds(40));
        said.Should().Contain(s => s.Contains("à l'antenne"));
    }

    [Fact]
    public async Task Every_way_to_play_goes_through_one_entry_and_an_empty_cell_says_so()
    {
        var (vm, engine, _, clock, _, said) = await Direct();
        vm.FireCell(0, 0).Should().BeNull();
        engine.Calls.Should().Contain("trigger:0");
        vm.TriggerKey(14);
        clock.Advance(TimeSpan.FromMilliseconds(40));
        said.Should().Contain(s => s.Contains("vide"), "une touche sur une case vide le dit");
        engine.Calls.Should().NotContain("trigger:1:1");
        vm.FireCell(0, 99).Should().Contain("Aucune case");
        vm.StartCart(1).Should().BeNull("deja en lecture : rien a faire");
    }

    [Fact]
    public async Task Solo_mix_is_saved_by_the_post_and_not_by_the_old_client()
    {
        var (vm, _, store, _, _, _) = await Direct();
        vm.SetMixCommand.Execute(null);
        store.Saves.Should().Be(1);
        store.Layout.Mode.Should().Be(CartwallMode.Mix);

        var (old, _, oldStore, _, _) = await Create();
        old.SetMixCommand.Execute(null);
        oldStore.Saves.Should().Be(0, "l'ancien client Windows garde son bouton Enregistrer");
        old.IsDirty.Should().BeTrue();
    }

    [Fact]
    public async Task The_cells_arrive_before_the_files_and_an_empty_layout_still_has_pages()
    {
        var engine = new FakeCartwallEngine();
        var store = new FakeCartwallStore();
        store.Layout.Pages[0].Set(CartCell.Empty(1) with { Label = "Sweeper", MediaItemId = 7, FilePath = "/srv/media/sweeper.wav" });
        var slow = new TaskCompletionSource<CartMedia?>();
        var vm = new CartwallViewModel(engine, store, new ManualUiClock(), new StubDialogService(), stationId: 1, twoPanes: true)
        {
            MediaSearcher = (_, _) => Task.FromResult(NoPage),
            MediaResolver = (_, _) => slow.Task,
        };
        var load = vm.LoadAsync();
        load.IsCompleted.Should().BeFalse("le son est encore en chemin");
        vm.Pages.Should().HaveCount(2, "les cases sont la sans attendre le telechargement");
        vm.Left.SelectedPage!.Cells[1].Label.Should().Be("Sweeper");
        engine.Layout.Pages[0].Cell(1).HasContent.Should().BeFalse("pas encore de fichier local : ni manquant ni jouable");
        slow.SetResult(new CartMedia(7, "Sweeper", "", ItemKind.Sweeper, 2000, new CuePointsDto(0, null, null, null, null, null, null, 0), "/srv/media/sweeper.wav", File1));
        await load;
        engine.Layout.Pages[0].Cell(1).FilePath.Should().Be(File1);

        store.Layout = new CartwallLayout();
        await vm.LoadAsync();
        vm.Pages.Should().NotBeEmpty("une disposition sans page laisserait un ecran sans une case a remplir");
    }

    private static async Task<(CartwallViewModel vm, FakeCartwallEngine engine, FakeCartwallStore store, ManualUiClock clock, StubDialogService dialogs)> Create()
    {
        var engine = new FakeCartwallEngine();
        var store = new FakeCartwallStore();
        store.Layout.Pages[0].Name = "JINGLES";
        store.Layout.Pages[0].Set(CartCell.Empty(0) with { Label = "ID", Color = "#C9A227", FilePath = File1, DurationMs = 3000 });
        store.Layout.Pages[0].Set(CartCell.Empty(5) with { Label = "Météo", Color = "#38B2AC", FilePath = File1, DurationMs = 3000 });
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService();
        var vm = new CartwallViewModel(engine, store, clock, dialogs, stationId: 1);
        await vm.LoadAsync();
        return (vm, engine, store, clock, dialogs);
    }

    [Fact]
    public async Task Load_builds_pages_and_cells_from_the_layout()
    {
        var (vm, engine, _, clock, _) = await Create();
        vm.Pages.Should().HaveCount(2);
        vm.SelectedPage!.Name.Should().Be("JINGLES");
        vm.SelectedPage.Cells.Should().HaveCount(12);
        vm.SelectedPage.Cells[0].Label.Should().Be("ID");
        vm.SelectedPage.Cells[0].Hotkey.Should().Be("F1");
        vm.SelectedPage.Cells[5].HasContent.Should().BeTrue();
        vm.SelectedPage.Cells[1].HasContent.Should().BeFalse();
        engine.Calls.Should().Contain("load");
        clock.Advance(TimeSpan.FromMilliseconds(40));
        vm.SelectedPage.Cells[0].State.Should().Be(CartState.Ready);
        vm.SelectedPage.Cells[0].RemainingText.Should().Be("0:03");
        vm.LatencyText.Should().MatchRegex(@"^7[.,]5 ms$", "affichage dans la culture du poste");
        vm.IsDirty.Should().BeFalse();
    }

    [Fact]
    public async Task Pressing_a_cell_triggers_the_engine_and_hotkeys_map_one_based_indexes()
    {
        var (vm, engine, _, clock, _) = await Create();
        vm.SelectedPage!.Cells[0].TriggerCommand.Execute(null);
        engine.Calls.Should().Contain("trigger:0");
        vm.TriggerCommand.Execute("6");
        engine.Calls.Should().Contain("trigger:5");
        vm.TriggerCommand.Execute("13");
        engine.Calls.Should().Contain("trigger:12");
        vm.TriggerCommand.Execute("abc");
        clock.Advance(TimeSpan.FromMilliseconds(40));
        vm.SelectedPage.Cells[0].IsPlaying.Should().BeTrue();
        vm.SelectedPage.Cells[0].RemainingText.Should().Be("0:02");
        vm.StopAllCommand.Execute(null);
        engine.Calls.Should().Contain("stopall");
    }

    [Fact]
    public async Task Page_selection_and_mode_toggle_reach_the_engine()
    {
        var (vm, engine, _, _, _) = await Create();
        vm.SelectPageCommand.Execute(vm.Pages[1]);
        engine.Calls.Should().Contain("page:PAGE 2");
        vm.SelectPageByNumberCommand.Execute("1");
        engine.ActivePage!.Name.Should().Be("JINGLES");
        vm.Mode.Should().Be(CartwallMode.Solo);
        vm.ToggleModeCommand.Execute(null);
        vm.Mode.Should().Be(CartwallMode.Mix);
        engine.Mode.Should().Be(CartwallMode.Mix);
        vm.ModeLabel.Should().Be("MIX");
        vm.IsDirty.Should().BeTrue("le mode fait partie de la disposition");
    }

    [Fact]
    public async Task Edit_mode_turns_a_press_into_a_selection_and_apply_updates_the_layout()
    {
        var (vm, engine, store, _, dialogs) = await Create();
        vm.ToggleEditModeCommand.Execute(null);
        vm.IsEditMode.Should().BeTrue();
        int triggersBefore = engine.Calls.Count(c => c.StartsWith("trigger"));
        vm.SelectedPage!.Cells[3].TriggerCommand.Execute(null);
        engine.Calls.Count(c => c.StartsWith("trigger")).Should().Be(triggersBefore, "en edition, appuyer selectionne");
        vm.EditingCell!.Index.Should().Be(3);
        vm.SelectedPage.Cells[3].IsEditing.Should().BeTrue();

        var cues = new CuePointsDto(0, null, null, null, null, null, null, 0);
        vm.MediaResolver = (id, _) => Task.FromResult<CartMedia?>(new CartMedia(id, "Applause", "Foley", ItemKind.Jingle, 3000, cues, "/srv/media/applause.wav", File1));
        vm.CartTarget.CanInsert.Should().BeTrue();
        (await vm.CartTarget.InsertAsync(42, false)).Should().BeNull();
        vm.EditMediaItemId.Should().Be(42);
        vm.EditFilePath.Should().Be("/srv/media/applause.wav", "la disposition garde le chemin de la base, portable entre postes");
        vm.EditMediaLabel.Should().Be("Foley — Applause", "un element se nomme toujours « Artiste — Titre » (T7)");
        vm.EditLabel.Should().Be("Applause", "le libelle est prerempli avec le titre");
        engine.Layout.Pages[0].Cell(3).MediaItemId.Should().Be(42);
        engine.Layout.Pages[0].Cell(3).FilePath.Should().Be(File1, "le moteur recoit le fichier rendu lisible depuis ce poste");
        engine.Layout.Pages[0].Cell(3).MediaTitle.Should().Be("Foley — Applause");
        vm.EditLabel = "Applaudissements";
        vm.PickColorCommand.Execute("#D95F8B");
        vm.EditFadeMs = 800;
        vm.ApplyCellCommand.Execute(null);

        vm.SelectedPage.Cells[3].Label.Should().Be("Applaudissements");
        vm.SelectedPage.Cells[3].ColorHex.Should().Be("#D95F8B");
        vm.SelectedPage.Cells[3].HasContent.Should().BeTrue();
        engine.Layout.Pages[0].Cell(3).FadeOutMs.Should().Be(800);
        vm.IsDirty.Should().BeTrue();

        await vm.SaveCommand.ExecuteAsync(null);
        store.Saves.Should().Be(1);
        store.Layout.Pages[0].Cell(3).Label.Should().Be("Applaudissements");
        store.Layout.Pages[0].Cell(3).FilePath.Should().Be("/srv/media/applause.wav");
        store.Layout.Pages[0].Cell(3).MediaItemId.Should().Be(42);
        vm.IsDirty.Should().BeFalse();

        vm.SelectedPage.Cells[0].TriggerCommand.Execute(null);
        vm.ClearCellCommand.Execute(null);
        vm.SelectedPage.Cells[0].HasContent.Should().BeFalse();
        vm.ToggleEditModeCommand.Execute(null);
        vm.EditingCell.Should().BeNull();
    }

    [Fact]
    public async Task Grid_size_and_pages_can_be_changed()
    {
        var (vm, _, _, _, _) = await Create();
        vm.SetGridCommand.Execute("6x4");
        vm.SelectedPage!.Cells.Should().HaveCount(24);
        vm.SelectedPage.Cells[23].Hotkey.Should().Be("Maj+F12");
        vm.SelectedPage.Cells[0].Label.Should().Be("ID", "les cellules existantes sont conservees");
        vm.AddPageCommand.Execute(null);
        vm.Pages.Should().HaveCount(3);
        vm.SelectedPage.Name.Should().Be("PAGE 3");
        vm.RenamePageCommand.Execute("effets");
        vm.SelectedPage.Name.Should().Be("EFFETS");
        vm.IsDirty.Should().BeTrue();
    }

    [Fact]
    public async Task Engine_incidents_are_surfaced()
    {
        var (vm, engine, _, _, _) = await Create();
        engine.RaiseIncident("Cartwall « Météo » : fichier manquant");
        vm.LastIncident.Should().Contain("manquant");
    }

    [Fact]
    public async Task Cart_target_refuses_outside_edit_mode_and_pick_raises_the_request()
    {
        var (vm, _, _, _, _) = await Create();
        vm.CartTarget.CanInsert.Should().BeFalse();
        (await vm.CartTarget.InsertAsync(1, false)).Should().Contain("Éditer");
        vm.CartTarget.SupportsEnd.Should().BeFalse();
        vm.CartTarget.NextLabel.Should().Be("PLACER SUR LE CART");
        IMediaInsertTarget? asked = null;
        vm.MediaPickRequested += t => asked = t;
        vm.ToggleEditModeCommand.Execute(null);
        vm.SelectedPage!.Cells[2].TriggerCommand.Execute(null);
        vm.PickMediaCommand.CanExecute(null).Should().BeTrue();
        vm.PickMediaCommand.Execute(null);
        asked.Should().BeSameAs(vm.CartTarget);
        vm.CartTarget.Label.Should().Be("cart F3");
        vm.MediaResolver = null;
        (await vm.CartTarget.InsertAsync(1, false)).Should().Contain("indisponible");
    }

    [Fact]
    public async Task Layout_from_the_database_is_localized_for_the_engine_at_load()
    {
        var engine = new FakeCartwallEngine();
        var store = new FakeCartwallStore();
        store.Layout.Pages[0].Set(CartCell.Empty(1) with { Label = "Sweeper", MediaItemId = 7, FilePath = "/srv/media/sweeper.wav" });
        var vm = new CartwallViewModel(engine, store, new ManualUiClock(), new StubDialogService(), stationId: 1);
        int resolutions = 0;
        vm.MediaResolver = (id, _) => { resolutions++; return Task.FromResult<CartMedia?>(id == 7 ? new CartMedia(7, "Sweeper", "", ItemKind.Sweeper, 2000, new CuePointsDto(0, null, null, null, null, null, null, 0), "/srv/media/sweeper.wav", File1) : null); };
        await vm.LoadAsync();
        engine.Layout.Pages[0].Cell(1).FilePath.Should().Be(File1);
        store.Layout.Pages[0].Cell(1).FilePath.Should().Be("/srv/media/sweeper.wav", "la disposition partagee n'est pas modifiee");
        vm.ToggleEditModeCommand.Execute(null);
        vm.SelectedPage!.Cells[1].TriggerCommand.Execute(null);
        vm.EditMediaLabel.Should().Be("Média n°7");
        vm.EditFadeMs = 250;
        vm.ApplyCellCommand.Execute(null);
        resolutions.Should().Be(1, "un media resolu une fois n'est pas re-telecharge a chaque modification");
        engine.Layout.Pages[0].Cell(1).FilePath.Should().Be(File1);
    }
}
