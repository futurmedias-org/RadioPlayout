using System.Net;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.Input.Raw;
using Avalonia.Threading;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Core.Api;
using Radio.Client.Desktop.Views.Library;
using Radio.Client.Presentation.Library;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Trouver et ranger dans la Médiathèque (contrat 1.19, complement ADR-0035) : tri d'une longue liste, filtre, categories vides, depot de lignes sur l'arbre
/// par le systeme d'entree, « Déplacer vers… » au clavier, annulation, dossiers virtuels, roles, serveur trop ancien. Le mode demonstration sert de magasin.
/// </summary>
public sealed class LibraryMoveTests
{
    public static readonly string ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_MOVE") ?? Path.Combine(Path.GetTempPath(), "radio-shots", "mediatheque");

    private static MediaLibraryScreenViewModel Open(DemoPost post)
    {
        post.Shell.Navigate("mediatheque");
        var lib = post.Shell.Library;
        post.Wait(lib.EnsureLoadedAsync());
        post.Tick(5);
        return lib;
    }

    private static DemoMediaStore Demo(DemoPost post) => (DemoMediaStore)post.Session.Media;

    /// <summary>Une station migree : 128 categories en familles numerotees, en noms libres, des depots et des poubelles mis a part, de la casse et des accents melanges, beaucoup de vides.</summary>
    private static void AddLongCatalog(DemoMediaStore demo)
    {
        int id = 100;
        int Add(string name, int? parent, ItemKind kind, int items, string color)
        {
            int current = id++;
            demo.AddCategory(new CategoryDto(current, 1, "C" + current, name, kind, color, parent), items);
            return current;
        }
        const string Blue = "#4A90E2", Amber = "#E8A33D", Red = "#EF4444", Green = "#10B981", Grey = "#9CA3AF";
        int music = Add("1 Musique longue", null, ItemKind.Music, 0, Blue);
        foreach (var (name, n) in new[] { ("1 Nouvelles", 3), ("2 Succès", 4), ("3 Courants", 3), ("4 Récurrents", 5), ("5 Classiques", 6), ("6 Danse", 4), ("10 Reprises", 2), ("Classiques à part", 2), ("Z Ajouts", 0), ("Z Hors diffusion", 3) })
            Add(name, music, ItemKind.Music, n, Blue);
        int nested = Add("Z Sélections", music, ItemKind.Music, 1, Blue);
        foreach (var name in new[] { "été", "Fête", "groupe A", "groupe b", "Nouveau dossier" }) Add(name, nested, ItemKind.Music, 1, Blue);
        int club = Add("1-1 Musique de club", null, ItemKind.Music, 0, Blue);
        foreach (var name in new[] { "Afro", "Basse", "Club", "Disco", "Dur", "House", "Mélodique", "Techno", "Trance", "z Trance sortie" }) Add(name, club, ItemKind.Music, 2, Blue);
        int imaging = Add("2 Habillage de la station", null, ItemKind.Jingle, 0, Amber);
        foreach (var name in new[] { "1 Jingles", "2 Voix d'habillage", "Rampes", "Tops horaires" }) Add(name, imaging, ItemKind.Jingle, 2, Amber);
        Add(">Corbeille", imaging, ItemKind.Jingle, 3, Amber);
        Add("Sweepers vides", imaging, ItemKind.Sweeper, 0, Amber);
        int imagingClub = Add("2-2 Habillage de club", null, ItemKind.Jingle, 0, Amber);
        foreach (var name in new[] { "Jingles", "Liners", "Rampes", "Sweepers" }) Add(name, imagingClub, ItemKind.Jingle, 1, Amber);
        Add("3 Chroniques", null, ItemKind.Other, 2, Grey);
        int ads = Add("4 Pub", null, ItemKind.Ad, 0, Red);
        foreach (var name in new[] { "Compactes", "Écrans", "Promo", "Spot 09/03 au 20/03", "Spot 10/03 au 23/03" }) Add(name, ads, ItemKind.Ad, 2, Red);
        Add(">Corbeille", ads, ItemKind.Ad, 2, Red);
        Add("5 Voix intemporelles", null, ItemKind.Voicetrack, 0, Green);
        int voices = Add("6 Voix", null, ItemKind.Voicetrack, 0, Green);
        foreach (var name in new[] { "_Dépôt Ada", "_Dépôt Bob", "_Dépôt Cléo", "Non classées" }) Add(name, voices, ItemKind.Voicetrack, name == "_Dépôt Bob" ? 2 : 0, Green);
        int guests = Add("7 Invités", null, ItemKind.Other, 0, Grey);
        foreach (var name in new[] { "_Dépôt Dan", "_Dépôt Eva" }) Add(name, guests, ItemKind.Other, 0, Grey);
        int sounds = Add("8 Bruitages", null, ItemKind.Other, 0, Grey);
        foreach (var name in new[] { "alarme", "Ambiance", "ambiance de rue", "animaux", "applaudissements", "bébé", "cloche", "corps", "cris", "discours", "eau", "Éclats", "feu", "foule", "horreur", "instrument", "ménage", "moteur", "musique", "orage", "ordinateur", "pluie", "quiz", "rire", "route", "sirène", "train", "transition", "vent", "voiture" })
            Add(name, sounds, ItemKind.Other, name == "cris" ? 0 : 1, Grey);
        Add("9 Émissions", null, ItemKind.Music, 0, Blue);
        Add("10 Archives", null, ItemKind.Music, 2, Blue);
        Add("Flux", null, ItemKind.Stream, 0, Grey);
        Add("_Rediffusions", null, ItemKind.Other, 2, Grey);
        Add("_Scripts", null, ItemKind.Command, 0, Grey);
        int extra = Add("Catégories de fin", null, ItemKind.Music, 0, Blue);
        for (int i = id; i < 228; i++) Add($"Sous-catégorie {i - 100}", extra, ItemKind.Music, 0, Blue);
    }

#pragma warning disable CS0618 // DataObject : API de glisser-deposer d'Avalonia 11
    private static IDataObject RowsData(IEnumerable<MediaRowViewModel> rows)
    {
        var data = new DataObject();
        data.Set(MediaLibraryScreenView.MediaRowsFormat, string.Join(",", rows.Select(r => r.Id)));
        return data;
#pragma warning restore CS0618
    }

