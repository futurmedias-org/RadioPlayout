using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Desktop.Views.Library;
using Radio.Client.Presentation.Editors;
using Radio.Client.Presentation.Library;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>Ecran Médiathèque (lot 2) : chargement, recherche, insertion au clavier, fiche, depot dans la playlist, ajout de fichiers, captures (suppression : LibraryDeleteTests).</summary>
public sealed class LibraryTests
{
    private static MediaLibraryScreenViewModel Open(DemoPost post)
    {
        post.Shell.Navigate("mediatheque");
        var lib = post.Shell.Library;
        post.Wait(lib.EnsureLoadedAsync());
        post.Tick(5);
        return lib;
    }

    [AvaloniaFact]
    public async Task Library_loads_into_the_grid_with_tree_quick_filters_and_states()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        post.Shell.CurrentScreen.Should().BeSameAs(lib);
        post.Window.GetVisualDescendants().OfType<MediaLibraryScreenView>().Should().ContainSingle();
        lib.Browser.Items.Count.Should().BeGreaterThan(40, "la mediatheque de demonstration a une cinquantaine d'elements diffusables");
        lib.Browser.VisibleNodes.Should().Contain(n => n.DisplayLabel == "Nouveautés");
        lib.Browser.VisibleNodes.Should().Contain(n => n.DisplayLabel == "Émissions spéciales", "les categories vides se montrent par defaut, attenuees");
        lib.Browser.QuickFilters.Single(f => f.Key == "missing").Count.Should().Be(1);
        post.Find<DataGrid>("Grid").Should().NotBeNull();

        lib.Browser.ShowEmptyCategories = false;
        post.Tick();
        lib.Browser.VisibleNodes.Should().NotContain(n => n.DisplayLabel == "Émissions spéciales", "la bascule masque les categories vides");
        lib.Browser.ShowEmptyCategories = true;

