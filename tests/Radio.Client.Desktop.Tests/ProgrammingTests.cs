using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Desktop.Controls;
using Radio.Client.Desktop.Views.Programming;
using Radio.Client.Presentation.Editors;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Ecran Programmation (lot 3) : six onglets (LOG, GRILLE, HORLOGES, SÉQUENCES, RÈGLES, CAMPAGNES), clavier du catalogue, garde des
/// modifications non enregistrees, dialogue Générer, voice track d'une heure planifiee, captures 1600 × 900 et 1280 × 720.
/// </summary>
public sealed class ProgrammingTests
{
    internal static ProgrammingScreenViewModel Open(DemoPost post, ProgrammingTab tab = ProgrammingTab.Log)
    {
        post.Shell.Navigate("programmation");
        var prog = post.Shell.Programming;
        post.Wait(prog.EnsureLoadedAsync());
        prog.SelectedTab = tab;
        post.Tick(5);
        Settle(post);
        return prog;
    }

    /// <summary>Laisse finir les chargements asynchrones des onglets (magasins de demonstration) et le rendu.</summary>
    internal static void Settle(DemoPost post, int rounds = 4)
    {
        for (int i = 0; i < rounds; i++) { post.Wait(Task.Delay(10)); post.Tick(3); }
    }

    private static void Key(DemoPost post, Key key, RawInputModifiers mods = RawInputModifiers.None)
    {
        post.Window.KeyPress(key, mods, PhysicalKey.None, null);
        post.Tick(2);
    }

    private static Point Center(DemoPost post, Visual v) => v.TranslatePoint(new Point(v.Bounds.Width / 2, v.Bounds.Height / 2), post.Window) ?? default;

    /// <summary>Ligne de musique (hors ecran pub) de l'heure en cours, planifiee et donc modifiable.</summary>
    private static LogEntryViewModel MusicLine(ProgrammingScreenViewModel prog, int skip = 0)
        => prog.Log.Entries.Where(e => e.Type == ItemType.Music && !e.IsInScreen && !e.HasOverlay).Skip(skip).First();

    // ================================================================== rendu

    [AvaloniaFact]
    public async Task Every_tab_renders_at_both_sizes()
    {
        foreach (var (w, h) in new[] { (1600, 900), (1280, 720) })
        {
            await using var post = new DemoPost(w, h);
            var prog = Open(post);
            foreach (var tab in Enum.GetValues<ProgrammingTab>())
            {
                prog.SelectedTab = tab;
                Settle(post);
                if (tab == ProgrammingTab.Clocks) prog.Clocks.SelectClock(1);
                if (tab == ProgrammingTab.Clocks) Settle(post);
                new FileInfo(post.Shot3($"{(int)tab + 1}-{Slug(ProgrammingTabs.Name(tab))}-{w}x{h}")).Length.Should().BeGreaterThan(30_000);
            }
        }
    }

    private static string Slug(string name) => name.ToLowerInvariant().Replace('é', 'e').Replace('è', 'e');

    // ================================================================== LOG

    private static bool IsFirstHour(LogEditorViewModel log, LogHourViewModel hour) => log.Hours.IndexOf(hour) == 0;