    private static ListBoxItem TreeItem(DemoPost post, MediaNodeViewModel node)
    {
        post.Tick(2);
        var tree = post.Find<ListBox>("Tree")!;
        tree.ScrollIntoView(node);
        post.Tick(3);
        return tree.GetVisualDescendants().OfType<ListBoxItem>().First(i => ReferenceEquals(i.DataContext, node));
    }

    private static Point Center(DemoPost post, Visual visual)
    {
        var p = visual.TranslatePoint(new Point(visual.Bounds.Width / 2, visual.Bounds.Height / 2), post.Window);
        p.Should().NotBeNull();
        return p!.Value;
    }

    /// <summary>Le geste complet recu par le systeme d'entree : entree, survol, depot. Rend la phrase ecrite pendant le survol.</summary>
    private static string DropOn(DemoPost post, MediaNodeViewModel node, IEnumerable<MediaRowViewModel> rows)
    {
        var data = RowsData(rows);
        var at = Center(post, TreeItem(post, node));
        const DragDropEffects Allowed = DragDropEffects.Copy | DragDropEffects.Move;
#pragma warning disable CS0618 // IDataObject : API de glisser-deposer d'Avalonia 11
        post.Window.DragDrop(at, RawDragEventType.DragEnter, data, Allowed, RawInputModifiers.None);
        post.Window.DragDrop(at, RawDragEventType.DragOver, data, Allowed, RawInputModifiers.None);
        post.Tick();
        string hint = post.Shell.Library.DropHint;
        post.Window.DragDrop(at, RawDragEventType.Drop, data, Allowed, RawInputModifiers.None);
#pragma warning restore CS0618
        post.Tick(5);
        post.Wait(Task.Delay(1));
        return hint;
    }

    private static MediaNodeViewModel Node(MediaLibraryScreenViewModel lib, string label) => lib.Browser.Nodes.First(n => n.DisplayLabel == label);
    private static MediaNodeViewModel FolderNode(MediaLibraryScreenViewModel lib, string label) => lib.Browser.Nodes.First(n => n.IsFolder && n.DisplayLabel == label);

    private static void SelectRows(DemoPost post, params MediaRowViewModel[] rows)
    {
        var grid = post.Find<DataGrid>("Grid")!;
        grid.SelectedItems.Clear();
        foreach (var r in rows) grid.SelectedItems.Add(r);
        post.Tick(2);
    }

    // ------------------------------------------------------------------ le tri, sur une longue liste

    [AvaloniaFact]
    public async Task A_long_list_reads_numbers_first_then_names_then_what_is_set_aside_and_every_list_follows()
    {
        await using var post = new DemoPost(1600, 900);
        AddLongCatalog(Demo(post));
        var lib = Open(post);
        lib.Browser.Nodes.Count(n => n.IsCategory).Should().BeGreaterThan(128, "une longue liste : les categories de demonstration et 128 de plus");
        lib.Browser.ShowTreeFilter.Should().BeTrue();

        var roots = lib.Browser.VisibleNodes.Where(n => n.IsCategory && n.Parent is null).Select(n => n.DisplayLabel).ToList();
        var numbered = roots.TakeWhile(n => char.IsAsciiDigit(n[0])).ToList();
        numbered.Should().ContainInOrder("1 Musique longue", "1-1 Musique de club", "2 Habillage de la station", "2-2 Habillage de club", "3 Chroniques", "4 Pub", "6 Voix", "8 Bruitages", "10 Archives");
        roots.SkipWhile(n => !n.StartsWith('_')).Should().OnlyContain(n => n.StartsWith('_'), "ce qu'un signe met a part vient apres tout le reste").And.Contain("_Rediffusions");
        roots.IndexOf("Bruitages").Should().BeGreaterThan(roots.IndexOf("10 Archives"), "les noms viennent apres les numeros");
        var family = lib.Browser.Nodes.First(n => n.DisplayLabel == "1 Musique longue").Children.Select(c => c.DisplayLabel).ToList();
        family.Should().Equal("1 Nouvelles", "2 Succès", "3 Courants", "4 Récurrents", "5 Classiques", "6 Danse", "10 Reprises", "Classiques à part", "Z Ajouts", "Z Hors diffusion", "Z Sélections");
        lib.Browser.Nodes.First(n => n.DisplayLabel == "2 Habillage de la station").Children.Last().DisplayLabel.Should().Be(">Corbeille");

        // Un ordre seulement : les listes de choix de la bande AJOUTS et de la fiche suivent l'arbre.
        var byId = lib.Browser.Imports.Categories.ToDictionary(c => c.Id);
        var tree = lib.Browser.Nodes.Where(n => n.IsCategory).Select(n => n.Dto.CategoryId!.Value).ToList();
        lib.Browser.Imports.Categories.Select(c => c.Id).Should().Equal(tree);
        CategoryOrder.Path(byId[tree.First(i => byId[i].Name == "1 Nouvelles")], byId).Should().Be("1 Musique longue › 1 Nouvelles");

        post.Shot("arbre-replie-1600x900", ShotsDir);
        foreach (var n in lib.Browser.Nodes.Where(n => n.IsExpandable && n.Parent is null).ToList()) lib.Browser.SetExpanded(n, true);
        post.Tick(5);
        post.Shot("arbre-deplie-1600x900", ShotsDir);
    }

