using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Presentation.Library;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// un double-clic sur un element ouvre sa fiche, dans l'ecran Médiathèque (grille : recherche, categorie) comme dans le volet
/// Médiathèque du LOG ; rien ne s'insere, aucun glisser ne part. Entrée garde l'insertion, F2 la fiche.
/// </summary>
public sealed class DoubleClickSheetTests
{
    private static MediaLibraryScreenViewModel OpenLibrary(DemoPost post)
    {
        post.Shell.Navigate("mediatheque");
        var lib = post.Shell.Library;
        post.Wait(lib.EnsureLoadedAsync());
        post.Tick(5);
        return lib;
    }

    private static Point Center(DemoPost post, Visual v)
    {
        var p = v.TranslatePoint(new Point(v.Bounds.Width / 2, v.Bounds.Height / 2), post.Window);
        p.Should().NotBeNull();
        return p!.Value;
    }

    private static DataGridRow GridRow(DemoPost post, MediaRowViewModel row)
    {
        var grid = post.Find<DataGrid>("Grid")!;
        grid.ScrollIntoView(row, null);
        post.Tick(3);
        return grid.GetVisualDescendants().OfType<DataGridRow>().First(r => ReferenceEquals(r.DataContext, row));
    }

    private static void DoubleClick(DemoPost post, Point at)
    {
        post.Window.MouseDown(at, MouseButton.Left);
        post.Window.MouseUp(at, MouseButton.Left);
        post.Window.MouseDown(at, MouseButton.Left);
        post.Window.MouseUp(at, MouseButton.Left);
        post.Tick(3);
        post.Wait(Task.Delay(1));
        post.Tick(3);
    }

    [AvaloniaFact]
    public async Task Double_click_on_a_search_result_opens_its_sheet_and_inserts_nothing()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = OpenLibrary(post);
        lib.Browser.SearchText = "Stromae";
        post.Tick(10); // temporisation de 200 ms de la recherche
        post.Wait(Task.Delay(1));
        post.Tick(3);
        lib.Browser.Items.Should().NotBeEmpty();
        // Une autre ligne est choisie : la fiche doit etre celle de la ligne double-cliquee, pas de la selection d'avant.
        var other = lib.Browser.Items.Count > 1 ? lib.Browser.Items[1] : null;
        if (other is not null) lib.Browser.SelectedItem = other;
        var row = lib.Browser.Items[0];
        int playlist = post.Main.Playlist.Count;

        DoubleClick(post, Center(post, GridRow(post, row)));