    [AvaloniaFact]
    public async Task Log_opens_on_the_current_hour_with_states_written_on_the_rail()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = Open(post);
        post.Shell.CurrentScreen.Should().BeSameAs(prog);
        post.Window.GetVisualDescendants().OfType<ProgrammingScreenView>().Should().ContainSingle();
        prog.Log.Hours.Should().HaveCount(24);
        var hour = prog.Log.SelectedHour!;
        hour.IsCurrent.Should().BeTrue();
        hour.StateLabel.Should().Be("PLANIFIÉE", "l'heure en cours de la demonstration est planifiee : modifiable");
        prog.Log.Hours.Where(h => h.HourStartUtc < hour.HourStartUtc && h.IsGenerated && h.StateLabel != "CHARGÉE").Should().BeEmpty("une heure passée est chargée ; à 0 h, il n'y en a aucune");
        prog.LogPage.Rows.OfType<LogHourRow>().Should().HaveCount(24, "chaque heure a son en-tete, repliable");
        prog.LogPage.Rows.OfType<LogLineRow>().Should().HaveCount(hour.Count, "seule l'heure choisie est depliee");
        prog.LogPage.Rows.OfType<LogScreenRow>().Should().NotBeEmpty("les ecrans pub integres ont leur en-tete de groupe");
        prog.LogPage.HourAuditText.Should().StartWith("générée le", "ligne d'audit de l'heure");
        // Les etats s'ecrivent sur le rail : jamais la couleur seule.
        var rail = post.Find<ListBox>("HourRail")!;
        rail.GetVisualDescendants().OfType<Pill>().Select(p => p.Text).Should().Contain(IsFirstHour(prog.Log, hour) ? new[] { "PLANIFIÉE" } : new[] { "CHARGÉE", "PLANIFIÉE" });
        prog.Log.Conflicts.Should().NotBeEmpty();
        prog.Badge.Should().BeEmpty("rien n'est en cours de modification");
    }

    [AvaloniaFact]
    public async Task Hour_blocks_fold_and_lines_select_across_hours()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = Open(post);
        var current = prog.Log.SelectedHour!;
        int lines = prog.LogPage.Rows.OfType<LogLineRow>().Count();
        int index = prog.Log.Hours.IndexOf(current);
        var previous = prog.Log.Hours[index > 0 ? index - 1 : index + 1]; // a 0 h, il n'y a pas d'heure avant : la voisine suffit
        prog.LogPage.ToggleHourCommand.Execute(prog.LogPage.Rows.OfType<LogHourRow>().Single(r => r.Hour == previous));
        post.Tick(2);
        prog.Log.SelectedHour.Should().BeSameAs(previous, "deplier un bloc en fait l'heure choisie");
        prog.LogPage.Rows.OfType<LogLineRow>().Count().Should().Be(lines + previous.Count);
        // Une ligne d'une autre heure : son heure devient l'heure choisie (les actions portent sur elle).
        var row = prog.LogPage.Rows.OfType<LogLineRow>().First(r => r.Entry.Hour == current && r.Entry.Type == ItemType.Music);
        prog.LogPage.SelectedRow = row;
        prog.Log.SelectedEntry.Should().BeSameAs(row.Entry);
        prog.Log.SelectedHour.Should().BeSameAs(current);
        row.IsSelected.Should().BeTrue();
        // Entrée sur un en-tete : le bloc se plie.
        prog.LogPage.SelectedRow = prog.LogPage.Rows.OfType<LogHourRow>().Single(r => r.Hour == previous);
        Key(post, Avalonia.Input.Key.Enter);
        previous.IsExpanded.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task Keyboard_replaces_moves_and_removes_a_line_of_a_planned_hour()
    {
        await using var post = new DemoPost();
        var prog = Open(post);
        var line = MusicLine(prog, skip: 1);
        prog.Log.SelectedEntry = line;
        int position = line.Position, count = prog.Log.Entries.Count;
        Key(post, Avalonia.Input.Key.R);
        Settle(post, 2);
        prog.Log.SelectedEntry!.Position.Should().Be(position, "R remplace la ligne par un nouveau tirage, a la meme place");
        prog.Log.SelectedEntry.Id.Should().NotBe(line.Id);
        prog.Log.Status.Should().StartWith("Remplacé par");

        var moved = prog.Log.SelectedEntry;
        Key(post, Avalonia.Input.Key.Down, RawInputModifiers.Control);
        Settle(post, 2);
        prog.Log.SelectedEntry!.Id.Should().Be(moved.Id);
        prog.Log.SelectedEntry.Position.Should().Be(position + 1, "Ctrl+↓ descend la ligne d'un rang");

        post.AnswerNextDialog(confirm: true);
        Key(post, Avalonia.Input.Key.Delete);
        Settle(post, 3);
        prog.Log.Entries.Should().HaveCount(count - 1, "Suppr retire la ligne apres confirmation dans la fenetre");
        prog.Log.Entries.Should().NotContain(e => e.Id == moved.Id);
        prog.LogPage.Rows.OfType<LogLineRow>().Should().NotContain(r => r.Entry.Id == moved.Id, "la liste du jour suit");
    }

    [AvaloniaFact]
    public async Task Remove_asks_in_the_window_and_the_safe_choice_keeps_the_line()
    {
        await using var post = new DemoPost();
        var prog = Open(post);
        var line = MusicLine(prog);
        prog.Log.SelectedEntry = line;
        Key(post, Avalonia.Input.Key.Delete);
        post.Dialogs.Current.Should().NotBeNull();
        post.Dialogs.Current!.Question.Should().Contain(line.Title).And.Contain("Retirer");
        post.Dialogs.Current.IsDestructive.Should().BeTrue();
        Key(post, Avalonia.Input.Key.Escape);
        Settle(post, 2);
        prog.Log.Entries.Should().Contain(e => e.Id == line.Id, "Échap = le choix sur");
    }

    [AvaloniaFact]
    public async Task Day_navigation_keys_follow_the_catalog()
    {
        await using var post = new DemoPost();
        var prog = Open(post);
        var today = prog.Log.Date;
        Key(post, Avalonia.Input.Key.Right, RawInputModifiers.Alt);
        Settle(post, 2);
        prog.Log.Date.Should().Be(today.AddDays(1), "Alt+→ : jour suivant");
        Key(post, Avalonia.Input.Key.Right, RawInputModifiers.Alt);
        Key(post, Avalonia.Input.Key.Right, RawInputModifiers.Alt);
        Settle(post, 2);
        prog.LogPage.IsDayEmpty.Should().BeTrue("trois jours plus loin, rien n'est encore genere en demonstration : etat vide utile");
        post.Shot3("log-journee-vide-1600x900");
        Key(post, Avalonia.Input.Key.Home, RawInputModifiers.Alt);
        Settle(post, 2);
        prog.Log.Date.Should().Be(today, "Alt+Origine : aujourd'hui");
        var hour = prog.Log.SelectedHour!;
        Key(post, Avalonia.Input.Key.Up, RawInputModifiers.Alt);
        Settle(post, 2);
        prog.Log.SelectedHour!.HourStartUtc.Should().Be(hour.HourStartUtc.AddHours(-1), "Alt+↑ : heure precedente");
    }

    [AvaloniaFact]
    public async Task Media_side_panel_inserts_the_chosen_item_after_the_selected_line()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = Open(post);
        var line = MusicLine(prog);
        prog.Log.SelectedEntry = line;
        Key(post, Avalonia.Input.Key.M, RawInputModifiers.Control);
        prog.LogPage.ShowMediaPane.Should().BeTrue("Ctrl+M deplie le volet Médiathèque du LOG");
        post.Wait(prog.LogPage.EnsureMediaAsync());
        Settle(post);
        var media = prog.LogPage.Media!;
        media.Items.Should().NotBeEmpty();
        prog.LogPage.InsertTargetText.Should().Be($"Insérer dans : heure {prog.Log.SelectedHour!.Label} · après la ligne {line.Position + 1}");
        var item = media.Items.First(r => !r.IsMissing && r.Kind == ItemKind.Music);
        media.SelectedItem = item;
        media.SetSelectedRows(new[] { item });
        post.Tick();
        media.InsertNextCommand.CanExecute(null).Should().BeTrue();
        post.Shot3("log-mediatheque-1600x900");
        await media.InsertNextCommand.ExecuteAsync(null);
        Settle(post, 3);
        var inserted = prog.Log.Entries.Single(e => e.Position == line.Position + 1);
        inserted.Title.Should().Be(item.Title, "l'element insere est bien celui choisi dans le volet");
        prog.Log.SelectedHour!.AuditText.Should().StartWith("modifiée par", "l'heure modifiee a la main le dit dans sa ligne d'audit");
        Key(post, Avalonia.Input.Key.M, RawInputModifiers.Control);
        prog.LogPage.ShowConflictsPane.Should().BeTrue();
    }

    [AvaloniaFact]
    public async Task Voice_over_badge_sits_under_its_host_line_and_conflict_help_names_the_kind()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = Open(post);
        var host = prog.Log.Entries.First(e => e.HasOverlay);
        host.OverlayShortText.Should().StartWith("voix ").And.Contain(" à ");
        prog.LogPage.SelectedRow = prog.LogPage.Rows.OfType<LogLineRow>().Single(r => r.Entry == host);
        Settle(post, 2);
        var list = post.Find<ListBox>("DayList")!;
        var container = list.ContainerFromItem(prog.LogPage.SelectedRow!)!;
        var badge = container.GetVisualDescendants().OfType<Border>().Single(b => b.Classes.Contains("overlaybadge"));
        badge.IsVisible.Should().BeTrue();
        var title = container.GetVisualDescendants().OfType<TextBlock>().First(t => t.Inlines?.Count > 0);
        badge.TranslatePoint(default, container)!.Value.Y.Should().BeGreaterThan(title.TranslatePoint(default, container)!.Value.Y, "le badge de la voix posee est sous sa ligne hote");

        var conflict = prog.Log.Conflicts.First();
        prog.LogPage.OpenConflictHelpCommand.Execute(conflict);
        prog.LogPage.ShowConflictHelp.Should().BeTrue();
        prog.LogPage.FocusedHelp!.Label.Should().Be(conflict.Label, "l'aide s'ouvre sur la nature du conflit");
        Settle(post, 2);
        post.Shot3("log-aide-conflits-1600x900");
        Key(post, Avalonia.Input.Key.Escape);
        prog.LogPage.ShowConflictHelp.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task Voice_track_before_a_planned_line_opens_the_voice_track_screen_and_lands_in_the_hour()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = Open(post);
        var line = MusicLine(prog, skip: 2);
        prog.Log.SelectedEntry = line;
        int count = prog.Log.Entries.Count;
        prog.Log.VoiceTrackBeforeCommand.CanExecute(null).Should().BeTrue("une heure planifiee accepte un voice track");
        prog.Log.VoiceTrackBeforeCommand.Execute(null);
        Settle(post);
        post.Shell.CurrentScreen.Should().BeOfType<VoiceTrackScreenViewModel>("le voice track s'ouvre dans l'ecran Voice track du lot 2");
        var vt = post.Shell.VoiceTrack.Track!;
        vt.HasNext.Should().BeTrue();
        vt.HasPrevious.Should().BeFalse("avant la ligne : la voix part avant elle, sur elle seule");
        post.Shell.VoiceTrack.ReturnText.Should().Be("Retour à Programmation");

        Key(post, Avalonia.Input.Key.M);
        vt.IsRecording.Should().BeTrue();
        for (int i = 0; i < 20; i++) { post.Wait(Task.Delay(15)); post.Tick(2); }
        Key(post, Avalonia.Input.Key.F12);
        vt.IsDone.Should().BeTrue();
        Key(post, Avalonia.Input.Key.S, RawInputModifiers.Control);
        Settle(post, 6);
        post.Shell.CurrentScreen.Should().BeSameAs(prog, "la validation revient a la Programmation");
        prog.Log.Entries.Should().HaveCount(count + 1);
        var vtLine = prog.Log.SelectedEntry!;
        vtLine.Type.Should().Be(ItemType.Voicetrack, "la ligne voice track deposee est choisie");
        prog.Log.Entries.Single(e => e.Id == line.Id).Position.Should().Be(vtLine.Position + 1, "la voix est juste avant la ligne");
        prog.Log.Status.Should().StartWith("Voice track posé avant");
    }

    [AvaloniaFact]
    public async Task Voice_track_over_opens_the_voice_over_mode_on_the_host_line()
    {
        await using var post = new DemoPost();
        var prog = Open(post);
        var host = prog.Log.Entries.First(e => e.HasOverlay);
        prog.Log.SelectedEntry = host;
        prog.Log.VoiceTrackOverCommand.Execute(null);
        Settle(post);
        post.Shell.CurrentScreen.Should().BeOfType<VoiceTrackScreenViewModel>();
        post.Shell.VoiceTrack.Over!.HostTitle.Should().Be(host.Title);
        post.Shell.VoiceTrack.Over.CanRemove.Should().BeTrue("la voix deja posee peut etre retiree");
    }

    [AvaloniaFact]
    public async Task Export_and_import_an_hour_through_the_file_pickers()
    {
        await using var post = new DemoPost();
        var prog = Open(post);
        string file = Path.Combine(Path.GetTempPath(), "radio-avalonia-tests", Guid.NewGuid().ToString("N") + ".m3u");
        Directory.CreateDirectory(Path.GetDirectoryName(file)!);
        try
        {
            post.Files.FileToSave = file;
            await prog.Log.ExportHourCommand.ExecuteAsync("m3u");
            Settle(post, 2);
            File.ReadAllText(file).Should().StartWith("#EXTM3U");
            post.Files.SuggestedName.Should().EndWith("h.m3u").And.NotContain(" ");

            post.Files.FilesToPick = new List<string> { file };
            post.AnswerNextDialog(confirm: true);
            Key(post, Avalonia.Input.Key.I, RawInputModifiers.Control);
            Settle(post, 4);
            prog.Log.Status.Should().StartWith($"Heure {prog.Log.SelectedHour!.Label} importée");
        }
        finally { File.Delete(file); }
    }

    // ================================================================== Générer / Régénérer

    [AvaloniaFact]
    public async Task Generate_dialog_previews_runs_with_progress_and_reports()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = Open(post);
        Key(post, Avalonia.Input.Key.G, RawInputModifiers.Control | RawInputModifiers.Shift);
        Settle(post);
        prog.IsGenerateOpen.Should().BeTrue("Ctrl+Maj+G ouvre le dialogue");
        var gen = prog.Generate!;
        gen.HasPreview.Should().BeTrue("l'apercu se calcule a l'ouverture : on lit ce qui sera ecrit");
        gen.SetHorizonCommand.Execute(3);
        gen.DayCount.Should().Be(3);
        gen.HorizonDays.Should().Be(3);
        Key(post, Avalonia.Input.Key.F5);
        Settle(post);
        gen.HasPreview.Should().BeTrue();
        gen.RunText.Should().StartWith("Générer").And.Contain("heures");
        gen.Overwrite = true;
        gen.KeepManual.Should().BeTrue("les heures modifiees a la main sont gardees par defaut");
        post.Shot3("generer-apercu-1600x900");
        Key(post, Avalonia.Input.Key.Enter, RawInputModifiers.Control);
        Settle(post, 6);
        gen.HasReport.Should().BeTrue("Ctrl+Entrée ecrit les heures, le rapport s'affiche");
        gen.IsRunning.Should().BeFalse();
        gen.ProgressDone.Should().Be(gen.ProgressTotal);
        gen.ReportText.Should().Contain("heures générées");
        post.Shot3("generer-rapport-1600x900");
        Key(post, Avalonia.Input.Key.Escape);
        prog.IsGenerateOpen.Should().BeFalse("Échap ferme le dialogue");
    }

    // ================================================================== GRILLE

    [AvaloniaFact]
    public async Task Grid_keyboard_selects_assigns_clears_copies_and_saves()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = Open(post, ProgrammingTab.Grid);
        var grid = prog.Grid;
        grid.Rows.Should().HaveCount(24);
        grid.AllCells.Should().HaveCount(168);
        prog.GridPage.IsValid.Should().BeTrue("la grille de demonstration est complete");

        grid.SelectOnlyCommand.Execute(grid.Cell(1, 8)); // lundi 08:00
        Key(post, Avalonia.Input.Key.Right, RawInputModifiers.Shift);
        Key(post, Avalonia.Input.Key.Down, RawInputModifiers.Shift);
        grid.SelectedCount.Should().Be(4, "Maj+flèches etendent le rectangle");
        grid.PickBrushCommand.Execute(grid.ClockLegend.First(c => c.Code == "STD"));
        grid.Cell(1, 8).ClockCode.Should().Be("STD", "choisir le pinceau avec une selection l'affecte");
        grid.DirtyCount.Should().Be(4);
        prog.Tabs[(int)ProgrammingTab.Grid].HasUnsaved.Should().BeTrue("l'onglet porte « ● »");
        prog.Badge.Should().Be("●", "le rail aussi");
        prog.UnsavedText.Should().Be("Non enregistré : la grille (4 cases)");

        Key(post, Avalonia.Input.Key.Delete);
        grid.Cell(1, 8).HasClock.Should().BeFalse("Suppr efface les cases choisies");
        prog.GridPage.IsValid.Should().BeFalse();
        prog.GridPage.Issues.Should().Contain(i => i.IsError && i.Text.StartsWith("4 heures sans horloge"));
        post.Shot3("grille-verification-1600x900");

        Key(post, Avalonia.Input.Key.C, RawInputModifiers.Control);
        grid.HasClipboard.Should().BeTrue("Ctrl+C copie la journee de la case courante");
        grid.SelectOnlyCommand.Execute(grid.Cell(3, 0)); // mercredi
        Key(post, Avalonia.Input.Key.V, RawInputModifiers.Control);
        grid.Cell(3, 8).HasClock.Should().BeFalse("Ctrl+V colle la journee copiee");

        Key(post, Avalonia.Input.Key.B, RawInputModifiers.Control);
        grid.IsPaintMode.Should().BeTrue();
        Key(post, Avalonia.Input.Key.Escape);
        grid.IsPaintMode.Should().BeFalse("Échap arrete d'abord le pinceau");

        Key(post, Avalonia.Input.Key.S, RawInputModifiers.Control);
        Settle(post, 3);
        grid.DirtyCount.Should().Be(0, "Ctrl+S enregistre la grille");
        prog.Badge.Should().BeEmpty();
    }

    [AvaloniaFact]
    public async Task Grid_cells_respond_to_the_mouse_and_the_paint_brush()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = Open(post, ProgrammingTab.Grid);
        var grid = prog.Grid;
        var host = post.Find<ItemsControl>("GridHost")!;
        Border CellBorder(GridCellViewModel cell) => host.GetVisualDescendants().OfType<Border>().First(b => b.Classes.Contains("cell") && b.DataContext == cell);

        var a = grid.Cell(2, 10);
        post.Window.MouseDown(Center(post, CellBorder(a)), MouseButton.Left);
        post.Window.MouseUp(Center(post, CellBorder(a)), MouseButton.Left);
        post.Tick();
        grid.SelectedCount.Should().Be(1);
        a.IsSelected.Should().BeTrue("un clic choisit la case");

        var b = grid.Cell(4, 12);
        post.Window.MouseDown(Center(post, CellBorder(b)), MouseButton.Left, RawInputModifiers.Shift);
        post.Window.MouseUp(Center(post, CellBorder(b)), MouseButton.Left, RawInputModifiers.Shift);
        post.Tick();
        grid.SelectedCount.Should().Be(9, "Maj+clic : le rectangle depuis l'ancre (3 jours × 3 heures)");

        grid.PickBrushCommand.Execute(grid.ClockLegend.First(c => c.Code == "NUIT"));
        grid.TogglePaintModeCommand.Execute(null);
        post.Tick(2);
        var c = grid.Cell(6, 15);
        post.Window.MouseDown(Center(post, CellBorder(c)), MouseButton.Left);
        post.Window.MouseMove(Center(post, CellBorder(grid.Cell(6, 16))), RawInputModifiers.LeftMouseButton);
        post.Window.MouseUp(Center(post, CellBorder(grid.Cell(6, 16))), MouseButton.Left);
        post.Tick();
        c.ClockCode.Should().Be("NUIT", "le pinceau pose au clic");
        grid.Cell(6, 16).ClockCode.Should().Be("NUIT", "et sur chaque case survolee en glissant");
        grid.RevertCommand.Execute(null);
    }

    [AvaloniaFact]
    public async Task Grid_exception_is_added_and_removed_after_confirmation()
    {
        await using var post = new DemoPost();
        var prog = Open(post, ProgrammingTab.Grid);
        var grid = prog.Grid;
        int before = grid.Exceptions.Count;
        grid.NewExceptionDate = DateOnly.FromDateTime(DateTime.Today.AddDays(5));
        prog.GridPage.ExceptionHour = prog.GridPage.HourChoices.First(h => h.Hour == 8);
        grid.NewExceptionNote = "Direct";
        await grid.AddExceptionCommand.ExecuteAsync(null);
        grid.Exceptions.Should().HaveCount(before + 1);
        var row = grid.Exceptions.Single(x => x.Note == "Direct");
        row.HourText.Should().Be("08:00");
        post.AnswerNextDialog(confirm: true);
        await grid.RemoveExceptionCommand.ExecuteAsync(row);
        grid.Exceptions.Should().HaveCount(before);
    }

    // ================================================================== HORLOGES

    [AvaloniaFact]
    public async Task Clock_slots_are_added_duplicated_moved_and_removed_with_the_keyboard()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = Open(post, ProgrammingTab.Clocks);
        var clocks = prog.Clocks;
        clocks.SelectClock(2); // MATIN
        Settle(post, 2);
        clocks.Code.Should().Be("MATIN");
        int n = clocks.Slots.Count;
        clocks.SelectedSlot = clocks.Slots[1];
        Key(post, Avalonia.Input.Key.Insert);
        clocks.Slots.Should().HaveCount(n + 1, "Inser ajoute un titre tire apres le creneau choisi");
        clocks.SelectedSlot!.Kind.Should().Be(ClockSlotKind.Pick);
        clocks.SelectedSlot.KindChoice = ClockPlanner.Info(ClockSlotKind.Item);
        clocks.SelectedSlot.Kind.Should().Be(ClockSlotKind.Item, "la liste des natures change la nature du creneau");
        Key(post, Avalonia.Input.Key.D, RawInputModifiers.Control);
        clocks.Slots.Should().HaveCount(n + 2, "Ctrl+D duplique");
        var dup = clocks.SelectedSlot;
        int at = clocks.Slots.IndexOf(dup);
        Key(post, Avalonia.Input.Key.Up, RawInputModifiers.Control);
        clocks.Slots.IndexOf(dup).Should().Be(at - 1, "Ctrl+↑ monte le creneau");
        Key(post, Avalonia.Input.Key.Delete);
        clocks.Slots.Should().HaveCount(n + 1, "Suppr retire le creneau");
        clocks.IsDirty.Should().BeTrue();
        prog.UnsavedText.Should().Be("Non enregistré : l'horloge MATIN");
        var wheel = post.Find<ClockWheel>("Wheel")!;
        wheel.PlannedMs.Should().Be(clocks.PlannedMs, "le cadran suit le total planifie");
        wheel.Segments.Should().NotBeEmpty();
        Key(post, Avalonia.Input.Key.Escape);
        clocks.RevertCommand.Execute(null);
        clocks.Slots.Should().HaveCount(n);
    }

    /// <summary>
    /// Lot 4 (defauts du lot 3) : les noms longs de la liste des horloges s'ecrivent en entier (retour a la ligne, jamais « Standard musique +
    /// habil… ») ; l'en-tete et le volet comptent les memes creneaux (« 11 créneaux dont 1 repère », « Créneau 1 sur 11 »).
    /// </summary>
    [AvaloniaFact]
    public async Task Clock_names_are_written_in_full_and_the_slot_count_is_one_vocabulary()
    {
        foreach (var (w, h) in new[] { (1600, 900), (1280, 720) })
        {
            await using var post = new DemoPost(w, h);
            var prog = Open(post, ProgrammingTab.Clocks);
            var clocks = prog.Clocks;
            clocks.SelectClock(1); // STD
            Settle(post, 2);
            var list = post.Find<ListBox>("ClockList")!;
            var names = list.GetVisualDescendants().OfType<TextBlock>().Where(t => t.Name == "ClockName").ToList();
            names.Should().HaveCount(clocks.Clocks.Count);
            names.Should().Contain(t => t.Text!.Length > 24, "la demonstration a des noms longs");
            foreach (var name in names)
                name.TextLayout.TextLines.Should().OnlyContain(l => !l.HasCollapsed, $"« {name.Text} » s'ecrit en entier ({w}×{h})");
            foreach (var code in list.GetVisualDescendants().OfType<Border>().Where(b => b.Classes.Contains("swatch")).SelectMany(b => b.GetVisualDescendants().OfType<TextBlock>()))
                code.TextLayout.TextLines.Should().OnlyContain(l => !l.HasCollapsed, $"le code {code.Text} s'ecrit en entier");
            int n = clocks.Slots.Count, markers = clocks.Slots.Count(s => s.IsMarker);
            markers.Should().BeGreaterThan(0);
            clocks.SlotCountText.Should().Be($"{n} créneaux dont {markers} repère{(markers > 1 ? "s" : "")}");
            clocks.SelectedSlot = clocks.Slots[0];
            clocks.SelectedSlotHeader.Should().Be($"Créneau 1 sur {n}", "le volet compte les memes creneaux que l'en-tete");
            clocks.Clocks.Single(c => c.Code == "STD").Summary.Should().StartWith($"{n} créneaux", "la liste des horloges aussi");
            post.Shot4($"horloges-noms-{w}x{h}");
        }
    }

    [AvaloniaFact]
    public async Task Clock_slot_is_dragged_by_its_grip_to_a_new_place()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = Open(post, ProgrammingTab.Clocks);
        var clocks = prog.Clocks;
        clocks.SelectClock(1); // STD
        Settle(post, 2);
        var list = post.Find<ListBox>("SlotList")!;
        var first = clocks.Slots[0];
        var target = clocks.Slots[3];
        Visual Grip(ClockSlotViewModel s) => list.ContainerFromItem(s)!.GetVisualDescendants().OfType<Border>().First(b => b.Classes.Contains("grip"));
        var from = Center(post, Grip(first));
        var onto = list.ContainerFromItem(target)!;
        var to = onto.TranslatePoint(new Point(onto.Bounds.Width / 2, 4), post.Window) ?? default; // haut de la ligne : trait au-dessus d'elle
        post.Window.MouseDown(from, MouseButton.Left);
        post.Window.MouseMove(new Point(from.X, from.Y + 12), RawInputModifiers.LeftMouseButton);
        post.Window.MouseMove(to, RawInputModifiers.LeftMouseButton);
        post.Tick();
        onto.Classes.Should().Contain("dropbefore", "un trait marque la place d'arrivee, au-dessus de la ligne visee");
        post.Window.MouseUp(to, MouseButton.Left);
        post.Tick();
        clocks.Slots.IndexOf(first).Should().Be(2, "le creneau glisse par sa poignee tombe sur le trait : juste au-dessus de la ligne visee");
        clocks.Slots[3].Should().BeSameAs(target);
        onto.Classes.Should().NotContain("dropbefore");
        clocks.IsDirty.Should().BeTrue();
        clocks.RevertCommand.Execute(null);
    }

    [AvaloniaFact]
    public async Task Switching_clock_with_unsaved_changes_asks_in_the_window()
    {
        await using var post = new DemoPost();
        var prog = Open(post, ProgrammingTab.Clocks);
        var clocks = prog.Clocks;
        clocks.SelectClock(2);
        Settle(post, 2);
        clocks.Name = "Matinale bis";
        var other = clocks.Clocks.First(c => c.Id == 3);
        clocks.Selected = other;
        post.Tick();
        post.Dialogs.Current.Should().NotBeNull("une horloge modifiee ne se quitte pas sans le dire");
        post.Dialogs.Current!.Question.Should().Be("Abandonner les modifications de l'horloge MATIN ?");
        clocks.Code.Should().Be("MATIN", "en attendant la reponse, l'horloge affichee ne change pas");
        post.Dialogs.Current.CancelCommand.Execute(null);
        post.Wait(clocks.PendingSelection);
        clocks.Code.Should().Be("MATIN");
        clocks.Name.Should().Be("Matinale bis", "« Continuer l'édition » garde la saisie");

        clocks.Selected = other;
        post.Tick();
        post.Dialogs.Current!.ConfirmCommand.Execute(null);
        post.Wait(clocks.PendingSelection);
        post.Tick();
        clocks.Code.Should().Be("NUIT", "« Abandonner les modifications » passe a l'horloge choisie");
        clocks.IsDirty.Should().BeFalse();
    }

    // ================================================================== SÉQUENCES

    [AvaloniaFact]
    public async Task Sequence_categories_are_added_reordered_and_saved()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = Open(post, ProgrammingTab.Sequences);
        var seq = prog.Sequences;
        seq.Code.Should().NotBeEmpty();
        var block = seq.Blocks[0];
        int count = block.Slots.Count;
        block.CategoryToAdd = seq.Categories.First(c => c.Code == "GOLD");
        seq.AddSlotCommand.Execute(block);
        block.Slots.Should().HaveCount(count + 1);
        var gold = block.Slots[^1];
        prog.SelectedSequenceSlot = gold;
        Key(post, Avalonia.Input.Key.Up, RawInputModifiers.Control);
        block.Slots.IndexOf(gold).Should().Be(count - 1, "Ctrl+↑ monte la categorie dans son bloc");
        prog.Tabs[(int)ProgrammingTab.Sequences].HasUnsaved.Should().BeTrue();
        Key(post, Avalonia.Input.Key.S, RawInputModifiers.Control);
        Settle(post, 3);
        seq.IsDirty.Should().BeFalse("Ctrl+S enregistre la sequence");
        seq.Status.Should().StartWith($"Séquence {seq.Code} enregistrée");
    }

    // ================================================================== RÈGLES

    [AvaloniaFact]
    public async Task Rules_presets_and_category_overrides_are_saved()
    {
        await using var post = new DemoPost();
        var prog = Open(post, ProgrammingTab.Rules);
        var rules = prog.Rules;
        rules.Loaded.Should().BeTrue();
        rules.ApplyPresetCommand.Execute("Balanced");
        rules.IsBalanced.Should().BeTrue();
        rules.MaxPenalty.Should().Be(RulesEditorViewModel.BalancedBudget);
        var hit = rules.Categories.First(c => c.Code == "HIT");
        hit.Artist = "90";
        hit.HasOverride.Should().BeTrue();
        hit.InheritedTitle.Should().NotBeEmpty("la valeur de la station s'ecrit en gris dans le champ vide (T10)");
        prog.UnsavedText.Should().Be("Non enregistré : les règles");
        Key(post, Avalonia.Input.Key.S, RawInputModifiers.Control);
        Settle(post, 3);
        rules.IsDirty.Should().BeFalse("Ctrl+S enregistre les regles");
        rules.OverrideText.Should().Contain("catégories avec surcharge");
    }

    // ================================================================== CAMPAGNES

    [AvaloniaFact]
    public async Task Campaigns_are_listed_by_state_and_cells_book_with_the_mouse()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = Open(post, ProgrammingTab.Campaigns);
        var page = prog.CampaignPage;
        page.Items.Select(i => i.StatusLabel).Should().ContainInOrder("EN COURS", "À VENIR");
        page.Items.Where(i => i.IsGroupStart).Select(i => i.GroupTitle).Should().Contain(t => t.StartsWith("EN COURS"));
        page.SelectedItem!.Status.Should().Be(CampaignStatus.Running);
        var campaign = prog.Campaigns;
        int weekly = campaign.WeeklyBookings;
        var rows = post.Find<ItemsControl>("BookingRows")!;
        var cell = campaign.AllCells.First(c => !c.IsBooked && c.Hour == 3);
        var border = rows.GetVisualDescendants().OfType<Border>().First(b => b.Classes.Contains("bcell") && b.DataContext == cell);
        post.Window.MouseDown(Center(post, border), MouseButton.Left);
        post.Window.MouseUp(Center(post, border), MouseButton.Left);
        post.Tick();
        cell.IsBooked.Should().BeTrue("un clic reserve la case");
        post.Window.MouseDown(Center(post, border), MouseButton.Left, RawInputModifiers.Shift);
        post.Window.MouseUp(Center(post, border), MouseButton.Left, RawInputModifiers.Shift);
        post.Tick();
        cell.Count.Should().Be(2, "Maj+clic : un passage de plus");
        campaign.WeeklyBookings.Should().Be(weekly + 2);
        prog.UnsavedText.Should().StartWith("Non enregistré : la campagne « ");

        await campaign.ReportCommand.ExecuteAsync(null);
        Settle(post, 2);
        page.ShowReport.Should().BeTrue("le rapport s'ouvre dans un volet");
        post.Shot3("campagnes-rapport-1600x900");
        Key(post, Avalonia.Input.Key.Escape);
        page.ShowReport.Should().BeFalse();
        campaign.RevertCommand.Execute(null);
        campaign.WeeklyBookings.Should().Be(weekly);
    }

    [AvaloniaFact]
    public async Task Campaign_delete_names_the_campaign_and_duplicate_keeps_the_bookings()
    {
        await using var post = new DemoPost();
        var prog = Open(post, ProgrammingTab.Campaigns);
        var campaign = prog.Campaigns;
        var name = campaign.Name;
        int weekly = campaign.WeeklyBookings;
        campaign.DuplicateCommand.Execute(null);
        campaign.IsNew.Should().BeTrue();
        campaign.Name.Should().Be(name + " (copie)");
        campaign.WeeklyBookings.Should().Be(weekly, "la copie garde les passages");
        await campaign.SaveCommand.ExecuteAsync(null);
        Settle(post, 2);
        prog.CampaignPage.Items.Should().Contain(i => i.Name == name + " (copie)");

        var ask = campaign.DeleteCommand.ExecuteAsync(null);
        post.Tick();
        post.Dialogs.Current!.Question.Should().Be($"Supprimer la campagne « {name} (copie) » ?");
        post.Dialogs.Current.Verb.Should().Be("Supprimer la campagne");
        post.Dialogs.Current.ConfirmCommand.Execute(null);
        post.Wait(ask);
        prog.CampaignPage.Items.Should().NotContain(i => i.Name == name + " (copie)");
    }

    // ================================================================== onglets, touches, garde

    [AvaloniaFact]
    public async Task Tabs_follow_alt_digits_and_ctrl_page_and_f1_shows_the_keys_of_the_tab()
    {
        await using var post = new DemoPost();
        var prog = Open(post);
        Key(post, Avalonia.Input.Key.D3, RawInputModifiers.Alt);
        prog.SelectedTab.Should().Be(ProgrammingTab.Clocks, "Alt+3 : HORLOGES");
        prog.Tabs.Single(t => t.IsSelected).Label.Should().Be("HORLOGES");
        Key(post, Avalonia.Input.Key.PageDown, RawInputModifiers.Control);
        prog.SelectedTab.Should().Be(ProgrammingTab.Sequences, "Ctrl+Page suiv. : onglet suivant");
        Key(post, Avalonia.Input.Key.PageUp, RawInputModifiers.Control);
        Key(post, Avalonia.Input.Key.PageUp, RawInputModifiers.Control);
        prog.SelectedTab.Should().Be(ProgrammingTab.Grid);
        Key(post, Avalonia.Input.Key.F1);
        prog.ShowKeys.Should().BeTrue();
        prog.Keys.Should().Contain(k => k.Scope == ShortcutScope.Grid && k.Gesture == "Ctrl+B");
        prog.Keys.Should().Contain(k => k.Scope == ShortcutScope.Programming && k.Gesture == "Alt+D1");
        Settle(post, 2);
        post.Shot3("touches-grille-1600x900");
        Key(post, Avalonia.Input.Key.Escape);
        prog.ShowKeys.Should().BeFalse();
        ShortcutCatalog.Contradictions().Should().BeEmpty("une touche, un sens (regle T6)");
        // Les touches d'antenne propres a la playlist ne partent pas d'ici : Espace ne lance rien.
        post.Main.SetModeCommand.Execute(PlayoutMode.Assist);
        var current = post.Main.Current;
        Key(post, Avalonia.Input.Key.Space);
        post.Main.Current.Should().BeSameAs(current);
        // Ctrl+L (Programmation) depuis l'antenne revient sur l'ecran, onglet garde.
        post.Shell.Navigate("antenne");
        Key(post, Avalonia.Input.Key.L, RawInputModifiers.Control);
        post.Shell.CurrentScreen.Should().BeSameAs(prog);
        prog.SelectedTab.Should().Be(ProgrammingTab.Grid);
    }

    [AvaloniaFact]
    public async Task Closing_the_window_with_unsaved_programming_asks_and_names_what_would_be_lost()
    {
        await using var post = new DemoPost();
        var prog = Open(post, ProgrammingTab.Rules);
        prog.Rules.ArtistSeparationMin += 5;
        post.Shell.Navigate("antenne");
        post.Shell.Navigation.Single(n => n.Key == "programmation").Screen!.Badge.Should().Be("●", "le rail signale les modifications non enregistrees");
        post.Window.Close();
        post.Tick(2);
        post.Dialogs.Current.Should().NotBeNull("la fermeture demande confirmation");
        post.Dialogs.Current!.Question.Should().Be("Quitter sans enregistrer la programmation ?");
        post.Dialogs.Current.Detail.Should().StartWith("Non enregistré : les règles");
        post.Dialogs.Current.SafeChoice.Should().Be("Continuer l'édition");
        post.Dialogs.Current.CancelCommand.Execute(null);
        Settle(post, 2);
        post.Window.IsVisible.Should().BeTrue("« Continuer l'édition » garde la fenetre ouverte");
        post.Shell.CurrentScreen.Should().BeSameAs(prog, "et ramene a la Programmation, onglet de la modification");
        prog.SelectedTab.Should().Be(ProgrammingTab.Rules);
    }

    [AvaloniaFact]
    public async Task Palette_offers_each_programming_tab()
    {
        await using var post = new DemoPost();
        post.Shell.Palette.All.Select(c => c.Title).Should().Contain(new[] { "Programmation : LOG", "Programmation : CAMPAGNES", "Programmation : régénérer… (aperçu avant d'écrire)" });
        post.Shell.Palette.All.Single(c => c.Title == "Programmation : HORLOGES").Command.Execute(null);
        post.Tick(3);
        post.Shell.CurrentScreen.Should().BeSameAs(post.Shell.Programming);
        post.Shell.Programming.SelectedTab.Should().Be(ProgrammingTab.Clocks);
    }

    // ================================================================== glisser une ligne du log a la souris

    [AvaloniaFact]
    public async Task A_line_of_a_planned_hour_is_dragged_with_the_mouse_within_its_hour()
    {
        await using var post = new DemoPost();
        var prog = Open(post);
        var line = MusicLine(prog, skip: 1);
        prog.Log.SelectedEntry = line;
        Settle(post, 2);
        var rows = prog.LogPage.Rows.OfType<LogLineRow>().Where(r => ReferenceEquals(r.Entry.Hour, line.Hour) && !r.IsInScreen).ToList();
        var source = rows.First(r => r.Entry.Id == line.Id);
        var target = rows.Where(r => r.Entry.Position > line.Position + 1).First();
        int expected = target.Entry.Position;
        var list = post.Find<ListBox>("DayList")!;
        list.ScrollIntoView(source);
        Settle(post, 2);
        var from = (ListBoxItem)list.ContainerFromItem(source)!;
        var onto = (ListBoxItem)list.ContainerFromItem(target)!;
        Point At(Control c, double y) => c.TranslatePoint(new Point(c.Bounds.Width / 2, y), post.Window) ?? default;

        post.Window.MouseDown(At(from, from.Bounds.Height / 2), MouseButton.Left);
        post.Window.MouseMove(At(from, from.Bounds.Height / 2 + 12), RawInputModifiers.LeftMouseButton);
        post.Window.MouseMove(At(onto, onto.Bounds.Height - 3), RawInputModifiers.LeftMouseButton);
        post.Tick();
        onto.Classes.Should().Contain("dropafter", "bas de la ligne : trait en dessous");
        post.Window.MouseUp(At(onto, onto.Bounds.Height - 3), MouseButton.Left);
        Settle(post, 3);
        prog.Log.Entries.Single(e => e.Id == line.Id).Position.Should().Be(expected, "lachee sous la ligne visee, la ligne prend sa place");
        prog.Log.SelectedEntry!.Id.Should().Be(line.Id);
        prog.Log.Status.Should().Be($"Déplacé en position {expected + 1}");
        prog.LogPage.Rows.OfType<LogLineRow>().Single(r => r.Entry.Id == line.Id).Entry.Position.Should().Be(expected, "la liste du jour suit");
    }
}