    [AvaloniaFact]
    public async Task A_small_station_has_no_filter_field()
    {
        var browser = new MediaBrowserViewModel(new TinyStore(), new ManualUiClock(), null, null, true);
        await browser.InitializeAsync();
        browser.Nodes.Count(n => n.IsMoveTarget).Should().BeLessThan(MediaBrowserViewModel.TreeFilterMinimum);
        browser.ShowTreeFilter.Should().BeFalse("quelques dossiers se lisent d'un coup d'oeil");
    }

    private sealed class TinyStore : Radio.Client.Core.IMediaStore
    {
        public Task<MediaTreeDto> TreeAsync(CancellationToken ct = default) => Task.FromResult(new MediaTreeDto(1, 0, new List<MediaTreeNodeDto>
        {
            new("all", null, "Tout", 0, Filter: "live"), new("categories", null, "Catégories", 0), new("cat:1", "categories", "A · Musique", 0, CategoryId: 1),
        }));
        public Task<MediaPageDto> PageAsync(MediaQueryDto query, CancellationToken ct = default) => Task.FromResult(new MediaPageDto(0, 0, new List<MediaItemDto>()));
        public Task<MediaDetailDto?> DetailAsync(long mediaItemId, CancellationToken ct = default) => Task.FromResult<MediaDetailDto?>(null);
        public Task<MediaHistoryDto?> HistoryAsync(long mediaItemId, int take = 50, CancellationToken ct = default) => Task.FromResult<MediaHistoryDto?>(null);
        public Task<MediaDetailDto> UpdateAsync(long mediaItemId, MediaUpdateRequest request, CancellationToken ct = default) => throw new NotSupportedException();
        public Task<IReadOnlyList<CategoryDto>> CategoriesAsync(CancellationToken ct = default) => Task.FromResult<IReadOnlyList<CategoryDto>>(new[] { new CategoryDto(1, 1, "A", "Musique", ItemKind.Music, null, null) });
    }

    // ------------------------------------------------------------------ le filtre

    [AvaloniaFact]
    public async Task The_filter_finds_a_folder_with_its_parents_even_empty_and_comes_back_clean()
    {
        await using var post = new DemoPost(1600, 900);
        AddLongCatalog(Demo(post));
        var lib = Open(post);
        var box = post.Find<TextBox>("TreeFilterBox")!;
        box.IsEffectivelyVisible.Should().BeTrue();

        box.Focus();
        post.Tick();
        lib.FocusInTreeFilter.Should().BeTrue();
        box.Text = "ECLATS";
        post.Tick(3);
        lib.Browser.TreeFilterSummary.Should().Be("1 dossier");
        lib.Browser.VisibleNodes.Select(n => n.DisplayLabel).Should().Contain(new[] { "8 Bruitages", "Éclats" }, "accents et casse ignores, avec son parent pour le situer");
        Node(lib, "Éclats").IsDimmed.Should().BeFalse();
        Node(lib, "8 Bruitages").IsDimmed.Should().BeTrue("le parent ne fait que situer");
        post.Shot("arbre-filtre-1600x900", ShotsDir);

        box.Text = "cris";
        post.Tick(3);
        lib.Browser.VisibleNodes.Should().Contain(n => n.DisplayLabel == "cris", "on cherche ce nom-la : le dire absent parce qu'il est vide serait faux");
        Node(lib, "cris").Count.Should().Be(0);

        box.Text = "bruit moteur";
        post.Tick(3);
        lib.Browser.TreeFilterSummary.Should().Be("1 dossier", "les mots se cherchent dans tout le chemin");

        box.Text = "n'existe pas";
        post.Tick(3);
        lib.Browser.TreeFilterSummary.Should().Be("Aucun dossier pour « n'existe pas »");
        post.Shot("arbre-filtre-rien-1600x900", ShotsDir);

        // Entrée : le premier trouve devient courant, la liste le montre, le focus passe aux resultats.
        box.Text = "Danse";
        post.Tick(3);
        post.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        lib.Browser.SelectedNode!.DisplayLabel.Should().Be("6 Danse");
        lib.Browser.Items.Should().NotBeEmpty();
        post.Find<DataGrid>("Grid")!.IsKeyboardFocusWithin.Should().BeTrue();

        // Échap dans le filtre : il s'efface, l'arbre revient comme il etait (rien n'a ete deplie pour de bon).
        box.Focus();
        post.Tick();
        post.Window.KeyPress(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, null);
        post.Tick(3);
        lib.Browser.TreeFilter.Should().BeEmpty();
        lib.Browser.TreeFilterSummary.Should().BeEmpty();
        lib.Browser.VisibleNodes.Should().Contain(n => n.DisplayLabel == "6 Danse", "le dossier courant reste visible");
        Node(lib, "Éclats").IsExpandable.Should().BeFalse();
        Node(lib, "8 Bruitages").IsExpandable.Should().BeTrue("les chevrons reviennent");
        lib.Browser.VisibleNodes.Should().NotContain(n => n.DisplayLabel == "Éclats", "8 Bruitages est de nouveau replie");
    }

    // ------------------------------------------------------------------ les dossiers vides