        lib.IsSheetOpen.Should().BeTrue("un double-clic ouvre la fiche");
        lib.Sheet!.MediaItemId.Should().Be(row.Id, "la fiche est celle de la ligne double-cliquee");
        post.Main.Playlist.Count.Should().Be(playlist, "un double-clic n'insere rien dans la playlist");
        lib.Browser.IsPflPlaying.Should().BeFalse("la pre-ecoute reste a Ctrl+P");
    }

    [AvaloniaFact]
    public async Task Double_click_on_an_item_of_a_category_opens_its_sheet()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = OpenLibrary(post);
        var node = lib.Browser.Nodes.First(n => n.Count > 1 && n.Dto.CategoryId is not null);
        lib.Browser.SelectedNode = node;
        post.Wait(lib.Browser.SearchAsync());
        post.Tick(5);
        var row = lib.Browser.Items[^1];
        int playlist = post.Main.Playlist.Count;

        DoubleClick(post, Center(post, GridRow(post, row)));

        lib.IsSheetOpen.Should().BeTrue();
        lib.Sheet!.MediaItemId.Should().Be(row.Id);
        post.Main.Playlist.Count.Should().Be(playlist);
    }

    [AvaloniaFact]
    public async Task A_double_click_never_starts_a_drag_even_if_the_mouse_moves_before_the_release()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = OpenLibrary(post);
        var row = lib.Browser.Items.First(r => !r.IsMissing && !r.IsDisabled);
        var at = Center(post, GridRow(post, row));
        var dragging = new List<bool>();
        lib.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(MediaLibraryScreenViewModel.IsDraggingRows)) dragging.Add(lib.IsDraggingRows); };

        post.Window.MouseDown(at, MouseButton.Left);
        post.Window.MouseUp(at, MouseButton.Left);
        post.Window.MouseDown(at, MouseButton.Left);
        post.Window.MouseMove(at + new Point(0, 14), RawInputModifiers.LeftMouseButton);
        post.Tick(3);
        post.Window.MouseUp(at + new Point(0, 14), MouseButton.Left);
        post.Tick(3);

        dragging.Should().NotContain(true, "le second appui d'un double-clic ouvre la fiche, il ne lance pas de glisser");
        lib.IsSheetOpen.Should().BeTrue();

        // Le glisser ordinaire reste : un appui simple suivi d'un deplacement de 6 px part.
        post.Wait(lib.CloseSheetAsync());
        post.Tick(3);
        // Une autre ligne : un appui loin du double-clic precedent n'en prolonge pas le compte de clics.
        var next = lib.Browser.Items.Where(r => !r.IsMissing && !r.IsDisabled).Skip(3).First();
        at = Center(post, GridRow(post, next));
        post.Window.MouseDown(at, MouseButton.Left);
        post.Window.MouseMove(at + new Point(0, 12), RawInputModifiers.LeftMouseButton);
        post.Tick(3);
        post.Window.MouseUp(at + new Point(0, 12), MouseButton.Left);
        post.Tick(3);
        dragging.Should().Contain(true, "un appui simple puis 6 px lancent toujours le glisser");
    }

    [AvaloniaFact]
    public async Task Enter_still_inserts_and_F2_still_opens_the_sheet()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = OpenLibrary(post);
        var row = lib.Browser.Items.First(r => !r.IsMissing && !r.IsDisabled);
        lib.Browser.SelectedItem = row;
        post.Find<DataGrid>("Grid")!.Focus();
        post.Tick(2);
        int playlist = post.Main.Playlist.Count;

        post.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        post.Tick(5);
        post.Main.Playlist.Count.Should().Be(playlist + 1, "Entrée insere la ligne en suivant");
        post.Main.Playlist.Should().Contain(p => p.Title == row.Title && p.Status == ItemStatus.Queued);
        lib.IsSheetOpen.Should().BeFalse("Entrée n'ouvre pas la fiche");

        post.Window.KeyPress(Key.F2, RawInputModifiers.None, PhysicalKey.F2, null);
        post.Tick(5);
        lib.IsSheetOpen.Should().BeTrue("F2 ouvre la fiche");
        lib.Sheet!.MediaItemId.Should().Be(row.Id);
    }

    // ------------------------------------------------------------------ volet Médiathèque du LOG

    private static (ProgrammingScreenViewModel Prog, MediaBrowserViewModel Media, ListBox List) OpenLogPane(DemoPost post)
    {
        var prog = ProgrammingTests.Open(post);
        prog.Log.SelectedEntry = prog.Log.Entries.First(e => e.Type == ItemType.Music && !e.IsInScreen && !e.HasOverlay);
        prog.Log.IsMediaOpen = true;
        post.Wait(prog.LogPage.EnsureMediaAsync());
        ProgrammingTests.Settle(post);
        var media = prog.LogPage.Media!;
        media.Items.Should().NotBeEmpty();
        return (prog, media, post.Find<ListBox>("MediaList")!);
    }

    [AvaloniaFact]
    public async Task Double_click_in_the_log_media_pane_opens_the_sheet_in_the_library_and_inserts_nothing()
    {
        await using var post = new DemoPost(1600, 900);
        var (prog, media, list) = OpenLogPane(post);
        var row = media.Items.Skip(1).First(r => !r.IsMissing);
        media.SelectedItem = media.Items[0];
        post.Tick(2);
        int entries = prog.Log.Entries.Count;
        int playlist = post.Main.Playlist.Count;
        list.ScrollIntoView(row);
        post.Tick(3);
        var item = (Control)list.ContainerFromItem(row)!;

        DoubleClick(post, Center(post, item));
        ProgrammingTests.Settle(post, 2);

        post.Shell.CurrentScreen.Should().BeSameAs(post.Shell.Library, "la fiche vit dans l'ecran Médiathèque");
        post.Shell.Library.IsSheetOpen.Should().BeTrue();
        post.Shell.Library.Sheet!.MediaItemId.Should().Be(row.Id, "la fiche est celle de l'element double-clique");
        prog.Log.Entries.Count.Should().Be(entries, "un double-clic n'insere rien dans l'heure");
        post.Main.Playlist.Count.Should().Be(playlist);
        media.IsPflPlaying.Should().BeFalse("la pre-ecoute reste a Ctrl+P");
    }

    [AvaloniaFact]
    public async Task F2_in_the_log_media_pane_opens_the_sheet_and_enter_still_inserts()
    {
        await using var post = new DemoPost(1600, 900);
        var (prog, media, list) = OpenLogPane(post);
        var row = media.Items.First(r => !r.IsMissing && r.Kind == ItemKind.Music);
        media.SelectedItem = row;
        media.SetSelectedRows(new[] { row });
        list.ScrollIntoView(row);
        post.Tick(3);
        ((Control)list.ContainerFromItem(row)!).Focus();
        post.Tick(2);
        prog.LogPage.FocusInMedia.Should().BeTrue();
        int entries = prog.Log.Entries.Count;

        post.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        ProgrammingTests.Settle(post, 3);
        prog.Log.Entries.Count.Should().Be(entries + 1, "Entrée insere toujours dans l'heure");
        post.Shell.CurrentScreen.Should().BeSameAs(prog);

        ((Control)list.ContainerFromItem(row)!).Focus();
        post.Tick(2);
        post.Window.KeyPress(Key.F2, RawInputModifiers.None, PhysicalKey.F2, null);
        ProgrammingTests.Settle(post, 2);
        post.Shell.CurrentScreen.Should().BeSameAs(post.Shell.Library);
        post.Shell.Library.Sheet!.MediaItemId.Should().Be(row.Id);
    }
}