        lib.Browser.SelectedItem = lib.Browser.Items.First(r => r.Artist == "Dua Lipa");
        post.Tick(3);
        lib.HasSelection.Should().BeTrue();
        new FileInfo(post.Shot2("mediatheque-1600x900")).Length.Should().BeGreaterThan(30_000);
    }

    /// <summary>
    /// « Des dossiers avec des éléments mais aucun résultat » : un dossier montre tout ce que son compteur annonce, quelle que soit la nature ou la période de
    /// chaque élément, et la ligne dit pourquoi elle ne se programme pas ; un filtre qui vide la liste se nomme et se retire.
    /// </summary>
    [AvaloniaFact]
    public async Task A_folder_shows_what_its_counter_announces_whatever_the_kind_or_period_of_its_items()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var store = (DemoMediaStore)post.Session.Media;
        const int adsCategory = 7;
        var ads = (await store.PageAsync(new MediaQueryDto(CategoryId: adsCategory))).Items;
        ads.Should().HaveCount(3);
        async Task Retag(long id, ItemKind kind, DateTime? start, DateTime? end)
        {
            var d = (await store.DetailAsync(id))!;
            await store.UpdateAsync(id, new MediaUpdateRequest(d.Title, d.Artist, d.Album, d.AlbumArtist, d.Year, d.Genre, d.Label, d.Publisher, d.Author, d.Composer, d.Isrc, d.Language, d.Bpm, d.Mood, d.Energy, d.Comment,
                kind, d.CategoryId, d.IsEnabled, start, end, d.DaypartHoursMask, d.DaypartDaysMask, d.GainOverrideDb));
        }
        await Retag(ads[0].Id, ItemKind.Other, null, null);
        await Retag(ads[1].Id, ItemKind.Ad, DateTime.UtcNow.AddMonths(-3), DateTime.UtcNow.AddMonths(-2));
        await Retag(ads[2].Id, ItemKind.Ad, DateTime.UtcNow.AddMonths(2), null);
        post.Wait(lib.Browser.ReloadSilentlyAsync());

        var node = lib.Browser.Nodes.Single(n => n.Dto.CategoryId == adsCategory);
        lib.Browser.SelectedNode = node;
        post.Wait(lib.Browser.SearchAsync());
        post.Tick(5);
        node.Count.Should().Be(3);
        lib.Browser.Items.Should().HaveCount(3, "autant de lignes que le compteur");
        lib.ShowEmpty.Should().BeFalse();
        lib.Browser.Items.Count(r => r.ShowExpired).Should().Be(1);
        lib.Browser.Items.Count(r => r.ShowUpcoming).Should().Be(1);
        lib.Browser.SelectedItem = lib.Browser.Items.Single(r => r.ShowExpired);
        post.Tick(3);
        lib.SelectedStateText.Should().Be("PÉRIMÉ");
        new FileInfo(post.Shot2("mediatheque-dossier-periodes")).Length.Should().BeGreaterThan(30_000);

        lib.Browser.SetKindCommand.Execute(lib.Browser.KindChips.Single(c => c.Kind == ItemKind.Music));
        post.Tick(5);
        lib.Browser.Items.Should().BeEmpty();
        lib.ShowEmpty.Should().BeTrue();
        lib.IsEmptiedByFilter.Should().BeTrue();
        lib.EmptyTitle.Should().Be("Rien avec ce filtre");
        lib.EmptyMessage.Should().Contain("3 éléments").And.Contain("Musique");
        new FileInfo(post.Shot2("mediatheque-dossier-filtre")).Length.Should().BeGreaterThan(30_000);

        lib.Browser.ClearFiltersCommand.Execute(null);
        post.Tick(5);
        lib.Browser.Items.Should().HaveCount(3);
        lib.ShowEmpty.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task Library_renders_at_1280x720_with_secondary_columns_removed()
    {
        await using var post = new DemoPost(1280, 720);
        var lib = Open(post);
        lib.Browser.SelectedItem = lib.Browser.Items[2];
        post.Tick(5);
        var grid = post.Find<DataGrid>("Grid")!;
        grid.Columns.Where(c => !c.IsVisible).Select(c => c.Tag as string).Should().Contain("added", "la colonne la moins utile se retire d'abord quand la largeur manque");
        grid.Columns.Single(c => (string?)c.Tag == "title").IsVisible.Should().BeTrue();
        new FileInfo(post.Shot2("mediatheque-1280x720")).Length.Should().BeGreaterThan(30_000);
    }

    [AvaloniaFact]
    public async Task Search_then_enter_inserts_next_and_shift_enter_at_the_end()
    {
        await using var post = new DemoPost();
        var lib = Open(post);
        post.Window.KeyPress(Key.F, RawInputModifiers.Control, PhysicalKey.F, "f");
        post.Tick();
        post.Find<TextBox>("SearchBox")!.IsFocused.Should().BeTrue("Ctrl+F donne le focus a la recherche");

        lib.Browser.SearchText = "Stromae";
        post.Tick(10); // temporisation de 200 ms sur l'horloge de l'interface
        post.Wait(Task.Delay(1));
        lib.Browser.Items.Should().OnlyContain(r => r.Artist.Contains("Stromae") || r.Title.Contains("Stromae"));

        // Entrée dans la recherche : le focus passe aux resultats ; Entrée sur la liste : en suivant.
        post.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        post.Tick(2);
        lib.Browser.SelectedItem.Should().NotBeNull();
        int before = post.Main.Playlist.Count;
        var row = lib.Browser.SelectedItem!;
        post.Find<DataGrid>("Grid")!.Focus();
        post.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        post.Tick(5);
        post.Main.Playlist.Count.Should().Be(before + 1, "Entrée insere la ligne en suivant");
        post.Main.Playlist.Should().Contain(p => p.Title == row.Title && p.Status == ItemStatus.Queued);

        post.Window.KeyPress(Key.Enter, RawInputModifiers.Shift, PhysicalKey.Enter, null);
        post.Tick(5);
        post.Main.Playlist.Count.Should().Be(before + 2);
        post.Main.Playlist.Last().Title.Should().Be(row.Title, "Maj+Entrée insere en fin");

        // Espace ne joue rien dans une liste : l'antenne ne bouge pas.
        var current = post.Main.Current;
        post.Window.KeyPress(Key.Space, RawInputModifiers.None, PhysicalKey.Space, " ");
        post.Tick();
        post.Main.Current.Should().BeSameAs(current);
    }

    [AvaloniaFact]
    public async Task F2_opens_the_sheet_and_escape_closes_it_with_confirmation_when_dirty()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        lib.Browser.SelectedItem = lib.Browser.Items.First(r => r.Artist == "Angèle");
        post.Find<DataGrid>("Grid")!.Focus();
        post.Window.KeyPress(Key.F2, RawInputModifiers.None, PhysicalKey.F2, null);
        post.Tick(5);
        lib.IsSheetOpen.Should().BeTrue();
        post.Wait(Task.Delay(1));
        lib.Sheet!.Title.Should().Be("Bruxelles je t'aime");
        post.Shot2("mediatheque-fiche-1600x900");

        lib.Sheet.SelectedSection = MediaDetailSection.Scheduling;
        post.Tick(3);
        post.Shot2("mediatheque-fiche-diffusion-1600x900");

        lib.Sheet.Comment = "Version radio";
        lib.Sheet.IsDirty.Should().BeTrue();
        post.Window.KeyPress(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, null);
        post.Tick(2);
        post.Dialogs.IsOpen.Should().BeTrue("fermer une fiche modifiee se confirme");
        post.Dialogs.Current!.Verb.Should().Be("Fermer sans enregistrer");
        post.Dialogs.Current.CancelCommand.Execute(null);
        post.Tick(2);
        lib.IsSheetOpen.Should().BeTrue("Continuer l'édition garde la fiche");

        post.Window.KeyPress(Key.S, RawInputModifiers.Control, PhysicalKey.S, "s");
        post.Tick(5);
        lib.Sheet.IsDirty.Should().BeFalse("Ctrl+S enregistre la fiche");
        post.Window.KeyPress(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, null);
        post.Tick(3);
        lib.IsSheetOpen.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task Rows_dropped_on_the_upcoming_playlist_land_at_the_position()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        lib.ShowPlaylistCommand.Execute(null);
        post.Tick(3);
        var target = lib.Upcoming.First(p => p.Status == ItemStatus.Queued);
        int index = post.Main.Playlist.IndexOf(target);
        var rows = lib.Browser.Items.Where(r => !r.IsMissing).Take(2).ToList();
        post.Wait(lib.DropAtAsync(rows, target));
        post.Main.Playlist[index].Title.Should().Be(rows[0].Title, "la premiere ligne deposee prend la place visee");
        post.Main.Playlist[index + 1].Title.Should().Be(rows[1].Title);

        var missing = lib.Browser.Items.FirstOrDefault(r => r.IsMissing);
        if (missing is not null) (await lib.DropAtAsync(new[] { missing }, null)).Should().Be(0, "un fichier manquant ne se programme pas");

        lib.IsDraggingRows = true; // le volet montre les cibles pendant un glisser
        post.Tick(3);
        post.Shot2("mediatheque-depot-playlist-1600x900");
        lib.IsDraggingRows = false;
    }

    [AvaloniaFact]
    public async Task Added_files_appear_in_the_imports_band_and_land_in_the_category()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        lib.Browser.SelectedNode = lib.Browser.Nodes.First(n => n.DisplayLabel == "Nouveautés");
        post.Tick(5);
        string dir = Path.Combine(Path.GetTempPath(), "radio-lot2-imports-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        var files = Radio.Client.Presentation.Session.DemoMedia.Synthesize(dir).Take(2).ToList();
        post.Files.FilesToPick = files;
        post.Window.KeyPress(Key.A, RawInputModifiers.Control | RawInputModifiers.Shift, PhysicalKey.A, "a");
        post.Tick(20);
        post.Wait(Task.Delay(50));
        post.Tick(10);
        post.Files.Asked.Should().Be(1, "Ctrl+Maj+A ouvre le selecteur de fichiers");
        lib.HasImports.Should().BeTrue("la bande AJOUTS apparait");
        lib.Browser.Imports.Items.Should().HaveCount(2);
        lib.Browser.Imports.Items.Should().OnlyContain(i => i.CategoryName == "Nouveautés");
        post.Shot2("mediatheque-ajouts-1600x900");
        try { Directory.Delete(dir, true); } catch (Exception) { }
    }

    [AvaloniaFact]
    public async Task Arriving_types_into_the_search_down_reaches_the_rows_and_returning_lands_on_the_row()
    {
        await using var post = new DemoPost();
        post.Window.KeyPress(Key.M, RawInputModifiers.Control, PhysicalKey.M, "m");
        var lib = post.Shell.Library;
        post.Wait(lib.EnsureLoadedAsync());
        post.Tick(5);
        post.Shell.CurrentScreen.Should().BeSameAs(lib);
        post.Find<TextBox>("SearchBox")!.IsFocused.Should().BeTrue("Ctrl+M : la frappe va a la recherche, sans clic");

        var gold = lib.Browser.Nodes.First(n => n.DisplayLabel == "Gold");
        lib.Browser.SelectedNode = gold;
        lib.Browser.SearchText = "a";
        post.Tick(20);
        lib.Browser.Items.Should().NotBeEmpty();
        post.Window.KeyPress(Key.Down, RawInputModifiers.None, PhysicalKey.ArrowDown, null);
        post.Tick(3);
        post.Find<DataGrid>("Grid")!.IsKeyboardFocusWithin.Should().BeTrue("↓ passe aux resultats");
        var row = lib.Browser.Items[0];
        lib.Browser.SelectedItem.Should().BeSameAs(row);

        post.Window.KeyPress(Key.E, RawInputModifiers.Control, PhysicalKey.E, "e");
        post.Tick(5);
        post.Shell.CurrentScreen.Should().BeOfType<CueEditorScreenViewModel>();
        post.Wait(Task.Delay(1));
        post.Window.KeyPress(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, null);
        post.Tick(5);
        post.Shell.CurrentScreen.Should().BeSameAs(lib, "Échap revient a la mediatheque");
        lib.Browser.SelectedNode.Should().BeSameAs(gold, "la categorie choisie est gardee");
        lib.Browser.SearchText.Should().Be("a", "la recherche est gardee");
        lib.Browser.SelectedItem.Should().BeSameAs(row, "la ligne choisie est gardee");
        post.Find<DataGrid>("Grid")!.IsKeyboardFocusWithin.Should().BeTrue("retour d'un editeur : le focus revient sur la ligne choisie");
    }

    [AvaloniaFact]
    public async Task Returning_to_the_library_keeps_the_fitted_columns_and_saves_their_set_widths()
    {
        await using var post = new DemoPost();
        var lib = Open(post);
        static string? Key(DataGridColumn c) => c.Tag as string;
        var grid = post.Find<DataGrid>("Grid")!;
        var visible = grid.Columns.Where(c => c.IsVisible).Select(Key).ToList();
        var declared = grid.Columns.Where(c => !c.IsVisible).ToDictionary(c => Key(c)!, c => c.Width.Value);
        declared.Should().NotBeEmpty("a 1600 px, des colonnes secondaires sont retirees");

        post.Shell.Navigate("antenne");
        post.Tick(3);
        foreach (var saved in lib.Settings.Columns.Where(c => declared.ContainsKey(c.Key)))
            saved.Width.Should().Be(declared[saved.Key], "une colonne retiree garde sa largeur reglee (fichier partage avec l'ancien poste Windows), pas sa largeur rendue");

        post.Shell.Navigate("mediatheque");
        post.Tick(5);
        post.Find<DataGrid>("Grid")!.Columns.Where(c => c.IsVisible).Select(Key).Should().Equal(visible, "au retour, les memes colonnes tiennent, lisibles");
    }

    [AvaloniaFact]
    public async Task Ctrl_e_opens_the_cue_editor_on_the_media_and_escape_returns()
    {
        await using var post = new DemoPost();
        var lib = Open(post);
        var row = lib.Browser.Items.First(r => r.Artist == "Daft Punk");
        lib.Browser.SelectedItem = row;
        post.Find<DataGrid>("Grid")!.Focus();
        post.Window.KeyPress(Key.E, RawInputModifiers.Control, PhysicalKey.E, "e");
        post.Tick(5);
        post.Shell.CurrentScreen.Should().BeOfType<CueEditorScreenViewModel>();
        post.Wait(Task.Delay(1));
        post.Shell.CueEditor.Editor!.Title.Should().Be("Get Lucky", "l'editeur lit le media (magasin indexe par media), pas une ligne de playlist");
        post.Window.KeyPress(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, null);
        post.Tick(3);
        post.Shell.CurrentScreen.Should().BeSameAs(lib, "Échap revient a la mediatheque");
    }
}