    [AvaloniaFact]
    public async Task Empty_categories_keep_their_toggle_keep_their_place_and_show_up_as_drop_targets_during_a_drag()
    {
        await using var post = new DemoPost(1600, 900);
        AddLongCatalog(Demo(post));
        var lib = Open(post);
        lib.Browser.SetExpanded(Node(lib, "1 Musique longue"), true);
        post.Tick(2);
        lib.Browser.ShowEmptyCategories.Should().BeTrue("montrees par defaut depuis le 2026-11-07");
        var shown = lib.Browser.VisibleNodes.Select(n => n.DisplayLabel).ToList();
        shown.Should().Contain("Z Ajouts");
        shown.IndexOf("Z Ajouts").Should().Be(shown.IndexOf("Classiques à part") + 1, "un dossier vide reste a sa place : la liste ne saute pas");
        Node(lib, "Z Ajouts").IsDimmed.Should().BeTrue("il s'efface sans disparaitre");
        Node(lib, "1 Nouvelles").IsDimmed.Should().BeFalse();
        post.Shot("arbre-vides-1600x900", ShotsDir);
        lib.Browser.ShowEmptyCategories = false;
        post.Tick(2);
        lib.Browser.VisibleNodes.Should().NotContain(n => n.DisplayLabel == "Z Ajouts", "decochee : masquee");
        lib.Browser.VisibleNodes.Should().NotContain(n => n.DisplayLabel == "5 Voix intemporelles");

        lib.IsDraggingRows = true;
        post.Tick(3);
        lib.Browser.VisibleNodes.Should().Contain(n => n.DisplayLabel == "Z Ajouts", "pendant un glisser, une categorie vide est une cible");
        lib.DropHint.Should().Contain("Le fichier ne bouge pas");
        post.Shot("arbre-glisser-1600x900", ShotsDir);
        lib.IsDraggingRows = false;
        post.Tick(3);
        lib.Browser.VisibleNodes.Should().NotContain(n => n.DisplayLabel == "Z Ajouts", "le geste fini, la bascule redit ce qu'elle disait");
    }

    // ------------------------------------------------------------------ deposer sur l'arbre

    [AvaloniaFact]
    public async Task Rows_dropped_on_a_category_change_category_and_ctrl_z_puts_them_back()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var demo = Demo(post);
        lib.Browser.SelectedNode = Node(lib, "Gold");
        post.Tick(5);
        post.Wait(Task.Delay(1));
        var rows = lib.Browser.Items.Where(r => !r.IsMissing).Take(3).ToList();
        string path = rows[0].FilePath;
        SelectRows(post, rows.ToArray());
        int calls = demo.MoveCalls;

        DropOn(post, Node(lib, "Nouveautés"), rows);
        demo.MoveCalls.Should().Be(calls + 1, "un geste, un appel, quel que soit le nombre de lignes");
        foreach (var r in rows) (await demo.DetailAsync(r.Id))!.CategoryId.Should().Be(1);
        (await demo.DetailAsync(rows[0].Id))!.FilePath.Should().Be(path, "c'est un classement : le fichier ne bouge pas");
        lib.Browser.Items.Should().NotContain(r => rows.Contains(r), "les lignes quittent la liste de Gold");
        lib.Browser.MoveNotice.Should().Contain("3 éléments déplacés vers « Nouveautés »").And.Contain("prochaine génération").And.Contain("déjà générées").And.Contain("playlist");
        post.Find<Border>("MoveNoteBar")!.IsEffectivelyVisible.Should().BeTrue();
        post.Shot("deplace-phrase-1600x900", ShotsDir);

        post.Find<DataGrid>("Grid")!.Focus();
        post.Window.KeyPress(Key.Z, RawInputModifiers.Control, PhysicalKey.Z, "z");
        post.Tick(10);
        post.Wait(Task.Delay(1));
        foreach (var r in rows) (await demo.DetailAsync(r.Id))!.CategoryId.Should().Be(3);
        lib.Browser.Items.Select(r => r.Id).Should().Contain(rows.Select(r => r.Id), "Ctrl+Z les remet dans la liste");
        lib.Browser.Status.Should().Contain("annulé");
        lib.Browser.HasMoveNotice.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task Dropping_on_the_category_they_are_already_in_is_refused_with_a_sentence()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var demo = Demo(post);
        lib.Browser.SelectedNode = Node(lib, "Gold");
        post.Tick(5);
        post.Wait(Task.Delay(1));
        var row = lib.Browser.Items.First(r => r.Dto.CategoryId == 3);
        lib.IsDraggingRows = true;
        lib.PreviewDropOnNode(new[] { row }, Node(lib, "Gold"), DateTime.UtcNow).Should().BeFalse();
        lib.DropHint.Should().Be("Déjà dans « Gold ».");
        lib.PreviewDropOnNode(new[] { row }, lib.Browser.Nodes.First(n => n.Key == "all"), DateTime.UtcNow).Should().BeFalse("Tout n'est pas une destination");
        lib.PreviewDropOnNode(new[] { row }, Node(lib, "Club"), DateTime.UtcNow).Should().BeTrue();
        lib.DropHint.Should().Contain("vers « Club »").And.Contain("déjà générées");
        lib.IsDraggingRows = false;
        int calls = demo.MoveCalls;
        (await lib.DropOnNodeAsync(new[] { row }, Node(lib, "Gold"))).Should().BeFalse();
        demo.MoveCalls.Should().Be(calls);
    }

    [AvaloniaFact]
    public async Task A_folded_family_opens_when_a_drag_hovers_it_and_only_after_a_moment()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var family = Node(lib, "Bruitages");
        family.IsExpanded.Should().BeFalse();
        var t = new DateTime(2026, 1, 1, 12, 0, 0, DateTimeKind.Utc);
        lib.Browser.SetRowsDragActive(true);
        lib.Browser.DropHover(family, t);
        lib.Browser.DropHover(family, t + TimeSpan.FromMilliseconds(100));
        family.IsExpanded.Should().BeFalse("un passage ne deplie rien");
        lib.Browser.DropHover(family, t + MediaBrowserViewModel.DropHoverDelay);
        family.IsExpanded.Should().BeTrue();
        lib.Browser.VisibleNodes.Should().Contain(n => n.DisplayLabel == "Ambiances", "sinon on n'atteint pas ses sous-categories");

        var other = Node(lib, "Gold");
        lib.Browser.DropHover(other, t);
        lib.Browser.DropHover(family, t + TimeSpan.FromSeconds(5));
        lib.Browser.SetRowsDragActive(false);
    }

    [AvaloniaFact]
    public async Task During_a_drag_the_edges_of_a_long_tree_scroll_it()
    {
        await using var post = new DemoPost(1600, 900);
        AddLongCatalog(Demo(post));
        var lib = Open(post);
        foreach (var n in lib.Browser.Nodes.Where(n => n.IsExpandable && n.Parent is null).ToList()) lib.Browser.SetExpanded(n, true);
        post.Tick(5);
        var tree = post.Find<ListBox>("Tree")!;
        var scroll = tree.GetVisualDescendants().OfType<ScrollViewer>().First();
        scroll.Offset.Y.Should().Be(0);
        var data = RowsData(lib.Browser.Items.Take(1));
        var bottom = tree.TranslatePoint(new Point(tree.Bounds.Width / 2, tree.Bounds.Height - 6), post.Window)!.Value;
#pragma warning disable CS0618 // IDataObject : API de glisser-deposer d'Avalonia 11
        post.Window.DragDrop(bottom, RawDragEventType.DragEnter, data, DragDropEffects.Move, RawInputModifiers.None);
        for (int i = 0; i < 5; i++) post.Window.DragDrop(bottom, RawDragEventType.DragOver, data, DragDropEffects.Move, RawInputModifiers.None);
        post.Tick(2);
        scroll.Offset.Y.Should().BeGreaterThan(0, "le bas de l'arbre fait defiler : la plupart des dossiers sont hors de l'ecran");
        double reached = scroll.Offset.Y;
        var top = tree.TranslatePoint(new Point(tree.Bounds.Width / 2, 6), post.Window)!.Value;
        for (int i = 0; i < 5; i++) post.Window.DragDrop(top, RawDragEventType.DragOver, data, DragDropEffects.Move, RawInputModifiers.None);
        post.Tick(2);
        scroll.Offset.Y.Should().BeLessThan(reached);
        post.Window.DragDrop(top, RawDragEventType.DragLeave, data, DragDropEffects.Move, RawInputModifiers.None);
#pragma warning restore CS0618
    }

    [AvaloniaFact]
    public async Task Pressing_a_row_of_a_selection_keeps_the_selection_until_the_release()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var grid = post.Find<DataGrid>("Grid")!;
        var rows = lib.Browser.Items.Take(3).ToList();
        SelectRows(post, rows.ToArray());
        lib.Browser.SelectedRows.Should().HaveCount(3);
        var row = grid.GetVisualDescendants().OfType<DataGridRow>().First(r => ReferenceEquals(r.DataContext, rows[1]));
        var at = Center(post, row);

        post.Window.MouseDown(at, MouseButton.Left);
        post.Tick(2);
        grid.SelectedItems.Count.Should().Be(3, "le glisser doit pouvoir partir avec toute la selection");
        lib.Browser.SelectedRows.Should().HaveCount(3);
        lib.DragRows(rows[1]).Should().HaveCount(3);

        post.Window.MouseUp(at, MouseButton.Left);
        post.Tick(2);
        grid.SelectedItems.Count.Should().Be(1, "un simple clic reduit la selection a la ligne, comme dans l'Explorateur");
        grid.SelectedItem.Should().BeSameAs(rows[1]);

        // Le geste devient un glisser : il part, et la selection reste entiere.
        SelectRows(post, rows.ToArray());
        row = grid.GetVisualDescendants().OfType<DataGridRow>().First(r => ReferenceEquals(r.DataContext, rows[1]));
        // Appui ailleurs sur la meme ligne : au meme point, juste apres le clic, ce serait le second appui d'un double-clic (fiche, pas de glisser).
        at = Center(post, row) + new Point(60, 0);
        var dragging = new List<bool>();
        lib.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(MediaLibraryScreenViewModel.IsDraggingRows)) dragging.Add(lib.IsDraggingRows); };
        post.Window.MouseDown(at, MouseButton.Left);
        post.Window.MouseMove(at + new Point(0, 12), RawInputModifiers.LeftMouseButton);
        post.Tick(3);
        dragging.Should().Contain(true, "6 px suffisent a lancer le glisser");
        grid.SelectedItems.Count.Should().Be(3);
        post.Window.MouseUp(at + new Point(0, 12), MouseButton.Left);
        post.Tick(2);
        grid.SelectedItems.Count.Should().Be(3, "apres un glisser, la selection n'est pas reduite");
    }

    // ------------------------------------------------------------------ « Déplacer vers… »

    [AvaloniaFact]
    public async Task F6_lists_every_destination_filters_at_the_keyboard_and_moves_on_enter()
    {
        await using var post = new DemoPost(1600, 900);
        AddLongCatalog(Demo(post));
        var lib = Open(post);
        var demo = Demo(post);
        lib.Browser.SelectedNode = Node(lib, "Gold");
        post.Tick(5);
        post.Wait(Task.Delay(1));
        var row = lib.Browser.Items[0];
        lib.Browser.SelectedItem = row;
        post.Find<DataGrid>("Grid")!.Focus();
        post.Tick(2);

        post.Window.KeyPress(Key.F6, RawInputModifiers.None, PhysicalKey.F6, null);
        post.Tick(5);
        var picker = lib.MovePicker;
        picker.Should().NotBeNull("F6 ouvre le choix");
        picker!.Title.Should().StartWith("Déplacer « ");
        picker.Targets.Should().Contain(t => t.Label == "Z Ajouts", "vides comprises : c'est une destination");
        picker.Targets.Should().Contain(t => t.IsFolder && t.Label == "Sélection semaine");
        picker.Targets.Count.Should().Be(lib.Browser.Nodes.Count(n => n.IsMoveTarget));
        picker.Targets.Single(t => t.Target.Id == 3 && !t.IsFolder).IsCurrent.Should().BeTrue();
        picker.CanConfirm.Should().BeFalse("rien de choisi d'avance sans filtre");
        post.Find<TextBox>("FilterBox")!.IsFocused.Should().BeTrue("la frappe va au filtre");
        post.Shot("deplacer-vers-1600x900", ShotsDir);

        var box = post.Find<TextBox>("FilterBox")!;
        box.Text = "habillage liners";
        post.Tick(3);
        picker.Targets.Select(t => t.Label).Should().Equal("2-2 Habillage de club › Liners");
        picker.Selected.Should().NotBeNull("le filtre prepare la premiere destination pour Entrée");
        picker.Preview.Should().Contain("vers « Liners »").And.Contain("déjà générées");
        post.Shot("deplacer-vers-filtre-1600x900", ShotsDir);

        box.Text = "bruit";
        post.Tick(3);
        var first = picker.Selected;
        post.Window.KeyPress(Key.Down, RawInputModifiers.None, PhysicalKey.ArrowDown, null);
        post.Tick();
        picker.Selected.Should().NotBeSameAs(first, "↓ change de destination sans quitter le filtre");
        box.IsFocused.Should().BeTrue();
        post.Window.KeyPress(Key.Up, RawInputModifiers.None, PhysicalKey.ArrowUp, null);
        post.Tick();
        picker.Selected.Should().BeSameAs(first);

        box.Text = "Récurrents";
        post.Tick(3);
        post.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        lib.IsMovePickerOpen.Should().BeFalse("le geste fait, le choix se ferme");
        post.Find<DataGrid>("Grid")!.IsKeyboardFocusWithin.Should().BeTrue("le clavier revient a la liste pour enchainer");
        lib.Browser.SelectedItem.Should().NotBeNull("une ligne voisine devient courante");
        (await demo.DetailAsync(row.Id))!.CategoryName.Should().Be("4 Récurrents");
        lib.Browser.MoveNotice.Should().Contain("vers « 4 Récurrents »");

        post.Window.KeyPress(Key.F6, RawInputModifiers.None, PhysicalKey.F6, null);
        post.Tick(5);
        lib.IsMovePickerOpen.Should().BeTrue();
        post.Window.KeyPress(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, null);
        post.Tick(2);
        lib.IsMovePickerOpen.Should().BeFalse("Échap ferme sans rien deplacer");
    }

    [AvaloniaFact]
    public async Task Many_items_ask_first_and_cancelling_writes_nothing()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var demo = Demo(post);
        demo.AddCategory(new CategoryDto(50, 1, "LOT", "Lot à ranger", ItemKind.Music, null, null), MediaMoveRules.ConfirmThreshold);
        await lib.Browser.RefreshTreeAsync();
        await lib.Browser.InitializeAsync();
        lib.Browser.SelectedNode = Node(lib, "Lot à ranger");
        post.Tick(5);
        post.Wait(Task.Delay(1));
        lib.Browser.Items.Should().HaveCount(MediaMoveRules.ConfirmThreshold);
        var rows = lib.Browser.Items.ToList();

        post.AnswerNextDialog(confirm: false);
        post.Wait(lib.DropOnNodeAsync(rows, Node(lib, "Gold")));
        post.Tick(3);
        (await demo.DetailAsync(rows[0].Id))!.CategoryId.Should().Be(50, "Annuler : rien n'est ecrit");
        lib.Browser.HasMoveNotice.Should().BeFalse();

        post.AnswerNextDialog(confirm: true);
        var drop = lib.DropOnNodeAsync(rows, Node(lib, "Gold"));
        post.Tick(1);
        post.Dialogs.Current?.Question.Should().Contain($"{MediaMoveRules.ConfirmThreshold} éléments").And.Contain("« Gold »");
        post.Wait(drop);
        post.Tick(3);
        (await demo.DetailAsync(rows[0].Id))!.CategoryId.Should().Be(3);
    }

    // ------------------------------------------------------------------ dossiers virtuels

    [AvaloniaFact]
    public async Task A_folder_receives_from_a_category_and_takes_away_when_moved_between_folders()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var demo = Demo(post);
        lib.Browser.SelectedNode = Node(lib, "Gold");
        post.Tick(5);
        post.Wait(Task.Delay(1));
        var rows = lib.Browser.Items.Where(r => !r.IsMissing).Take(2).ToList();
        SelectRows(post, rows.ToArray());
        int before = FolderNode(lib, "Sélection semaine").Count;

        DropOn(post, FolderNode(lib, "Sélection semaine"), rows);
        FolderNode(lib, "Sélection semaine").Count.Should().Be(before + 2);
        lib.Browser.Items.Should().Contain(rows, "depuis une categorie : on ajoute, les lignes restent ou elles sont");
        (await demo.DetailAsync(rows[0].Id))!.CategoryId.Should().Be(3, "un dossier ne change pas la categorie");
        lib.Browser.MoveNotice.Should().Contain("2 éléments ajoutés au dossier « Sélection semaine »");

        // Depuis ce dossier : vers un autre, ils le quittent ; vers une categorie, ils y restent.
        lib.Browser.SelectedNode = FolderNode(lib, "Sélection semaine");
        post.Tick(5);
        post.Wait(Task.Delay(1));
        lib.Browser.ShowsFolder.Should().BeTrue();
        var inFolder = lib.Browser.Items.Where(r => rows.Any(x => x.Id == r.Id)).ToList();
        inFolder.Should().HaveCount(2);
        SelectRows(post, inFolder[0]);
        int ete = FolderNode(lib, "Été 2026").Count;
        lib.PreviewDropOnNode(new[] { inFolder[0] }, FolderNode(lib, "Sélection semaine"), DateTime.UtcNow).Should().BeFalse("deja dedans");
        DropOn(post, FolderNode(lib, "Été 2026"), new[] { inFolder[0] });
        FolderNode(lib, "Été 2026").Count.Should().Be(ete + 1);
        FolderNode(lib, "Sélection semaine").Count.Should().Be(before + 1);
        lib.Browser.Items.Should().NotContain(r => r.Id == inFolder[0].Id, "il a quitte ce dossier");
        lib.Browser.MoveNotice.Should().Contain("vers le dossier « Été 2026 »");

        // Ctrl+Z remet les deux appartenances.
        post.Find<DataGrid>("Grid")!.Focus();
        post.Window.KeyPress(Key.Z, RawInputModifiers.Control, PhysicalKey.Z, "z");
        post.Tick(10);
        post.Wait(Task.Delay(1));
        FolderNode(lib, "Été 2026").Count.Should().Be(ete);
        FolderNode(lib, "Sélection semaine").Count.Should().Be(before + 2);
        lib.Browser.Items.Should().Contain(r => r.Id == inFolder[0].Id);

        // Retirer du dossier : la ligne en sort et reste en mediatheque.
        var keep = lib.Browser.Items.First(r => r.Id == inFolder[0].Id);
        lib.Browser.SelectedItem = keep;
        SelectRows(post, keep);
        lib.Browser.TakeOutOfFolderLabel.Should().Be("Retirer du dossier « Sélection semaine »");
        post.Wait(lib.Browser.TakeOutOfFolderCommand.ExecuteAsync(null));
        post.Tick(3);
        lib.Browser.Items.Should().NotContain(r => r.Id == keep.Id);
        (await demo.DetailAsync(keep.Id)).Should().NotBeNull();
        lib.Browser.MoveNotice.Should().Contain("retiré du dossier").And.Contain("reste en médiathèque");
    }

    [AvaloniaFact]
    public async Task A_folder_is_created_from_the_screen_or_from_the_picker_and_deleted_with_a_confirmation()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        lib.NewFolderCommand.Execute(null);
        post.Tick(5);
        lib.IsFolderPromptOpen.Should().BeTrue();
        post.Find<TextBox>("FolderNameBox")!.IsFocused.Should().BeTrue();
        post.Shot("nouveau-dossier-1600x900", ShotsDir);
        lib.CreateFolderCommand.CanExecute(null).Should().BeFalse("un nom d'abord");
        lib.FolderName = "Sélection semaine";
        post.Tick();
        post.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        lib.IsFolderPromptOpen.Should().BeTrue("le nom est pris : la saisie reste ouverte");
        lib.Browser.Status.Should().Contain("existe déjà");
        lib.FolderName = "10 à écouter";
        post.Tick();
        post.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        lib.IsFolderPromptOpen.Should().BeFalse();
        lib.Browser.Nodes.Where(n => n.IsFolder).Select(n => n.DisplayLabel).Should().Equal("10 à écouter", "Été 2026", "Sélection semaine");

        lib.Browser.SelectedItem = lib.Browser.Items[0];
        post.Tick();
        lib.Browser.MoveToCommand.Execute(null);
        post.Tick(5);
        lib.NewFolderCommand.Execute(null);
        post.Tick(5);
        lib.FolderName = "Depuis le choix";
        post.Tick();
        post.Wait(lib.CreateFolderCommand.ExecuteAsync(null));
        post.Tick(5);
        lib.MovePicker!.Selected!.Target.Name.Should().Be("Depuis le choix", "le dossier cree est la destination");
        lib.MovePicker.CanConfirm.Should().BeTrue();
        lib.MovePicker.ConfirmLabel.Should().Be("Ajouter au dossier");
        post.Wait(lib.MovePicker.ConfirmCommand.ExecuteAsync(null));
        post.Tick(5);
        FolderNode(lib, "Depuis le choix").Count.Should().Be(1);

        lib.Browser.SelectedNode = FolderNode(lib, "Depuis le choix");
        post.Tick(5);
        post.Wait(Task.Delay(1));
        lib.Browser.DeleteFolderLabel.Should().Be("Supprimer le dossier « Depuis le choix »…");
        post.AnswerNextDialog(confirm: true);
        post.Wait(lib.Browser.DeleteFolderCommand.ExecuteAsync(null));
        post.Tick(5);
        lib.Browser.Nodes.Should().NotContain(n => n.DisplayLabel == "Depuis le choix");
        lib.Browser.SelectedNode!.Key.Should().Be("all");
    }

    // ------------------------------------------------------------------ roles et serveur

    [AvaloniaFact]
    public async Task A_host_sees_no_way_to_move_and_is_told_why()
    {
        await using var post = new DemoPost(1600, 900, UserRole.Host);
        var lib = Open(post);
        var row = lib.Browser.Items[0];
        lib.Browser.SelectedItem = row;
        post.Find<DataGrid>("Grid")!.Focus();
        post.Tick(2);
        lib.Browser.CanMove.Should().BeFalse();
        lib.Browser.MoveToCommand.CanExecute(null).Should().BeFalse();
        post.Window.KeyPress(Key.F6, RawInputModifiers.None, PhysicalKey.F6, null);
        post.Tick(3);
        lib.IsMovePickerOpen.Should().BeFalse();
        lib.NewFolderCommand.CanExecute(null).Should().BeFalse();
        lib.IsDraggingRows = true;
        lib.PreviewDropOnNode(new[] { row }, Node(lib, "Club"), DateTime.UtcNow).Should().BeFalse();
        lib.DropHint.Should().Contain("classer la médiathèque").And.NotContain("programmateur");
        lib.IsDraggingRows = false;
    }

    [Fact]
    public async Task A_server_older_than_1_19_gets_a_written_message_not_a_failure()
    {
        var server = FakeApiServer.Modern(contract: "1.18"); // route inconnue : 404 sans corps
        using var api = new ApiClient(new Uri("http://serveur.test/"), handler: server);
        await api.LoginAsync("julie", "secret");
        var store = new ApiMediaStore(api, "RADIO");
        store.CanMoveMedia.Should().BeTrue("le role suffit : c'est le serveur qui ne sait pas");
        var move = await Assert.ThrowsAsync<NotSupportedException>(() => store.MoveAsync(new MediaMoveRequest(new long[] { 1 }, CategoryId: 2)));
        move.Message.Should().Contain("trop ancien").And.Contain("1.19").And.Contain("mettez-le à jour");
        await Assert.ThrowsAsync<NotSupportedException>(() => store.CreateFolderAsync("X"));

        // La phrase arrive a l'ecran : la liste ne bouge pas, rien n'est annule a tort.
        var browser = new MediaBrowserViewModel(new OldServerStore(store), new ManualUiClock(), null, null, true);
        await browser.InitializeAsync();
        await browser.SearchAsync();
        browser.Items.Should().ContainSingle();
        var ok = await browser.MoveRowsAsync(browser.Items.ToList(), new MediaMoveTarget(false, 1, "Musique"));
        ok.Should().BeFalse();
        browser.HasError.Should().BeTrue();
        browser.Status.Should().Contain("trop ancien").And.Contain("Rien n'a changé");
        browser.HasMoveNotice.Should().BeFalse();
        browser.UndoLastCommand.CanExecute(null).Should().BeFalse();

        // Une erreur du serveur garde son message : ce n'est pas une route absente.
        server.Respond = (_, _, _) => FakeApiServer.Error(HttpStatusCode.NotFound, "station inconnue", "RADIO");
        (await Assert.ThrowsAsync<ApiException>(() => store.MoveAsync(new MediaMoveRequest(new long[] { 1 }, CategoryId: 2)))).Message.Should().Contain("station inconnue");
    }

    /// <summary>Une ligne a deplacer et le vrai magasin de l'API en face d'un serveur qui ne connait pas la route.</summary>
    private sealed class OldServerStore : Radio.Client.Core.IMediaStore
    {
        private readonly ApiMediaStore _api;
        public OldServerStore(ApiMediaStore api) => _api = api;
        public bool CanMoveMedia => true;
        public Task<MediaMoveResultDto> MoveAsync(MediaMoveRequest request, CancellationToken ct = default) => _api.MoveAsync(request, ct);
        public Task<MediaTreeDto> TreeAsync(CancellationToken ct = default) => Task.FromResult(new MediaTreeDto(1, 1, new List<MediaTreeNodeDto> { new("all", null, "Tout", 1, Filter: "live") }));
        public Task<MediaPageDto> PageAsync(MediaQueryDto query, CancellationToken ct = default) => Task.FromResult(new MediaPageDto(1, 0, new List<MediaItemDto>
        {
            new(1, 1, ItemKind.Music, 2, "Titre", "Artiste", null, null, 1000, new CuePointsDto(0, 1000, null, null, null, null, null, 0), null, "/m/1.mp3", false, DateTime.UtcNow, null, 0, null, null),
        }));
        public Task<MediaDetailDto?> DetailAsync(long mediaItemId, CancellationToken ct = default) => Task.FromResult<MediaDetailDto?>(null);
        public Task<MediaHistoryDto?> HistoryAsync(long mediaItemId, int take = 50, CancellationToken ct = default) => Task.FromResult<MediaHistoryDto?>(null);
        public Task<MediaDetailDto> UpdateAsync(long mediaItemId, MediaUpdateRequest request, CancellationToken ct = default) => throw new NotSupportedException();
        public Task<IReadOnlyList<CategoryDto>> CategoriesAsync(CancellationToken ct = default) => Task.FromResult<IReadOnlyList<CategoryDto>>(new[] { new CategoryDto(1, 1, "A", "Musique", ItemKind.Music, null, null), new CategoryDto(2, 1, "B", "Gold", ItemKind.Music, null, null) });
    }

    // ------------------------------------------------------------------ captures de reference

    [AvaloniaFact]
    public async Task Small_window_keeps_the_filter_the_picker_and_the_sentence_readable()
    {
        await using var post = new DemoPost(1280, 720);
        AddLongCatalog(Demo(post));
        var lib = Open(post);
        lib.Browser.TreeFilter = "habillage";
        post.Tick(5);
        post.Shot("arbre-filtre-1280x720", ShotsDir);
        lib.Browser.TreeFilter = "";
        lib.Browser.SelectedNode = Node(lib, "Gold");
        post.Tick(5);
        post.Wait(Task.Delay(1));
        var rows = lib.Browser.Items.Take(2).ToList();
        post.Wait(lib.DropOnNodeAsync(rows, Node(lib, "Club")));
        post.Tick(5);
        lib.Browser.HasMoveNotice.Should().BeTrue();
        post.Shot("deplace-phrase-1280x720", ShotsDir);
        lib.Browser.SelectedItem = lib.Browser.Items[0];
        post.Tick();
        lib.Browser.MoveToCommand.Execute(null);
        post.Tick(5);
        post.Shot("deplacer-vers-1280x720", ShotsDir);
        var card = post.Find<Border>("Card")!;
        card.Bounds.Height.Should().BeLessThan(700, "le choix tient dans la fenetre");
    }
}
